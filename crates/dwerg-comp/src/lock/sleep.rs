//! Sleep, and the lid that asks for it. The machine may only sleep when nothing of the session is on a pipe any more: the
//! kernel lights each one again with the picture that it had (`docs/design/displays.md`, "The lock").

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_protocol::server::dwerg_lock_v1::DwergLockV1;
use dwerg_settings::{Action, Lid, PowerButton};

use super::Why;
use crate::{State, TimerId, backend::OutputInfo, bus::Sleep, idle::battery};

/// How long nothing is heard of a hand before the machine sleeps, and how often logind is asked after that whether it still
/// will. On most machines this clock stands still while it does.
const FALLS_ASLEEP: Duration = Duration::from_secs(10);

/// logind has so long to say whether the machine is still about to sleep. Without an answer it is awake: nobody is locked out
/// because a bus is dead.
const ANSWERS: Duration = Duration::from_secs(5);

/// A monitor can lose its link for so long and come back. Only then the closed lid is alone.
const LOST: Duration = Duration::from_secs(3);

/// For how long nothing comes of a lid that was closed before the session began: a dock may have to light its monitors yet.
/// logind has the same after each sleep (`HoldoffTimeoutSec`).
const BEGINS: Duration = Duration::from_secs(30);

/// The press of the power button that wakes the machine can be heard once it is awake, and must not have it sleep again. Where
/// the reader is in the button, the finger can also have unlocked the session before the button goes down.
const WAKES: Duration = Duration::from_secs(1);

/// A sleep, from when logind says that it comes until the machine is awake again or did not sleep after all. The lock cannot be
/// ended in it.
pub(crate) struct Night {
    number: u64,
    /// logind has heard that nothing of the session is seen.
    may: bool,
    /// Nothing is heard of a hand.
    closed: bool,
    /// What comes next if nothing is heard of logind.
    next: TimerId,
}

/// The switch of the lid. While it would have the machine sleep by itself, it is logind's: that looks at it for as long as it
/// is closed, also after a wake and after a sleep that failed, waits 30 s each time, and lets no program's inhibitor keep the
/// machine awake in a bag.
#[derive(Default)]
pub(crate) struct LidSwitch {
    closed: bool,
    /// Whether it is closed has been heard. Until then logind cannot have it, or a machine in a slow dock would sleep.
    is_known: bool,
    is_loginds: bool,
    /// There was a display that it does not cover.
    had_monitor: bool,
    /// Until when one may still come, or come back, while it is closed.
    waits: Option<(TimerId, Time)>,
}

impl LidSwitch {
    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }
}

impl State {
    /// The machine is about to sleep, and waits a few seconds at most for us to say that it may. Said again when logind was
    /// asked whether it still is.
    pub(crate) fn goes_to_sleep(&mut self, number: u64) {
        if self.sleep.as_ref().is_some_and(|night| night.number == number) {
            return self.next_in_sleep(FALLS_ASLEEP, Self::ask_about_sleep);
        }
        self.woke();
        self.lock(Why::Sleep);
        // The kernel lets go of what is held when it goes to sleep, which looks like a hand.
        self.close_devices();
        let next = self.after(FALLS_ASLEEP, Self::ask_about_sleep);
        self.sleep = Some(Night { number, may: false, closed: true, next });
        self.lets_sleep();
    }

    /// It takes long. Whoever is there can type again, and lead to another terminal, but the session would still be seen when
    /// the machine wakes if it were unlocked now.
    fn ask_about_sleep(&mut self) {
        self.open_hands();
        let Some(night) = &self.sleep else { return };
        let number = night.number;
        tracing::info!("nobody has said yet that the machine is awake, or that it did not sleep");
        self.tell_bus(|bus| bus.is_asleep(number));
        self.next_in_sleep(ANSWERS, Self::woke);
    }

    fn next_in_sleep(&mut self, wait: Duration, then: fn(&mut Self)) {
        let next = self.after(wait, then);
        if let Some(night) = &mut self.sleep {
            let before = std::mem::replace(&mut night.next, next);
            self.cancel(before);
        }
    }

    /// Lets the machine sleep once nothing of the session is seen, or when there is no lock to wait for. The displays that
    /// another session has wake with its picture, and show the lock first when they come back.
    pub(crate) fn lets_sleep(&mut self) {
        let is_ready = self.shows_lock() || !self.is_locked() || self.backend.is_away();
        if let Some(night) = &mut self.sleep
            && is_ready
            && !std::mem::replace(&mut night.may, true)
        {
            let number = night.number;
            self.tell_bus(|bus| bus.may_sleep(number));
        }
    }

    /// The machine is awake again, or did not sleep after all.
    pub(crate) fn woke(&mut self) {
        self.open_hands();
        if let Some(night) = self.sleep.take() {
            self.cancel(night.next);
            self.comes_back();
            self.touched();
            self.look_at_idle();
            self.look_at_colours();
            self.redraw_all();
            self.lock.objects.iter().for_each(DwergLockV1::woke);
        }
    }

    /// logind can tell us the machine is awake before the keyboard reports the wake key.
    pub(crate) fn first_after_sleep(&mut self) -> bool {
        self.lock.covers.as_mut().and_then(|covers| covers.resumed.take()).is_some_and(|back| self.now() - back < WAKES)
    }

    /// Hears the hands again, when they were closed for a sleep. Another session keeps them if it has them now.
    fn open_hands(&mut self) {
        let was_closed = self.sleep.as_mut().is_some_and(|night| std::mem::take(&mut night.closed));
        // Both normal wake and the logind timeout can synchronously dispatch
        // buffered keys. Only arm once, immediately before the first reopen.
        if was_closed {
            let now = self.now();
            if let Some(covers) = &mut self.lock.covers {
                covers.resumed = Some(now);
            }
        }
        if was_closed && !self.backend.is_away() {
            self.reopen_devices();
        }
    }

    /// What the lid is. False when that is no news.
    fn lid_is(&mut self, closed: bool) -> bool {
        let is_news = std::mem::replace(&mut self.lid.closed, closed) != closed;
        if is_news {
            tracing::info!(closed, "the lid");
            self.lid_waits_no_more();
            self.set_outputs(self.backend.outputs());
        }
        is_news
    }

    /// What the lid was when the session began. One that is closed already was not closed now.
    pub fn lid_began(&mut self, closed: bool) {
        self.lid_is(closed);
        if closed {
            self.lid_waits(BEGINS);
        }
        self.lid.is_known = true;
        self.share_lid();
    }

    /// The lid was closed or opened. Also when it is only said again.
    pub fn lid_moved(&mut self, closed: bool) {
        self.lid.is_known = true;
        if !self.lid_is(closed) {
            return;
        }
        if closed {
            let power = &self.settings.power;
            self.lid_does(if self.has_monitor() { power.lid_docked } else { power.lid });
            self.share_lid();
        } else {
            self.touched();
        }
    }

    fn lid_does(&mut self, what: Lid) {
        match what {
            // logind does it when the lid is alone.
            Lid::Suspend if self.has_monitor() || self.usual_sleep() != Sleep::Suspend => {
                self.fall_asleep(self.usual_sleep(), Why::Lid);
            }
            Lid::Hibernate => self.fall_asleep(Sleep::Hibernate, Why::Lid),
            Lid::Suspend | Lid::Lock => self.lock(Why::Lid),
            Lid::Nothing => {}
        }
    }

    /// Whether a lid that is alone has the machine sleep in a way that logind has no word for with a lid. It is ours then.
    fn lid_hibernates(&self) -> bool {
        match self.settings.power.lid {
            Lid::Suspend => self.usual_sleep() != Sleep::Suspend,
            Lid::Hibernate => true,
            Lid::Lock | Lid::Nothing => false,
        }
    }

    /// Lets logind have the lid when that is to have the machine sleep, and takes it back when it is not. For when a display
    /// came or went, and for other settings.
    pub(crate) fn share_lid(&mut self) {
        let has_monitor = self.has_monitor();
        if std::mem::replace(&mut self.lid.had_monitor, has_monitor) && !has_monitor && self.lid.closed {
            self.lid_waits(LOST);
        }
        let is_alone = self.lid.is_known && !has_monitor && self.lid.waits.is_none();
        // As logind does it: as long as the lid is closed the machine sleeps again, after a wake that nobody was there for
        // and after a sleep that failed.
        if is_alone && self.lid.closed && self.lid_hibernates() {
            self.lid_waits(BEGINS);
        }
        let is_loginds = is_alone && self.settings.power.lid == Lid::Suspend && !self.lid_hibernates();
        if std::mem::replace(&mut self.lid.is_loginds, is_loginds) == is_loginds {
            return;
        }
        if is_loginds && self.lid.closed {
            self.lock(Why::Lid);
        }
        self.tell_bus(|bus| bus.lid_is_yours(is_loginds));
    }

    /// Nothing comes of a closed lid that is alone for so long.
    fn lid_waits(&mut self, time: Duration) {
        let until = self.now() + time;
        if self.lid.waits.is_some_and(|(_, other)| other >= until) {
            return;
        }
        let timer = self.after(time, |state| {
            state.lid.waits = None;
            if !state.has_monitor() {
                if state.are_all_dark() {
                    state.lid_does(if state.lid_hibernates() { Lid::Lock } else { state.settings.power.lid });
                    state.lid_waits_on_a_desk();
                } else {
                    state.lid_does(state.settings.power.lid);
                }
            }
            state.share_lid();
        });
        self.lid_waits_no_more();
        self.lid.waits = Some((timer, until));
    }

    fn lid_waits_no_more(&mut self) {
        if let Some((timer, _)) = self.lid.waits.take() {
            self.cancel(timer);
        }
    }

    /// A monitor that is switched off can lose its link for as long as it is, on a desk where the machine is to go on. One
    /// that was taken along runs on battery.
    fn lid_waits_on_a_desk(&mut self) {
        self.lid_waits(BEGINS);
        let asked_in = self.lid.waits.map(|(timer, _)| timer);
        self.work(battery::is_used, move |state, battery| {
            // A driver can take longer than the lid stays closed.
            let is_same = state.lid.closed && state.lid.waits.map(|(timer, _)| timer) == asked_in;
            if battery && is_same && !state.has_monitor() {
                state.lid_waits_no_more();
                if state.lid_hibernates() {
                    state.lid_does(state.settings.power.lid);
                }
                state.share_lid();
            }
        });
    }

    /// Somebody is there again. The monitor has all of the wait to come back in, and not what is left of it.
    pub(crate) fn lid_waits_anew(&mut self) {
        if self.lid.waits.is_some() {
            self.lid_waits(BEGINS);
        }
    }

    /// Whether logind has the lid.
    #[cfg(feature = "test-control")]
    pub(crate) fn lid_is_loginds(&self) -> bool {
        self.lid.is_loginds
    }

    /// For a moment the power button is only what brought them.
    pub(crate) fn comes_back(&mut self) {
        self.lock.back = Some(self.now());
    }

    /// The power button was pressed, at the lock too.
    pub(crate) fn power_button(&mut self) {
        if self.lock.back.is_some_and(|back| self.now() - back < WAKES) {
            return;
        }
        match self.settings.power.button {
            PowerButton::Suspend => self.fall_asleep(self.usual_sleep(), Why::Sleep),
            PowerButton::Hibernate => self.fall_asleep(Sleep::Hibernate, Why::Sleep),
            // The dialog asks nothing of who has not come in yet. It has no keys, and so is not in the table that says over
            // what an action works. Logging out asks the same.
            PowerButton::Ask if self.may_act(Action::Surface("log-out")) => self.act(Action::Surface("power-off")),
            PowerButton::Ask => {}
            PowerButton::PowerOff => self.tell_bus(|bus| bus.power_off()),
            PowerButton::Nothing => {}
        }
    }

    /// Whether there is a display that no lid covers, or one on its way.
    fn has_monitor(&self) -> bool {
        self.backend.outputs().iter().any(|info| !info.builtin) || self.outputs.a_monitor_comes()
    }

    /// Whether a panel is left out for a monitor that is not waited for any longer.
    pub(crate) fn a_panel_is_left_out(&self) -> bool {
        let there = self.backend.outputs();
        self.lid.closed
            && there.iter().all(|info| info.builtin && self.outputs.info(info.id).is_none())
            && !there.is_empty()
            && !self.outputs.waits_for_monitor()
    }

    /// The displays without the panel, while that is behind a closed lid and there is another one. Its windows go there, and
    /// its pipe is switched off. Alone it stays as it is: nobody could switch it on again if the lid said nothing more.
    ///
    /// While the other one is waited for, a panel that is dark stays so, or everything would move there for a link that only
    /// drops. One that is in use stays that.
    pub(crate) fn beside_lid(&mut self, all: Vec<OutputInfo>) -> Vec<OutputInfo> {
        let panels = || all.iter().filter(|info| info.builtin);
        let is_back = panels().any(|info| self.outputs.info(info.id).is_none());
        let has_monitor = all.iter().any(|info| !info.builtin);
        let covered = self.lid.closed && (has_monitor || is_back && self.outputs.waits_for_monitor());
        if covered || is_back {
            let lit = !covered && !self.outputs.dark && !self.are_all_dark();
            panels().for_each(|panel| self.backend.power(panel.id, lit));
        }
        if covered {
            panels().for_each(|panel| self.output_stays_away(panel.id));
            self.wait_for_no_panel();
        }
        all.into_iter().filter(|info| !(covered && info.builtin)).collect()
    }
}
