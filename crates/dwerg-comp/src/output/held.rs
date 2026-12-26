//! How long a display that is gone counts as there, so that nothing moves for a link that only drops, and what ends that.

use std::{collections::BTreeSet, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Command, OutputId, Point};
use dwerg_settings::Action;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::Outputs;
use crate::{State, backend::OutputInfo, time::TimerId};

/// From a loss to the end of the wait. Another loss begins it anew for all.
const WAIT: Duration = Duration::from_millis(1500);
/// From the first loss on, however many more there are.
const ALL: Duration = Duration::from_secs(3);
/// From when the screens are on again. A monitor that was switched off takes some time to say that it is there.
const WAKES: Duration = Duration::from_secs(5);

/// What the outputs keep of this.
#[derive(Default)]
pub(super) struct Held {
    waits: Waits,
    timer: Option<TimerId>,
    /// All displays of the session, in the order in which they came. A monitor that comes later takes the place of no other,
    /// and is the first one only while those before it are away.
    order: Vec<OutputId>,
    /// All displays that the session began with are lit or stay away. Until then the backend's order counts, and not which of
    /// them was lit first.
    has_begun: bool,
    /// The key that is pressed now was for something that could not be seen.
    blind: bool,
    /// The layout is to change once no hand holds anything.
    pub(super) waits_for_hand: bool,
    /// The wait is over, and only a hand holds up the end of it.
    over: bool,
}

impl Held {
    /// How long something is waited for, which a test may have shortened.
    pub(super) fn wait(&self, wait: Duration) -> Duration {
        self.waits.wait(wait)
    }

    pub(super) fn holds(&self, output: OutputId) -> bool {
        self.waits.holds(output)
    }

    /// Whether the session has had no display yet.
    pub(super) fn is_new(&self) -> bool {
        self.order.is_empty()
    }

    pub(super) fn sort(&mut self, all: &mut [OutputInfo]) {
        if !self.has_begun && self.waits.is_empty() {
            self.order.clear();
        }
        let new = all.iter().map(|info| info.id).filter(|id| !self.order.contains(id)).collect::<Vec<_>>();
        self.order.extend(new);
        all.sort_by_key(|info| self.order.iter().position(|id| *id == info.id));
    }

    /// The same for some that may not have come yet.
    pub(super) fn sort_ids(&self, all: &mut [OutputId]) {
        all.sort_by_key(|id| self.order.iter().position(|known| known == id).unwrap_or(usize::MAX));
    }
}

/// The displays that are held. It has no clock: each event comes with its time, and [`due`](Self::due) says when to ask again.
#[derive(Debug, Default)]
struct Waits {
    lost: BTreeSet<OutputId>,
    /// The loss from which [`ALL`] counts.
    first: Option<Time>,
    /// When the last one came back that was held.
    whole: Option<Time>,
    /// When the wait is over, or none while nobody looks at the screens.
    until: Option<Time>,
    /// The screens are off or the session is locked, so losses are only noted.
    unwatched: bool,
    /// The screens are off.
    dark: bool,
    /// Until when those are waited for that were off with the screens.
    wakes: Option<Time>,
    /// All waits are so many times shorter, for tests on a real clock. With 0 they are what they are.
    haste: u32,
}

impl Waits {
    fn wait(&self, wait: Duration) -> Duration {
        wait / self.haste.max(1)
    }

    fn holds(&self, output: OutputId) -> bool {
        self.lost.contains(&output)
    }

    fn is_empty(&self) -> bool {
        self.lost.is_empty()
    }

    /// A display is gone, and nobody knows why.
    fn lost(&mut self, output: OutputId, now: Time) {
        // One that comes and goes all the time is one loss.
        if self.lost.is_empty() && self.whole.is_none_or(|whole| now >= whole + self.wait(WAIT)) {
            self.first = None;
        }
        if !self.lost.insert(output) || self.unwatched {
            return;
        }
        let first = *self.first.get_or_insert(now);
        let until = (now + self.wait(WAIT)).min(first + self.wait(ALL));
        self.until = Some(self.wakes.map_or(until, |wakes| until.max(wakes)));
    }

    /// A display is there again.
    fn back(&mut self, output: OutputId, now: Time) {
        if self.lost.remove(&output) && self.lost.is_empty() {
            (self.whole, self.until) = (Some(now), None);
        }
    }

    /// Whether the screens are off from now on, and whether they show the lock.
    fn watched(&mut self, dark: bool, locked: bool, now: Time) {
        if self.dark != dark {
            self.dark = dark;
            self.wakes = (!dark).then(|| now + self.wait(WAKES));
        }
        if self.unwatched == (dark || locked) {
            return;
        }
        self.unwatched = dark || locked;
        let until = now + self.wait(WAIT);
        let until = self.wakes.map_or(until, |wakes| until.max(wakes));
        self.until = (!self.unwatched && !self.lost.is_empty()).then_some(until);
    }

    /// When the wait is over, unless something happens before.
    fn due(&self) -> Option<Time> {
        self.until
    }

    /// The wait is over, because it was long enough or because somebody uses what they cannot see. The next loss is a new one.
    fn end(&mut self) {
        self.lost.clear();
        (self.first, self.whole, self.until) = (None, None, None);
    }
}

impl Outputs {
    /// Whether a display is on its way, or is gone and counts as there.
    pub(crate) fn waits_for_any(&self) -> bool {
        !self.held.waits.is_empty() || self.entries.values().any(|entry| entry.coming.is_some())
    }

    /// Whether a display that no lid covers is waited for, and not for longer than the wait takes, or while all are off and
    /// nobody looks.
    pub(crate) fn waits_for_monitor(&self) -> bool {
        (self.dark || self.held.waits.due().is_some())
            && self.entries.iter().any(|(id, entry)| self.held.holds(*id) && !entry.info.builtin)
    }
}

impl State {
    /// The lid covers the panel, so it is known why that is gone. One that is on its way back goes when it is lit.
    pub(crate) fn wait_for_no_panel(&mut self) {
        let now = self.now();
        for (id, entry) in &self.outputs.entries {
            if entry.info.builtin && entry.coming.is_none() {
                self.outputs.held.waits.back(*id, now);
            }
        }
    }

    /// Looks whether the session still waits for a display that it began with.
    pub(super) fn look_at_start(&mut self) {
        let waits =
            self.outputs.with_coming().into_iter().any(|id| self.outputs.is_new(id)) || self.backend.brings_more();
        self.outputs.held.has_begun |= !waits && !self.outputs.held.is_new();
    }

    /// Has everything that waits for a display do so this many times shorter.
    #[cfg_attr(not(feature = "test-control"), allow(dead_code))]
    pub(crate) fn hasten_displays(&mut self, times: u32) {
        self.outputs.held.waits.haste = times;
    }

    /// Notes which outputs are missing among these, and which are back.
    pub(super) fn note_lost(&mut self, all: &[OutputInfo]) {
        let now = self.now();
        for id in self.outputs.ids() {
            let there = all.iter().any(|info| info.id == id);
            if !there && !self.outputs.held.holds(id) {
                tracing::info!(?id, "a display is gone, and is held");
                self.outputs.held.waits.lost(id, now);
                self.hold_frames(id);
            } else if there && self.outputs.held.holds(id) {
                self.outputs.held.waits.back(id, now);
                self.go_on_with_frames(id);
            }
        }
        self.outputs.held.over &= !self.outputs.held.waits.is_empty();
    }

    /// Looks again when the wait is over.
    pub(super) fn wait_for_lost(&mut self) {
        if let Some(timer) = self.outputs.held.timer.take() {
            self.cancel(timer);
        }
        if let Some(due) = self.outputs.held.waits.due() {
            self.outputs.held.timer = Some(self.at(due, |state| {
                state.outputs.held.timer = None;
                state.give_up_lost();
            }));
        }
    }

    /// The displays that are held are gone: the wait is over, or it is known why they went. Everything on them goes to where it
    /// belongs without them.
    pub fn give_up_lost(&mut self) {
        if self.outputs.held.waits.is_empty() {
            return;
        }
        if self.is_held_up() {
            (self.outputs.held.over, self.outputs.held.waits_for_hand) = (true, true);
            return;
        }
        // The pointer goes to where the workspaces do, at the same share of the display.
        let at = self.pointer();
        // One that has a window stays on that.
        let on = self
            .output_in_use()
            .filter(|id| self.outputs.held.holds(*id) && !self.pointer_has_window())
            .and_then(|id| self.outputs.rect(id));
        // One that is on its way back goes on with that, as one that is new.
        let held = self.outputs.entries.iter_mut().filter(|(id, _)| self.outputs.held.holds(**id));
        let coming = held.filter_map(|(_, entry)| {
            let mut coming = entry.coming.take()?;
            Some((coming.info.take()?, coming))
        });
        let coming: Vec<_> = coming.collect();
        self.outputs.held.waits.end();
        self.outputs.held.over = false;
        self.wait_for_lost();
        self.settle_outputs(self.backend.outputs());
        coming.into_iter().for_each(|(info, before)| self.comes_as_new(info, before));
        let to = self.desktop.layout().primary_output().and_then(|id| self.outputs.rect(id));
        if let (Some(from), Some(to)) = (on, to) {
            let share = |at: f64, start: f64, length: f64| ((at - start) / length).clamp(0., 1.);
            let (x, y) = (share(at.x, from.x, from.width), share(at.y, from.y, from.height));
            let to = Point::new(to.x + (x * to.width).min(to.width - 1.), to.y + (y * to.height).min(to.height - 1.));
            self.set_pointer(to);
            self.refresh_pointer();
            self.place_cursor();
        }
    }

    /// The display on which a hand holds something of the desktop: a window or its border, an object of the shell, or the
    /// desktop itself. What an app or a game has does not count, for that can be held for hours.
    fn hand_on(&self) -> Option<OutputId> {
        let at = self.window_held_at().or_else(|| self.object_held_at());
        at.and_then(|at| self.output_at(at)).or_else(|| self.swiped()).filter(|_| !self.is_locked())
    }

    /// Whether the layout has to stay as it is for a hand. One on a display that is held sees nothing there, and goes along.
    pub(super) fn is_held_up(&self) -> bool {
        self.hand_on().is_some_and(|output| !self.outputs.held.holds(output))
    }

    /// Does what a hand has held up, once it has let go.
    pub(crate) fn look_at_hands(&mut self) {
        if !self.outputs.held.waits_for_hand || self.is_held_up() {
            return;
        }
        self.outputs.held.waits_for_hand = false;
        if self.outputs.held.over {
            self.give_up_lost();
        } else {
            self.settle_outputs(self.backend.outputs());
        }
    }

    /// Whether somebody looks at the screens. While nobody does, a display that goes is only noted: it is off, and drops its link
    /// for that.
    pub(crate) fn screens_are_watched(&mut self) {
        let (now, dark, locked) = (self.now(), self.outputs.dark, self.is_locked());
        self.outputs.held.waits.watched(dark, locked, now);
        self.wait_for_lost();
        // Without an end to the wait a panel behind a closed lid would stay dark for as long.
        if self.a_panel_is_left_out() {
            self.settle_outputs(self.backend.outputs());
        }
    }

    /// Somebody uses what is on an output. If they cannot see it, everything goes to where they can.
    fn is_looked_for(&mut self, output: Option<OutputId>) -> bool {
        let held = output.is_some_and(|output| self.outputs.held.holds(output)) && !self.is_locked();
        if held {
            self.give_up_lost();
        }
        held
    }

    fn output_of_focus(&self) -> Option<OutputId> {
        self.window_output(self.desktop.layout().focus()?)
    }

    /// A key goes down. One for a window that cannot be seen brings it into view, before the window gets the key. A game that has
    /// the pointer goes on without that.
    pub(crate) fn key_is_aimed(&mut self, key: u32) {
        self.outputs.held.blind =
            !is_modifier(key) && !self.pointer_is_locked() && self.is_looked_for(self.output_of_focus());
    }

    /// The pointer moves or is pressed.
    pub(crate) fn pointer_is_aimed(&mut self) {
        if !self.pointer_is_locked() {
            self.is_looked_for(self.output_in_use());
        }
    }

    /// Whether an action is only to bring into view what it is for, since whoever asked for it could not see that.
    pub(crate) fn is_blind(&mut self, action: Action) -> bool {
        let blind = self.outputs.held.blind || self.is_looked_for(self.output_of_focus());
        blind && action.is_for_a_window()
    }

    /// What the key is bound to is done.
    pub(crate) fn key_was_aimed(&mut self) {
        self.outputs.held.blind = false;
    }

    /// All displays are looked at, as in the overview.
    pub(crate) fn all_are_used(&mut self) {
        self.give_up_lost();
    }

    /// A command that is about something on a display that cannot be seen.
    pub(crate) fn command_is_aimed(&mut self, command: &Command) {
        if self.outputs.held.waits.is_empty() {
            return;
        }
        let layout = self.desktop.layout();
        let on = match command {
            Command::ActivateWindow(window) => self.window_output(*window),
            Command::ActivateWorkspace(id) => {
                layout.outputs().map(|output| output.id).find(|output| layout.workspaces(*output).any(|w| w.id == *id))
            }
            Command::AddWindow(new) => {
                let parent = new.parent.and_then(|parent| self.window_output(parent));
                parent.or(new.output).or_else(|| layout.output_in_use())
            }
            _ => None,
        };
        self.is_looked_for(on);
    }

    /// How long a window on a display that is held waits for its callback, by the clock of that display. None for any other.
    pub(crate) fn held_wait(&self, root: &WlSurface) -> Option<Duration> {
        self.outputs.held.waits.due()?;
        let output = self.output_of(root).filter(|output| self.outputs.held.holds(*output))?;
        let window = self.xdg.window(root)?;
        let period = Duration::from_secs(1000) / self.outputs.info(output)?.refresh.max(1) as u32;
        let past = self.now().since_start().as_nanos() % period.as_nanos().max(1);
        self.desktop.layout().is_visible(window).then(|| period - Duration::from_nanos(past as u64))
    }
}

/// Whether a key does nothing by itself, and only says what the next one means.
fn is_modifier(key: u32) -> bool {
    matches!(key, 29 | 42 | 54 | 56 | 58 | 97 | 100 | 125 | 126)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    fn at(milliseconds: u64) -> Time {
        Time::from_start(Duration::from_millis(milliseconds))
    }

    fn o(raw: u32) -> OutputId {
        OutputId::new(raw).unwrap()
    }

    #[test]
    fn a_second_loss_begins_the_wait_anew_for_both() {
        let mut waits = Waits::default();
        waits.lost(o(1), at(0));
        assert_eq!(waits.due(), Some(at(1500)));
        waits.lost(o(2), at(1000));
        assert_eq!(waits.due(), Some(at(2500)));
        waits.back(o(1), at(1200));
        assert!(waits.holds(o(2)) && !waits.holds(o(1)));
        waits.back(o(2), at(1300));
        assert_eq!(waits.due(), None);
    }

    #[test]
    fn all_waits_together_last_three_seconds() {
        let mut waits = Waits::default();
        for start in (0..3000).step_by(500) {
            waits.lost(o(1), at(start));
            assert!(waits.due().unwrap() <= at(3000));
            waits.back(o(1), at(start + 100));
        }
        waits.lost(o(1), at(4500));
        assert_eq!(waits.due(), Some(at(6000)), "it was there long enough for a new loss");
        waits.end();
        waits.lost(o(1), at(6100));
        assert_eq!(waits.due(), Some(at(7600)), "and after a wait that is over the next one is new");
    }

    #[test]
    fn what_goes_while_the_screens_are_off_is_looked_at_later() {
        let mut waits = Waits::default();
        waits.watched(true, false, at(0));
        waits.lost(o(1), at(100));
        assert_eq!(waits.due(), None);
        waits.watched(false, false, at(60_000));
        assert_eq!(waits.due(), Some(at(65_000)));
        waits.lost(o(2), at(60_500));
        assert_eq!(waits.due(), Some(at(65_000)), "one that is late to drop its link has as long");
        waits.back(o(1), at(61_000));
        waits.back(o(2), at(61_000));
        assert_eq!(waits.due(), None);
        waits.lost(o(1), at(70_000));
        assert_eq!(waits.due(), Some(at(71_500)));
    }

    #[test]
    fn a_wait_that_runs_stands_still_while_nobody_looks() {
        let mut waits = Waits::default();
        waits.lost(o(1), at(0));
        waits.watched(true, false, at(1000));
        assert!(waits.holds(o(1)) && waits.due().is_none());
        waits.watched(false, false, at(9000));
        assert_eq!(waits.due(), Some(at(14_000)));
    }

    #[test]
    fn a_monitor_wakes_with_the_screens_and_not_with_the_session() {
        let mut waits = Waits::default();
        waits.watched(false, true, at(0));
        waits.watched(false, false, at(1000));
        waits.lost(o(1), at(1200));
        assert_eq!(waits.due(), Some(at(2700)), "they were on all the time");
        waits.end();
        waits.watched(false, true, at(10_000));
        waits.watched(true, true, at(11_000));
        waits.lost(o(1), at(11_100));
        waits.watched(false, true, at(20_000));
        assert_eq!(waits.due(), None);
        waits.watched(false, false, at(22_000));
        assert_eq!(waits.due(), Some(at(25_000)), "from when they went on");
    }

    #[test]
    fn no_wait_is_longer_than_it_may_be() {
        let mut random = 1_u64;
        let mut below = |most: u64| {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (random >> 33) % most
        };
        for row in 0..10_000 {
            let mut waits = Waits::default();
            // For how long each of three displays was away, and from when the screens are looked at.
            let (mut now, mut watched, mut since) = (0, true, 0);
            let mut away = [None; 3];
            for _ in 0..30 {
                now += below(900);
                if let Some(due) = waits.due().filter(|due| *due <= at(now)) {
                    for (i, away) in away.iter_mut().enumerate() {
                        let from = away.take();
                        assert_eq!(waits.holds(o(i as u32 + 1)), from.is_some(), "row {row}");
                        let most = |from: u64| if since > 0 { from.max(since) + 5000 } else { from + 3000 };
                        assert!(from.is_none_or(|from| due <= at(most(from))), "row {row}: {from:?} until {due:?}");
                    }
                    waits.end();
                }
                match below(9) {
                    0 => {
                        watched = !watched;
                        waits.watched(!watched && below(2) == 0, !watched, at(now));
                        since = if watched { now } else { since };
                    }
                    i => {
                        let i = (i % 3) as usize;
                        if away[i].take().is_some() {
                            waits.back(o(i as u32 + 1), at(now));
                        } else {
                            away[i] = Some(now);
                            waits.lost(o(i as u32 + 1), at(now));
                        }
                    }
                }
                let held = away.iter().any(Option::is_some);
                assert_eq!((waits.due().is_some(), waits.is_empty()), (held && watched, !held), "row {row}");
            }
        }
    }
}
