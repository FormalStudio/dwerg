//! Variable refresh: when a display has it, and that it is left off where the driver does not want it. There is no commit for
//! the switch. The next frame carries it, so no frame is lost or shown twice for it.
//!
//! From ShojiWM's `backend/tty/vrr.rs`, copyright (c) 2026 bea4dev, under the MIT licence.

use std::time::Duration;

use dwerg_render::Time;
use dwerg_settings::Vary;
use serde::Serialize;
use smithay::{
    backend::{
        drm::VrrSupport,
        renderer::{element::Id, utils::CommitCounter},
    },
    reexports::drm::control::connector,
};

use crate::work::Compositor;

/// A game that is drawn with the desktop plays once its pictures have come for so long, none of them later than this after the
/// last. A picture that stands still while it loads, or a few of them, are no reason to switch.
const PLAYS: Duration = Duration::from_secs(1);
const GAP: Duration = Duration::from_millis(100);

/// The rate stays variable for so long after the game has left. Apple's display controller sets its mode anew for each switch,
/// with a third of a second without a picture, and a game can leave for a moment: for a dialog of its own, or another window.
const LINGERS: Duration = Duration::from_secs(3);

/// What was refused is tried again after so long, and each further time after twice as long. A try can cost a frame.
const AGAIN: Duration = Duration::from_secs(1);

/// Why a rate that should vary does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Refusal {
    /// The driver or the display has none.
    Missing,
    /// The driver did not say whether there is one.
    Unknown,
    /// The driver did not take the switch.
    Switch,
    /// The switch would set a mode, and make the screen black for a moment.
    Mode,
    /// The driver did not take a frame with it.
    Frame,
}

/// What the switch needs of a display.
pub trait Control {
    fn is_on(&self) -> bool;
    fn is_capable(&self) -> Result<bool, String>;
    /// Whether an overlay plane is on. Smithay tries the switch with a picture in XRGB and the other planes as they are,
    /// and Apple's driver takes no such picture under an overlay plane, with a variable rate or without.
    fn is_overlaid(&self) -> bool;
    /// Whether the next commit sets a mode.
    fn sets_mode(&self) -> bool;
    fn turn(&mut self, on: bool) -> Result<(), String>;
}

/// The switch of one display in one mode.
#[derive(Debug)]
pub struct Vrr {
    when: Vary,
    forced: Option<bool>,
    /// A game was scanned out, or played for a while, and has not left the screen since. A menu over it is no reason to switch,
    /// which can be seen.
    game: bool,
    /// When a game last had it.
    had: Option<Time>,
    run: Option<Run>,
    refusal: Option<Refusal>,
    /// Which way was refused, and when that is tried again. What is refused then waits for so long.
    again: Option<(bool, Time)>,
    wait: Duration,
    /// When it last went on.
    since: Option<Time>,
}

/// Pictures of a game that is not scanned out, one soon after the other.
#[derive(Debug)]
struct Run {
    /// The last one, by all the parts it has.
    pictures: Vec<(Id, CommitCounter)>,
    since: Time,
    last: Time,
}

impl Vrr {
    pub fn new(when: Vary) -> Self {
        let (had, run, refusal, again, since, forced) = (None, None, None, None, None, None);
        Self { when, game: false, had, run, refusal, again, wait: AGAIN, since, forced }
    }

    /// The settings say something else.
    pub fn set(&mut self, when: Vary) {
        if self.when != when {
            self.had = None;
        }
        self.when = when;
    }

    pub fn override_game(&mut self, forced: Option<bool>) {
        self.forced = forced;
    }

    /// Why the last try failed, if it did.
    pub fn refusal(&self) -> Option<Refusal> {
        self.refusal
    }

    /// Notes whether a fullscreen game is on the display, and whether the last frame was its own buffer.
    pub fn saw(&mut self, game: bool, scanned_out: bool) {
        self.game = game && (self.game || scanned_out);
        if !game {
            self.run = None;
        }
    }

    /// Notes what a frame showed of a fullscreen game that no plane took.
    pub fn drew(&mut self, pictures: Vec<(Id, CommitCounter)>, now: Time) {
        let since = match &self.run {
            Some(run) if run.pictures == pictures => return,
            Some(run) if now - run.last <= GAP => run.since,
            _ => now,
        };
        self.game |= now - since >= PLAYS;
        self.run = Some(Run { pictures, since, last: now });
    }

    /// Has the next frame carry the right state. True when that frame has to leave the overlay planes alone first, so that the
    /// one after it can.
    pub fn sync(&mut self, output: &str, now: Time, control: &mut impl Control) -> bool {
        let has = self.forced.unwrap_or(self.when == Vary::Games && self.game);
        if has {
            self.had = Some(now);
        }
        let lingers = self.had.is_some_and(|had| now - had < LINGERS);
        let is_on = control.is_on();
        // A game that left keeps what it had, and is no reason to switch it on.
        let wanted = self.forced.unwrap_or(self.when == Vary::Always || has || lingers && is_on);
        if wanted == is_on {
            if !wanted && !lingers {
                (self.again, self.wait) = (None, AGAIN);
            }
            return false;
        }
        if self.again.is_some_and(|(on, again)| on == wanted && now < again) {
            return false;
        }
        if wanted && let Err(refusal) = Self::can(output, control) {
            self.failed(refusal, now);
            return false;
        }
        if control.is_overlaid() {
            return true;
        }
        if !wanted {
            match control.turn(false) {
                Ok(()) => tracing::info!(output, "its rate is fixed"),
                Err(error) => {
                    tracing::warn!(output, error, "its rate stays variable");
                    self.later(false, now);
                }
            }
            return false;
        }
        match Self::turn_on(output, control) {
            Ok(()) => (self.refusal, self.since) = (None, Some(now)),
            Err(refusal) => self.failed(refusal, now),
        }
        false
    }

    fn can(output: &str, control: &impl Control) -> Result<(), Refusal> {
        match control.is_capable() {
            Ok(true) => Ok(()),
            Ok(false) => {
                tracing::info!(output, "it has no variable rate");
                Err(Refusal::Missing)
            }
            Err(error) => {
                tracing::warn!(output, error, "whether its rate can vary is not known");
                Err(Refusal::Unknown)
            }
        }
    }

    fn turn_on(output: &str, control: &mut impl Control) -> Result<(), Refusal> {
        let sets_mode = control.sets_mode();
        if let Err(error) = control.turn(true) {
            tracing::warn!(output, error, "the driver does not let its rate vary");
            return Err(Refusal::Switch);
        }
        if !sets_mode && control.sets_mode() {
            if let Err(error) = control.turn(false) {
                tracing::error!(output, error, "a variable rate cannot be taken back");
            }
            tracing::warn!(output, "its rate could only vary after a new mode set, so it is fixed");
            return Err(Refusal::Mode);
        }
        tracing::info!(output, "its rate is variable");
        Ok(())
    }

    fn failed(&mut self, refusal: Refusal, now: Time) {
        self.refusal = Some(refusal);
        self.later(true, now);
    }

    /// What held for longer than the last wait has worked, so the waits begin anew. So they do for the other way.
    fn later(&mut self, on: bool, now: Time) {
        let worked = self.since.take().is_some_and(|since| now - since > self.wait / 2);
        if worked || self.again.is_some_and(|(before, _)| before != on) {
            self.wait = AGAIN;
        }
        self.again = Some((on, now + self.wait));
        self.wait = self.wait.saturating_mul(2);
    }

    /// The driver did not take a frame with it, which went out without.
    pub fn rejected(&mut self, output: &str, now: Time, error: &str) {
        self.failed(Refusal::Frame, now);
        tracing::warn!(output, error, "a frame was refused for the variable rate, so that is fixed now");
    }
}

/// A display's compositor, what it is connected to, and whether an overlay plane is on.
pub struct Display<'a>(pub &'a mut Compositor, pub connector::Handle, pub bool);

impl Control for Display<'_> {
    fn is_on(&self) -> bool {
        self.0.vrr_enabled()
    }

    fn is_capable(&self) -> Result<bool, String> {
        let support = self.0.vrr_supported(self.1).map_err(|error| error.to_string())?;
        Ok(matches!(support, VrrSupport::Supported | VrrSupport::RequiresModeset))
    }

    fn is_overlaid(&self) -> bool {
        self.2
    }

    fn sets_mode(&self) -> bool {
        self.0.surface().commit_pending()
    }

    fn turn(&mut self, on: bool) -> Result<(), String> {
        self.0.use_vrr(on).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        on: bool,
        capable: bool,
        sets_mode: bool,
        /// It cannot do it in a commit that sets no mode.
        needs_mode: bool,
        refuses: bool,
        /// It does not go off again.
        sticks: bool,
        overlaid: bool,
        turns: Vec<bool>,
    }

    impl Control for Fake {
        fn is_on(&self) -> bool {
            self.on
        }

        fn is_capable(&self) -> Result<bool, String> {
            Ok(self.capable)
        }

        fn is_overlaid(&self) -> bool {
            self.overlaid
        }

        fn sets_mode(&self) -> bool {
            self.sets_mode
        }

        fn turn(&mut self, on: bool) -> Result<(), String> {
            self.turns.push(on);
            if self.overlaid || (if on { self.refuses } else { self.sticks }) {
                return Err("refused".into());
            }
            self.on = on;
            self.sets_mode = on && self.needs_mode;
            Ok(())
        }
    }

    fn at(millis: u64) -> Time {
        Time::from_start(Duration::from_millis(millis))
    }

    fn capable() -> Fake {
        Fake { capable: true, ..Fake::default() }
    }

    #[test]
    fn game_panel_overrides_a_display_only_for_the_game() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Off), capable());
        let steps = [(Some(true), true), (None, false), (Some(true), true), (Some(false), false)];
        for (n, (forced, on)) in (0..).zip(steps) {
            vrr.override_game(forced);
            vrr.sync("DP-1", at(n * 3000), &mut display);
            assert_eq!(display.on, on);
        }
        vrr.set(Vary::Always);
        vrr.sync("DP-1", at(0), &mut display);
        assert!(!display.on);
        vrr.override_game(None);
        vrr.sync("DP-1", at(0), &mut display);
        assert!(display.on);
    }

    #[test]
    fn a_monitor_has_it_from_the_first_frame_of_a_game_until_that_leaves() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), capable());
        let steps = [
            (false, false, false),
            // A film, scanned out as well.
            (false, true, false),
            (true, false, false),
            (true, true, true),
            // Its menu, or something over it.
            (true, false, true),
            (false, false, false),
        ];
        for (n, (game, scanned_out, on)) in (0..).zip(steps) {
            vrr.saw(game, scanned_out);
            vrr.sync("DP-1", at(n * 3000), &mut display);
            assert_eq!(display.on, on, "game: {game}, scanned out: {scanned_out}");
        }
        assert_eq!(display.turns, [true, false]);
    }

    /// Shows pictures of a game that is not scanned out, each so long after the last, and says how many until its rate varies.
    fn plays(vrr: &mut Vrr, display: &mut Fake, begins: u64, apart: u64, count: usize) -> Option<usize> {
        let (id, mut commits) = (Id::new(), CommitCounter::default());
        (0..count).find(|n| {
            commits.increment();
            let now = at(begins + apart * *n as u64);
            vrr.saw(true, false);
            // Something else on the display is new as well.
            (0..2).for_each(|_| vrr.drew(vec![(id.clone(), commits)], now));
            vrr.sync("DP-1", now, display);
            display.on
        })
    }

    #[test]
    fn a_game_that_is_drawn_has_it_once_it_plays_and_until_it_leaves() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), capable());
        assert_eq!(plays(&mut vrr, &mut display, 0, 20, 1000), Some(50), "after a second");
        // Its menu stands still.
        vrr.saw(true, false);
        vrr.sync("DP-1", at(0), &mut display);
        assert!(display.on);
        vrr.saw(false, false);
        vrr.sync("DP-1", at(3000), &mut display);
        assert!(!display.on);
        assert_eq!(plays(&mut vrr, &mut display, 3010, 20, 50), None, "the next one begins anew");
        assert_eq!(display.turns, [true, false]);
    }

    #[test]
    fn a_game_that_leaves_for_a_moment_keeps_it() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), capable());
        plays(&mut vrr, &mut display, 0, 20, 100).unwrap();
        vrr.saw(false, false);
        vrr.sync("DP-1", at(1260), &mut display);
        // It is drawn again, and has to play for a while to count.
        plays(&mut vrr, &mut display, 1280, 20, 100).unwrap();
        (0..100).for_each(|n| {
            vrr.saw(true, false);
            vrr.drew(vec![(Id::new(), CommitCounter::default())], at(1300 + n * 20));
            vrr.sync("DP-1", at(1300 + n * 20), &mut display);
        });
        vrr.sync("DP-1", at(5000), &mut display);
        assert_eq!(display.turns, [true]);
        vrr.set(Vary::Off);
        vrr.sync("DP-1", at(5010), &mut display);
        assert!(!display.on, "the user's word counts at once");
    }

    #[test]
    fn a_game_that_loads_has_no_reason_to_switch() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), capable());
        assert_eq!(plays(&mut vrr, &mut display, 0, 200, 100), None, "a picture now and then");
        for round in 0..10 {
            assert_eq!(plays(&mut vrr, &mut display, 30_000 + round * 1000, 20, 40), None, "and rests between");
        }
        let still = vec![(Id::new(), CommitCounter::default())];
        for n in 0..200 {
            vrr.drew(still.clone(), at(60_000 + n * 20));
        }
        vrr.sync("DP-1", at(0), &mut display);
        assert!(display.turns.is_empty(), "the pointer moves over one that stands still");
    }

    #[test]
    fn a_game_that_is_drawn_sets_no_mode_for_it() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), Fake { needs_mode: true, ..capable() });
        assert_eq!(plays(&mut vrr, &mut display, 0, 20, 90), None);
        assert!(!display.sets_mode);
        assert_eq!(display.turns, [true, false]);
    }

    #[test]
    fn a_built_in_panel_has_it_without_a_game_from_its_mode_set_on() {
        let mut display = Fake { sets_mode: true, needs_mode: true, ..capable() };
        Vrr::new(Vary::Always).sync("eDP-1", at(0), &mut display);
        assert!(display.on);
    }

    #[test]
    fn a_display_that_cannot_is_left_alone_until_it_says_otherwise() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake::default());
        (0..100).for_each(|n| _ = vrr.sync("eDP-1", at(n * 10), &mut display));
        assert!(display.turns.is_empty());
        assert_eq!(vrr.refusal(), Some(Refusal::Missing));
        display.capable = true;
        vrr.sync("eDP-1", at(1000), &mut display);
        assert!(display.on);
    }

    #[test]
    fn a_game_under_something_on_an_overlay_plane_has_it_with_the_frame_after_the_next() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), Fake { overlaid: true, ..capable() });
        assert!(!vrr.sync("DP-2", at(0), &mut display), "nothing is asked of the desktop's frames");
        vrr.saw(true, true);
        assert!(vrr.sync("DP-2", at(10), &mut display));
        // That frame is still on its way.
        assert!(vrr.sync("DP-2", at(17), &mut display));
        assert!(display.turns.is_empty());
        display.overlaid = false;
        assert!(!vrr.sync("DP-2", at(24), &mut display));
        assert!(display.on);
        display.overlaid = true;
        assert!(!vrr.sync("DP-2", at(31), &mut display), "it can come back");
        assert_eq!((display.turns, vrr.refusal()), (vec![true], None));
    }

    #[test]
    fn what_was_refused_is_tried_again_and_less_often_each_time() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), Fake { refuses: true, ..capable() });
        vrr.saw(true, true);
        let tries = |vrr: &mut Vrr, display: &mut Fake, from: u64, to: u64| {
            let tried = |n: &u64| {
                let before = display.turns.len();
                vrr.sync("DP-2", at(n * 10), display);
                display.turns.len() > before
            };
            (from / 10..to / 10).filter(tried).map(|n| n * 10).collect::<Vec<_>>()
        };
        assert_eq!(tries(&mut vrr, &mut display, 0, 20_000), [0, 1000, 3000, 7000, 15_000]);
        assert_eq!(vrr.refusal(), Some(Refusal::Switch));
        vrr.saw(false, false);
        assert!(tries(&mut vrr, &mut display, 20_000, 30_000).is_empty());
        assert_eq!(vrr.refusal(), Some(Refusal::Switch), "the report can still tell");
        vrr.saw(true, true);
        assert_eq!(tries(&mut vrr, &mut display, 30_000, 32_000), [30_000, 31_000], "the next game begins anew");
        display.refuses = false;
        assert_eq!(tries(&mut vrr, &mut display, 32_000, 40_000), [33_000]);
        assert!(display.on && vrr.refusal().is_none());
    }

    #[test]
    fn a_game_that_leaves_under_an_overlay_plane_has_it_taken_back_without_one() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), capable());
        vrr.saw(true, true);
        vrr.sync("DP-2", at(0), &mut display);
        vrr.saw(false, false);
        display.overlaid = true;
        assert!(!vrr.sync("DP-2", at(1000), &mut display), "it keeps it for a while");
        assert!(vrr.sync("DP-2", at(3000), &mut display));
        display.overlaid = false;
        assert!(!vrr.sync("DP-2", at(3007), &mut display));
        assert!(!display.on);
        assert_eq!((display.turns, vrr.refusal()), (vec![true, false], None));
    }

    #[test]
    fn a_rate_that_stays_variable_is_asked_less_often_and_the_next_game_waits_for_none_of_it() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), Fake { sticks: true, ..capable() });
        vrr.saw(true, true);
        vrr.sync("DP-2", at(0), &mut display);
        vrr.saw(false, false);
        let mut tried = Vec::new();
        for now in (3000..12_000).step_by(10) {
            let before = display.turns.len();
            vrr.sync("DP-2", at(now), &mut display);
            tried.extend((display.turns.len() > before).then_some(now));
        }
        assert_eq!(tried, [3000, 4000, 6000, 10_000]);
        vrr.saw(true, true);
        vrr.sync("DP-2", at(12_000), &mut display);
        display.on = false;
        vrr.rejected("DP-2", at(12_010), "EINVAL");
        vrr.sync("DP-2", at(13_000), &mut display);
        assert!(!display.on);
        vrr.sync("DP-2", at(13_010), &mut display);
        assert!(display.on);
    }

    #[test]
    fn what_held_for_longer_than_the_last_wait_has_worked() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), capable());
        for (on, refused) in [(0, 10), (1010, 2510)] {
            vrr.sync("eDP-1", at(on), &mut display);
            assert!(std::mem::take(&mut display.on));
            vrr.rejected("eDP-1", at(refused), "EINVAL");
        }
        vrr.sync("eDP-1", at(3510), &mut display);
        assert!(display.on, "after a second again");
    }

    #[test]
    fn a_game_that_left_is_no_reason_to_try_again() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Games), Fake { refuses: true, ..capable() });
        vrr.saw(true, true);
        vrr.sync("DP-2", at(0), &mut display);
        vrr.saw(false, false);
        display.refuses = false;
        (0..50).for_each(|n| _ = vrr.sync("DP-2", at(n * 100), &mut display));
        assert_eq!(display.turns, [true]);
    }

    #[test]
    fn a_display_that_cannot_keeps_its_overlay_planes() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake { overlaid: true, ..Fake::default() });
        assert!((0..500).all(|n| !vrr.sync("HDMI-A-1", at(n * 10), &mut display)));
        assert!(display.turns.is_empty());
    }

    #[test]
    fn frames_refused_now_and_then_do_not_add_up() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), capable());
        for minute in (0..600_000).step_by(60_000) {
            vrr.sync("eDP-1", at(minute), &mut display);
            display.on = false;
            vrr.rejected("eDP-1", at(minute + 50_000), "EINVAL");
            vrr.sync("eDP-1", at(minute + 50_990), &mut display);
            assert!(!display.on);
            vrr.sync("eDP-1", at(minute + 51_000), &mut display);
            assert!(display.on);
        }
    }

    #[test]
    fn a_display_that_refuses_its_frames_is_asked_less_often_each_time() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), capable());
        let mut tried = Vec::new();
        for now in (0..10_000).step_by(10) {
            vrr.sync("eDP-1", at(now), &mut display);
            if std::mem::take(&mut display.on) {
                tried.push(now);
                vrr.rejected("eDP-1", at(now), "EINVAL");
            }
        }
        assert_eq!(tried, [0, 1000, 3000, 7000]);
        assert_eq!(vrr.refusal(), Some(Refusal::Frame));
    }

    #[test]
    fn no_mode_is_set_only_for_it() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake { needs_mode: true, ..capable() });
        (0..3).for_each(|_| _ = vrr.sync("eDP-1", at(0), &mut display));
        assert!(!display.on && !display.sets_mode);
        assert_eq!(display.turns, [true, false]);
        assert_eq!(vrr.refusal(), Some(Refusal::Mode));
    }
}
