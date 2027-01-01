//! What happens while nobody does anything: the screensaver comes on, the displays dim and go off, the session
//! is locked and the machine sleeps, each after its own time. Input ends it, and what somebody holds puts it off
//! ([`holds`]). Every wait is counted from what is known here, so nothing has to be set anew with each touch.

pub(crate) mod battery;
mod holds;
mod inhibit;
mod notify;
mod pads;
mod rest;
mod saver;
mod wake;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::OutputId;
use dwerg_scene::{Content, Node, NodeId, Rect, Value};
use smithay::{
    reexports::{
        wayland_protocols::ext::idle_notify::v1::server::ext_idle_notifier_v1::ExtIdleNotifierV1,
        wayland_server::DisplayHandle,
    },
    wayland::idle_inhibit::IdleInhibitManagerState,
};

pub use self::holds::Asked;
use crate::{
    State, TimerId,
    bus::Sleep,
    desktop::Layer,
    lock::{self, Why},
};
pub use saver::effect_process;

/// How often gamepads are looked at.
const PADS: Duration = Duration::from_secs(5);

/// How long the screensaver takes to cover everything.
const FADE: Style = Style::new(800, Curve::Linear);

/// How much black is over a display that is about to go off.
const DIM: f64 = 0.7;

/// The screensaver of a display marked as OLED, and how long a game holds that off, unless the settings say something else.
const OLED: Marked = Marked { screensaver: 180, game_idle: 600 };

struct Marked {
    screensaver: u32,
    game_idle: u32,
}

/// Something that puts the waits off while it is there, and has them begin anew when it ends.
#[derive(Clone, Copy, Default)]
struct Span {
    held: bool,
    ended: Time,
}

impl Span {
    fn set(&mut self, held: bool, now: Time) {
        if self.held && !held {
            self.ended = now;
        }
        self.held = held;
    }
}

/// The state of all of it.
pub(crate) struct Idle {
    /// When a hand did something last, or the machine woke.
    touched: Time,
    /// Holds on the displays by anything but a game, and those by games.
    others: Span,
    games: Span,
    /// Holds on the machine.
    machine: Span,
    holds: holds::Holds,
    rest: rest::Rest,
    notify: notify::Notify,
    /// What is over the displays, and how black it is. A screensaver comes over what dims.
    savers: Vec<(OutputId, NodeId, f64)>,
    art: BTreeMap<OutputId, saver::Saver>,
    face: u8,
    last_style: Option<dwerg_settings::ScreensaverStyle>,
    /// The buses were told that it is on.
    is_saver_told: bool,
    saver_corner: Option<(OutputId, dwerg_settings::keys::Corner, Time)>,
    /// The displays that were switched off for the time.
    dark: BTreeSet<OutputId>,
    /// Since when all of them are.
    all_dark: Option<Time>,
    /// When the machine was sent to sleep last.
    sent: Time,
    /// Whether it runs on battery, once that was asked since the last input.
    battery: Option<bool>,
    timer: Option<(Time, TimerId)>,
    /// Gamepads count, and somebody looks at them.
    pads_count: bool,
    pads_watched: bool,
    /// What is down since it woke a display, which nobody else hears of.
    woken_by: wake::WokenBy,
}

/// Which of the waits are over, and when the next one is.
struct Due {
    now: Time,
    next: Option<Time>,
}

impl Due {
    /// Whether so many seconds have passed since then. 0 is never.
    fn is(&mut self, since: Option<Time>, seconds: u32) -> bool {
        let at = since.filter(|_| seconds > 0).map(|since| since + Duration::from_secs(seconds.into()));
        if let Some(at) = at.filter(|at| *at > self.now) {
            self.next = Some(self.next.map_or(at, |next| next.min(at)));
        }
        at.is_some_and(|at| at <= self.now)
    }
}

impl Idle {
    pub fn new(display: &DisplayHandle) -> Self {
        IdleInhibitManagerState::new::<State>(display);
        display.create_global::<State, ExtIdleNotifierV1, _>(notify::VERSION, notify::Global);
        Self {
            touched: Time::ZERO,
            others: Span::default(),
            games: Span::default(),
            machine: Span::default(),
            holds: holds::Holds::default(),
            rest: rest::Rest::default(),
            notify: notify::Notify::default(),
            savers: Vec::new(),
            art: BTreeMap::new(),
            face: 0,
            last_style: None,
            is_saver_told: false,
            saver_corner: None,
            dark: BTreeSet::new(),
            all_dark: None,
            sent: Time::ZERO,
            battery: None,
            timer: None,
            pads_count: false,
            pads_watched: false,
            woken_by: wake::WokenBy::default(),
        }
    }

    /// Since when nothing holds a display. A game's hold ends `limit` seconds after the last input where there is a limit,
    /// and the first thing that waits, for `first` seconds, comes at that moment.
    fn since(&self, limit: Option<u32>, first: u32) -> Option<Time> {
        if self.others.held {
            return None;
        }
        let since = self.touched.max(self.others.ended);
        match limit {
            // It stays off when the game ends by itself, or lets go.
            Some(limit) if self.games.held => {
                Some(since.max(self.touched + Duration::from_secs(limit.saturating_sub(first).into())))
            }
            _ if self.games.held => None,
            _ => Some(since.max(self.games.ended)),
        }
    }
}

impl State {
    /// Somebody is there.
    pub(crate) fn touched(&mut self) {
        self.idle.touched = self.now();
        self.tell_activity();
        // Input only has a wait end later, and then nothing is done at each touch. What was over already waits anew.
        let anew = self.light() | self.idle.battery.take().is_some();
        if anew {
            self.look_at_idle();
        }
    }

    /// Whether a display is off since nobody was there.
    pub(crate) fn is_dark(&self, output: OutputId) -> bool {
        self.idle.dark.contains(&output)
    }

    /// Whether all of them are.
    pub fn are_all_dark(&self) -> bool {
        self.idle.all_dark.is_some()
    }

    /// Ends the screensavers and switches the displays on. False when there was nothing of that.
    fn light(&mut self) -> bool {
        self.idle.saver_corner = None;
        let rests = !self.idle.savers.is_empty() || !self.idle.dark.is_empty() || self.idle.all_dark.is_some();
        if !rests {
            return false;
        }
        if self.outputs.ids().into_iter().any(|output| self.is_dark(output) || self.is_black(output)) {
            self.comes_back();
        }
        for (output, node, _) in std::mem::take(&mut self.idle.savers) {
            self.stop_art(output);
            self.scene.remove(node);
            self.redraw_all();
        }
        if self.idle.all_dark.take().is_some() {
            self.power_new(true);
            self.lid_waits_anew();
            if self.is_locked() {
                self.tell_bus(|bus| bus.lit_at_lock());
            }
        }
        for output in std::mem::take(&mut self.idle.dark) {
            self.power(output, true);
        }
        self.tell_screensaver();
        true
    }

    fn tell_screensaver(&mut self) {
        let has_one = |output: &OutputId| self.idle.savers.iter().any(|(on, _, black)| on == output && *black >= 1.);
        let outputs = self.outputs.ids();
        let is_on =
            outputs.iter().any(has_one) && outputs.iter().all(|output| has_one(output) || self.is_dark(*output));
        if std::mem::replace(&mut self.idle.is_saver_told, is_on) != is_on {
            self.tell_bus(|bus| bus.screensaver(is_on));
        }
    }

    /// Something that holds the displays or the machine came or went.
    pub(crate) fn holds_changed(&mut self) {
        self.needs_changed();
        let (now, held) = (self.now(), self.idle_held());
        let idle = &mut self.idle;
        let before = (idle.others.held, idle.games.held, idle.machine.held);
        idle.others.set(held.others, now);
        idle.games.set(held.games, now);
        idle.machine.set(held.machine, now);
        if before != (held.others, held.games, held.machine) {
            self.set_notify_held(held.others || held.games);
            self.look_at_idle();
        }
    }

    /// Does what the time has come for, and waits for what is next.
    pub(crate) fn look_at_idle(&mut self) {
        if let Some((_, timer)) = self.idle.timer.take() {
            self.cancel(timer);
        }
        if self.sleep.is_some() {
            // Where this clock goes on in a sleep, every wait would be over at the wake. That begins them anew.
            return;
        }
        let mut due = Due { now: self.now(), next: None };
        let settings = self.settings.clone();
        let (power, lock) = (&settings.power, &settings.lock);
        let outputs = self.outputs.ids();
        // Those that wear out where a picture stands still.
        let said = self.said_of_displays().into_iter();
        let oleds: BTreeSet<_> = said.filter(|(_, said)| said.oled == Some(true)).map(|(id, _)| id).collect();
        self.idle.dark.retain(|output| outputs.contains(output));
        let gone: Vec<_> = self.idle.art.keys().copied().filter(|id| !outputs.contains(id)).collect();
        for output in gone {
            self.stop_art(output);
        }
        self.idle.savers.retain(|(output, ..)| outputs.contains(output));
        for &(output, id, _) in &self.idle.savers {
            let Some(on) = self.outputs.rect(output) else { continue };
            let Some(node) = self.scene.node_mut(id) else { continue };
            let cover = Rect::new(0., 0., on.width, on.height);
            if node.rect.at_rest() != cover {
                node.rect = cover.into();
                if let Some(saver) = self.idle.art.get(&output)
                    && let Some((picture, _)) = saver.art
                    && let Some(art) = self.scene.node_mut(picture)
                {
                    art.rect = saver.rect(cover, art.rect.at_rest()).into();
                }
            }
        }
        let mut lock_now = false;
        let (mut goes_dark, mut listens) = (Vec::new(), false);
        for &output in &outputs {
            if self.idle.dark.contains(&output) {
                continue;
            }
            let marked = oleds.contains(&output).then_some(OLED);
            let or =
                |set: Option<u32>, usual: fn(Marked) -> u32| set.unwrap_or(marked.as_ref().map_or(0, |_| usual(OLED)));
            let saver = power.screensaver.unwrap_or_else(|| {
                if marked.is_some() || power.screen_off == 300 {
                    OLED.screensaver
                } else if power.screen_off > 300 {
                    300
                } else {
                    0
                }
            });
            let limit = or(power.game_idle, |marked| marked.game_idle);
            let first = [saver, power.screen_off].into_iter().filter(|seconds| *seconds > 0).min().unwrap_or(0);
            let since = self.idle.since((marked.is_some() && limit > 0).then_some(limit), first);
            listens |= marked.is_some() && limit > 0 && self.idle.games.held;
            if due.is(since, power.screen_off) {
                goes_dark.push(output);
                continue;
            }
            let savers = self.idle.savers.iter().filter(|(other, ..)| *other == output);
            let black = savers.fold(0., |most: f64, (.., black)| most.max(*black));
            if black < 1. && due.is(since, saver) {
                self.blacken(output, 1.);
                lock_now |= lock.on_screensaver;
            } else if black == 0. && power.dim && due.is(since, power.screen_off - power.screen_off / 5) {
                self.blacken(output, DIM);
            }
        }
        let are_dark = if outputs.is_empty() {
            // Somebody took the last one away, or it sleeps and looks like that. The session is locked all the same.
            self.are_all_dark() || due.is(self.idle.since(None, 0), power.screen_off)
        } else {
            self.idle.dark.len() + goes_dark.len() == outputs.len()
        };
        if are_dark {
            let since = *self.idle.all_dark.get_or_insert(due.now);
            // With no delay it comes before the displays go off, so that nothing else is on them when they are on again.
            // While the session ends it is behind the lock's picture only, and stays locked after a refusal when this is told.
            if lock.on_screen_off
                && (!self.is_locked() || self.is_ending())
                && (lock.delay == 0 || due.is(Some(since), lock.delay))
            {
                self.lock(Why::Idle);
            }
            self.power_new(false);
        }
        for output in goes_dark {
            self.stop_art(output);
            self.idle.dark.insert(output);
            self.power(output, false);
        }
        self.tell_screensaver();
        self.suspend_when_due(&mut due);
        self.idle.pads_count = listens;
        if listens && !std::mem::replace(&mut self.idle.pads_watched, true) {
            self.watch_pads(pads::Pads::default());
        }
        if let Some(next) = due.next {
            let timer = self.at(next, |state| {
                state.idle.timer = None;
                state.look_at_idle();
            });
            self.idle.timer = Some((next, timer));
        }
        // Taking the lock can change inhibitors, and then the new idle plan replaces this one.
        if lock_now && (!self.is_locked() || self.is_ending()) {
            self.lock(Why::Screensaver);
        }
    }

    fn watch_pads(&mut self, mut pads: pads::Pads) {
        let look = || {
            let moved = pads.moved();
            (pads, moved)
        };
        self.work(look, |state, (pads, moved)| {
            if moved {
                state.touched();
            }
            state.after(PADS, |state| {
                if state.idle.pads_count {
                    state.watch_pads(pads);
                } else {
                    state.idle.pads_watched = false;
                }
            });
        });
    }

    /// Has the machine sleep. The lock comes now, and not when logind says that it is time.
    pub(crate) fn fall_asleep(&mut self, how: Sleep, why: Why) {
        self.idle.sent = self.now();
        self.lock(why);
        self.tell_bus(|bus| bus.suspend(how));
    }

    /// How it sleeps unless something else is asked for.
    pub(crate) fn usual_sleep(&self) -> Sleep {
        if self.settings.power.hibernate_after > 0 { Sleep::ThenHibernate } else { Sleep::Suspend }
    }

    /// When that was last, in milliseconds.
    #[cfg(feature = "test-control")]
    pub(crate) fn fell_asleep(&self) -> u128 {
        (self.idle.sent - Time::ZERO).as_millis()
    }

    fn suspend_when_due(&mut self, due: &mut Due) {
        if self.idle.machine.held {
            return;
        }
        let since = self.idle.touched.max(self.idle.machine.ended).max(self.idle.sent);
        let [plugged, battery] = [self.settings.power.suspend_plugged, self.settings.power.suspend_battery];
        let seconds = match self.idle.battery {
            _ if plugged == battery => plugged,
            Some(true) => battery,
            Some(false) => plugged,
            // It is only asked when the answer counts.
            None => {
                let sooner = [plugged, battery].into_iter().filter(|seconds| *seconds > 0).min().unwrap_or(0);
                if due.is(Some(since), sooner) {
                    self.work(battery::is_used, |state, battery| {
                        state.idle.battery = Some(battery);
                        state.look_at_idle();
                    });
                }
                return;
            }
        };
        if due.is(Some(since), seconds) {
            tracing::info!("nobody was there for {seconds} s, so the machine sleeps");
            self.idle.battery = None;
            self.fall_asleep(self.usual_sleep(), Why::Sleep);
            due.is(Some(due.now), seconds);
        }
    }

    /// The remaining motion of the same push must not immediately wake the display.
    pub(crate) fn pushing_saver_corner(&mut self, by: dwerg_layout::Point) -> bool {
        let Some((output, corner, last)) = self.idle.saver_corner else { return false };
        let now = self.now();
        if self.is_dark(output)
            || now - last >= Duration::from_millis(500)
            || self.output_at(self.pointer()) != Some(output)
        {
            return false;
        }
        let Some(rect) = self.outputs.rect(output) else { return false };
        // Test the same dominant axis and edge as activation before consuming a relative event.
        if crate::input::corner::pushes(corner, rect, self.pointer(), by, by).is_some_and(|pressure| pressure > 0.) {
            self.idle.saver_corner = Some((output, corner, now));
            return true;
        }
        false
    }

    /// An explicit request bypasses idle delays but respects the usual lock preference.
    pub(crate) fn start_screensaver(&mut self, on: OutputId, corner: dwerg_settings::keys::Corner) {
        self.idle.saver_corner = Some((on, corner, self.now()));
        for output in self.outputs.ids() {
            if !self.idle.savers.iter().any(|&(id, _, black)| id == output && black >= 1.) {
                self.blacken(output, 1.);
            }
        }
        if self.settings.lock.on_screensaver && !self.is_locked() {
            self.lock(Why::Screensaver);
        }
    }

    /// Black over everything on an output, or a part of it. An OLED's pixels are off then, and come back at once.
    fn blacken(&mut self, output: OutputId, black: f64) {
        let place = self.desktop.layer(output, Layer::Saver).zip(self.outputs.rect(output));
        let Some((layer, on)) = place else { return };
        let mut opacity = Motion::at(0.);
        opacity.to(self.moment(), black, FADE);
        let color = Content::Color(lock::PLAIN.into());
        let node = Node { opacity: Value::Own(opacity), ..Node::new(Rect::new(0., 0., on.width, on.height), color) };
        if let Some(node) = self.scene.insert(layer, node) {
            self.idle.savers.push((output, node, black));
            if black >= 1. {
                self.start_art(output, node);
            }
            self.redraw(output);
        }
    }
}
