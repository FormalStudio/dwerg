//! Variable refresh: when a display has it, and that it is left off where the driver does not want it. There is no commit for
//! the switch. The next frame carries it, so no frame is lost or shown twice for it.
//!
//! From ShojiWM's `backend/tty/vrr.rs`, copyright (c) 2026 bea4dev, under the MIT licence.

use dwerg_settings::Vary;
use smithay::{backend::drm::VrrSupport, reexports::drm::control::connector};

use crate::work::Compositor;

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
    /// A game was scanned out and has not left the screen since. A menu over it is no reason to switch, which can be seen.
    game: bool,
    /// It is not tried again in this mode.
    refused: bool,
}

impl Vrr {
    pub fn new(when: Vary) -> Self {
        Self { when, game: false, refused: false, forced: None }
    }

    /// The settings say something else.
    pub fn set(&mut self, when: Vary) {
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
    }

    /// Has the next frame carry the right state.
    pub fn sync(&mut self, output: &str, control: &mut impl Control) {
        let wanted = match self.when {
            Vary::Always => true,
            Vary::Games => self.game,
            Vary::Off => false,
        };
        let wanted = self.forced.unwrap_or(wanted) && !self.refused;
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

    fn capable() -> Fake {
        Fake { capable: true, ..Fake::default() }
    }

    #[test]
    fn game_panel_overrides_a_display_only_for_the_game() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Off), capable());
        for (forced, on) in [(Some(true), true), (None, false), (Some(true), true), (Some(false), false)] {
            vrr.override_game(forced);
            vrr.sync("DP-1", &mut display);
            assert_eq!(display.on, on);
        }
        vrr.set(Vary::Always);
        vrr.sync("DP-1", &mut display);
        assert!(!display.on);
        vrr.override_game(None);
        vrr.sync("DP-1", &mut display);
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
        for (game, scanned_out, on) in steps {
            vrr.saw(game, scanned_out);
            vrr.sync("DP-1", &mut display);
            assert_eq!(display.on, on, "game: {game}, scanned out: {scanned_out}");
        }
        assert_eq!(display.turns, [true, false]);
    }

    #[test]
    fn a_built_in_panel_has_it_without_a_game_from_its_mode_set_on() {
        let mut display = Fake { sets_mode: true, needs_mode: true, ..capable() };
        Vrr::new(Vary::Always).sync("eDP-1", &mut display);
        assert!(display.on);
    }

    #[test]
    fn a_display_that_cannot_is_left_alone() {
        let mut display = Fake::default();
        Vrr::new(Vary::Always).sync("eDP-1", &mut display);
        assert!(display.turns.is_empty());
    }

    #[test]
    fn what_was_refused_is_not_tried_again() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake { refuses: true, ..capable() });
        (0..3).for_each(|_| vrr.sync("eDP-1", &mut display));
        assert_eq!(display.turns, [true]);

        let (mut vrr, mut display) = (Vrr::new(Vary::Always), capable());
        vrr.sync("eDP-1", &mut display);
        // The frame went out without it.
        display.on = false;
        vrr.rejected("eDP-1", "EINVAL");
        vrr.sync("eDP-1", &mut display);
        assert_eq!(display.turns, [true]);
    }

    #[test]
    fn no_mode_is_set_only_for_it() {
        let (mut vrr, mut display) = (Vrr::new(Vary::Always), Fake { needs_mode: true, ..capable() });
        (0..3).for_each(|_| vrr.sync("eDP-1", &mut display));
        assert!(!display.on && !display.sets_mode);
        assert_eq!(display.turns, [true, false]);
    }
}
