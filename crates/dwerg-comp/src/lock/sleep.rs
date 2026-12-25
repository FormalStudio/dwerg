//! Sleep, and the lid that asks for it. The machine may only sleep when nothing of the session is on a pipe any more: the
//! kernel lights each one again with the picture that it had (`docs/design/displays.md`, "The lock").

use std::time::Duration;

use dwerg_settings::{Action, Lid, PowerButton};

use crate::{State, TimerId, backend::OutputInfo, idle::battery};

/// How long the lock cannot be ended, and nothing is heard of a hand, before the machine sleeps. On most machines this clock
/// stands still while it does, so what takes longer is no sleep. On the others the end of it comes with the wake.
const FALLS_ASLEEP: Duration = Duration::from_secs(10);

/// A monitor can lose its link for so long and come back. Only then the closed lid is alone.
const LOST: Duration = Duration::from_secs(3);

/// The press of the power button that wakes the machine can be heard once it is awake, and must not have it sleep again.
const WAKES: Duration = Duration::from_secs(1);

/// Where the machine is on its way to sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Sleep {
    #[default]
    Awake,
    /// It waits until every display shows the lock. With the number of this sleep.
    Waits(TimerId, u64),
    /// It may sleep at any moment, until it wakes.
    Falls(TimerId),
}

impl State {
    /// The machine is about to sleep, and waits a few seconds at most for us to say that it may.
    pub(crate) fn goes_to_sleep(&mut self, night: u64) {
        self.woke();
        self.lock();
        // The kernel lets go of what is held when it goes to sleep, which looks like a hand.
        self.close_devices();
        // Nobody can type anything until they are open again, so that does not hang on another program for ever.
        let end = self.after(FALLS_ASLEEP, |state| {
            tracing::info!("nobody has said yet that the machine is awake, or that it did not sleep");
            state.woke();
        });
        self.sleep = Sleep::Waits(end, night);
        self.lets_sleep();
    }

    /// Lets the machine sleep once nothing of the session is seen, or when there is no lock to wait for.
    pub(crate) fn lets_sleep(&mut self) {
        if let Sleep::Waits(end, night) = self.sleep
            && (self.shows_lock() || !self.is_locked())
        {
            self.sleep = Sleep::Falls(end);
            self.tell_bus(|bus| bus.may_sleep(night));
        }
    }

    /// The machine is awake again, or did not sleep after all.
    pub(crate) fn woke(&mut self) {
        if let Sleep::Waits(end, _) | Sleep::Falls(end) = std::mem::take(&mut self.sleep) {
            self.cancel(end);
            self.lock.woke = Some(self.now());
            self.reopen_devices();
            self.touched();
            self.redraw_all();
        }
    }

    /// What the lid is. False when that is no news.
    pub(crate) fn lid_is(&mut self, closed: bool) -> bool {
        let is_news = std::mem::replace(&mut self.lid_closed, closed) != closed;
        if is_news {
            tracing::info!(closed, "the lid");
            self.set_outputs(self.backend.outputs());
        }
        is_news
    }

    /// The lid was closed or opened. Also when it is only said again.
    pub fn lid_moved(&mut self, closed: bool) {
        if !self.lid_is(closed) {
            return;
        }
        if closed {
            let power = &self.settings.power;
            self.lid_does(if self.has_monitor() { power.lid_docked } else { power.lid });
        } else {
            self.touched();
        }
    }

    fn lid_does(&mut self, what: Lid) {
        match what {
            Lid::Suspend => self.fall_asleep(),
            Lid::Lock => self.lock(),
            Lid::Nothing => {}
        }
    }

    /// Has the machine sleep. The lock comes now, and not when logind says that it is time.
    pub(crate) fn fall_asleep(&mut self) {
        self.lock();
        self.tell_bus(|bus| bus.suspend());
    }

    /// The power button was pressed, at the lock too.
    pub(crate) fn power_button(&mut self) {
        if self.lock.woke.is_some_and(|woke| self.now() - woke < WAKES) {
            return;
        }
        match self.settings.power.button {
            PowerButton::Suspend => self.fall_asleep(),
            // The power menu is in there, and asks nothing of who has not come in yet.
            PowerButton::Ask => _ = self.act_for_hands(Action::Surface("quick-settings")),
            PowerButton::PowerOff => self.tell_bus(|bus| bus.power_off()),
            PowerButton::Nothing => {}
        }
    }

    fn lid_is_alone(&self) -> bool {
        self.lid_closed && !self.has_monitor()
    }

    /// Does what the lid does, as if it had closed now.
    fn last_monitor_went(&mut self) {
        let lid = self.settings.power.lid;
        if lid != Lid::Suspend || !self.are_all_dark() {
            return self.lid_does(lid);
        }
        // A monitor that is switched off can lose its link for as long as it is, on a desk where the machine is to go on.
        // It is locked in any case, and one that was taken along runs on battery.
        self.lock();
        self.work(battery::is_used, |state, battery| {
            if battery && state.lid_is_alone() {
                state.fall_asleep();
            }
        });
    }

    /// Whether there is a display that no lid covers.
    fn has_monitor(&self) -> bool {
        self.backend.outputs().iter().any(|info| !info.builtin)
    }

    /// The displays without the panel, while that is behind a closed lid and there is another one. Its windows go there, and
    /// its pipe is switched off. Alone it stays as it is: nobody could switch it on again if the lid said nothing more.
    pub(crate) fn beside_lid(&mut self, all: Vec<OutputInfo>) -> Vec<OutputInfo> {
        let covered = self.lid_closed && all.iter().any(|info| !info.builtin);
        let panels = || all.iter().filter(|info| info.builtin);
        let is_back = panels().any(|info| self.outputs.info(info.id).is_none());
        if self.lid_closed && !covered && is_back {
            self.after(LOST, |state| {
                if state.lid_is_alone() {
                    state.last_monitor_went();
                }
            });
        }
        if covered || (is_back && !self.are_all_dark()) {
            panels().for_each(|panel| self.backend.power(panel.id, !covered));
        }
        all.into_iter().filter(|info| !(covered && info.builtin)).collect()
    }
}
