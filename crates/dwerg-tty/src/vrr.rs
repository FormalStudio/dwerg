//! Variable refresh: when a display has it, and that it is left off where the driver does not want it. There is no commit for
//! the switch. The next frame carries it, so no frame is lost or shown twice for it.
//!
//! From ShojiWM's `backend/tty/vrr.rs`, copyright (c) 2026 bea4dev, under the MIT licence.

use std::time::Duration;

use dwerg_render::Time;
use dwerg_settings::Vary;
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

/// What the switch needs of a display.
pub trait Control {
    fn is_on(&self) -> bool;
    fn is_capable(&self) -> Result<bool, String>;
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
    /// It is not tried again in this mode.
    refused: bool,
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
        Self { when, game: false, had: None, run: None, refused: false, forced: None }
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

    /// Whether the display or its driver has no variable rate, as far as that was tried.
    pub fn refused(&self) -> bool {
        self.refused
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

    /// Has the next frame carry the right state.
    pub fn sync(&mut self, output: &str, now: Time, control: &mut impl Control) {
        let has = self.forced.unwrap_or(self.when == Vary::Games && self.game);
        if has {
            self.had = Some(now);
        }
        let lingers = self.had.is_some_and(|had| now - had < LINGERS);
        let wanted = self.forced.unwrap_or(self.when == Vary::Always || has || lingers) && !self.refused;
        if wanted == control.is_on() {
            return;
        }
        if !wanted {
            match control.turn(false) {
                Ok(()) => tracing::info!(output, "its rate is fixed"),
                Err(error) => tracing::warn!(output, error, "its rate stays variable"),
            }
            return;
        }
        self.refused = true;
        match control.is_capable() {
            Ok(true) => {}
            Ok(false) => return tracing::info!(output, "it has no variable rate"),
            Err(error) => return tracing::warn!(output, error, "whether its rate can vary is not known"),
        }
        let sets_mode = control.sets_mode();
        match control.turn(true) {
            // A mode set only for this would make the screen black for a moment.
            Ok(()) if !sets_mode && control.sets_mode() => {
                if let Err(error) = control.turn(false) {
                    tracing::error!(output, error, "a variable rate cannot be taken back");
                }
                tracing::warn!(output, "its rate could only vary after a new mode set, so it is fixed");
            }
            Ok(()) => {
                self.refused = false;
                tracing::info!(output, "its rate is variable");
            }
            Err(error) => tracing::warn!(output, error, "the driver does not let its rate vary"),
        }
    }

    /// The driver did not take a frame with it, which went out without.
    pub fn rejected(&mut self, output: &str, error: &str) {
        self.refused = true;
        tracing::warn!(output, error, "a frame was refused for the variable rate, so that is fixed now");
    }
}

/// A display's compositor, and what it is connected to.
pub struct Display<'a>(pub &'a mut Compositor, pub connector::Handle);

impl Control for Display<'_> {
    fn is_on(&self) -> bool {
        self.0.vrr_enabled()
    }

    fn is_capable(&self) -> Result<bool, String> {
        let support = self.0.vrr_supported(self.1).map_err(|error| error.to_string())?;
        Ok(matches!(support, VrrSupport::Supported | VrrSupport::RequiresModeset))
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
        turns: Vec<bool>,
    }

    impl Control for Fake {
        fn is_on(&self) -> bool {
            self.on
        }

        fn is_capable(&self) -> Result<bool, String> {
            Ok(self.capable)
        }

        fn sets_mode(&self) -> bool {
            self.sets_mode
        }

        fn turn(&mut self, on: bool) -> Result<(), String> {
            self.turns.push(on);
            if on && self.refuses {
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
        assert_eq!(plays(&mut vrr, &mut display, 0, 20, 200), None);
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
    fn a_display_that_cannot_is_left_alone() {
        let mut display = Fake::default();
        Vrr::new(Vary::Always).sync("eDP-1", at(0), &mut display);
        assert!(display.turns.is_empty());
    }

    #[test]
    fn what_was_refused_is_not_tried_again() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake { refuses: true, ..capable() });
        (0..3).for_each(|_| vrr.sync("eDP-1", at(0), &mut display));
        assert_eq!(display.turns, [true]);

        let (mut vrr, mut display) = (Vrr::new(Vary::Always), capable());
        vrr.sync("eDP-1", at(0), &mut display);
        // The frame went out without it.
        display.on = false;
        vrr.rejected("eDP-1", "EINVAL");
        vrr.sync("eDP-1", at(0), &mut display);
        assert_eq!(display.turns, [true]);
    }

    #[test]
    fn no_mode_is_set_only_for_it() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake { needs_mode: true, ..capable() });
        (0..3).for_each(|_| vrr.sync("eDP-1", at(0), &mut display));
        assert!(!display.on && !display.sets_mode);
        assert_eq!(display.turns, [true, false]);
    }
}
