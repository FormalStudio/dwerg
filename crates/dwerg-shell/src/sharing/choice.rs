//! What there is to share and what the user has chosen of it. How that looks is in [`look`](super::look).

use crate::model::{Desktop, ShareKind, SharePurpose, ShareQuestion};

/// Something that can be shared, by the compositor's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    Display(u32),
    Window(u32),
}

/// The displays, the main one first, and then the windows, the one used last first.
pub fn choices(desktop: &Desktop, kinds: ShareKind) -> Vec<Choice> {
    let mut displays: Vec<_> = desktop.outputs.iter().map(|(id, output)| (!output.primary, *id)).collect();
    displays.sort_unstable();
    let displays = displays.into_iter().map(|(_, id)| Choice::Display(id));
    let windows = desktop.recent().filter(|(_, window)| !window.attached).map(|(id, _)| id);
    let displays = displays.filter(|_| kinds.contains(ShareKind::Display));
    displays.chain(windows.map(Choice::Window).filter(|_| kinds.contains(ShareKind::Window))).collect()
}

/// What is chosen for one question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chosen(Vec<Choice>);

impl Chosen {
    /// The user goes for this, or takes it back.
    pub fn press(&mut self, choice: Choice, several: bool) {
        if let Some(at) = self.0.iter().position(|chosen| *chosen == choice) {
            self.0.remove(at);
            return;
        }
        if !several {
            self.0.clear();
        }
        self.0.push(choice);
    }

    /// Drops what is not there any more. Whether something went.
    pub fn keep(&mut self, there: &[Choice]) -> bool {
        let before = self.0.len();
        self.0.retain(|choice| there.contains(choice));
        self.0.len() != before
    }

    pub fn has(&self, choice: Choice) -> bool {
        self.0.contains(&choice)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// In the order they were chosen in, which is that of the app's streams.
    pub fn all(&self) -> &[Choice] {
        &self.0
    }
}

/// Whether there is nothing to choose, so that a yes is all there is to say.
pub fn is_plain(question: &ShareQuestion) -> bool {
    !marks(question) && !question.kinds.intersects(ShareKind::Display | ShareKind::Window)
}

/// Whether the user marks something on the display itself.
pub fn marks(question: &ShareQuestion) -> bool {
    matches!(question.purpose, SharePurpose::Area | SharePurpose::Colour)
}

/// The rectangle between two corners, cut off at the edges of a display of this size: left, top, width and height. The whole
/// display for one that is no more than a press.
pub fn marked(from: (f64, f64), to: (f64, f64), size: (f64, f64)) -> [f64; 4] {
    /// Nobody draws less than this on purpose.
    const LEAST: f64 = 4.;
    let inside = |at: (f64, f64)| (at.0.clamp(0., size.0), at.1.clamp(0., size.1));
    let (from, to) = (inside(from), inside(to));
    let (left, top) = (from.0.min(to.0), from.1.min(to.1));
    let (width, height) = ((from.0 - to.0).abs(), (from.1 - to.1).abs());
    if width < LEAST || height < LEAST { [0., 0., size.0, size.1] } else { [left, top, width, height] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_takes_the_place_of_another_unless_the_app_takes_several() {
        let (display, window) = (Choice::Display(1), Choice::Window(1));
        let mut chosen = Chosen::default();
        chosen.press(display, false);
        chosen.press(window, false);
        assert_eq!(chosen.all(), [window]);
        chosen.press(display, true);
        assert_eq!(chosen.all(), [window, display]);
        chosen.press(window, true);
        assert_eq!(chosen.all(), [display]);
        assert!(chosen.keep(&[window]) && chosen.is_empty());
    }

    #[test]
    fn a_piece_is_marked_from_any_corner_and_a_press_is_all_of_it() {
        let size = (100., 80.);
        assert_eq!(marked((50., 60.), (10., 20.), size), [10., 20., 40., 40.]);
        assert_eq!(marked((50., 60.), (500., -3.), size), [50., 0., 50., 60.]);
        assert_eq!(marked((50., 60.), (51., 60.), size), [0., 0., 100., 80.]);
    }
}
