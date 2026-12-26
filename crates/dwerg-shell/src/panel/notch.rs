//! The part of a display that is not there, and what the bar keeps free around it.

use dwerg_ui::gpui::{Bounds, Pixels, px};

/// How far everything stays away from it.
const CLEAR: Pixels = px(5.);
/// How far the ends of the bar are from the edges. A panel with a notch has round corners, and so far in, the light behind a
/// button is as far from the curve as from the edges.
pub const INSET: Pixels = px(1.);

/// A notch in the upper edge of a display, in the coordinates of its bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notch(Bounds<Pixels>);

impl Notch {
    /// Of what the compositor says of the display. On one that is turned it is at another edge, where no bar is.
    pub fn new(hole: Bounds<Pixels>) -> Option<Self> {
        let is_there = hole.size.width > px(0.) && hole.size.height > px(0.);
        (is_there && hole.origin.x > px(0.) && hole.origin.y <= px(0.)).then_some(Self(hole))
    }

    /// How high a bar is that has the notch in it.
    pub fn height(&self) -> Pixels {
        (self.0.bottom() + CLEAR).ceil()
    }

    /// From where to where nothing of the bar can be.
    pub fn gap(&self) -> (Pixels, Pixels) {
        ((self.0.left() - CLEAR).floor(), (self.0.right() + CLEAR).ceil())
    }

    /// Whether something in the bar would be behind it.
    pub fn is_behind(&self, rect: Bounds<Pixels>) -> bool {
        let (from, to) = self.gap();
        rect.left() < to && rect.right() > from
    }
}

#[cfg(test)]
mod tests {
    use dwerg_ui::gpui::{point, size};

    use super::*;

    fn hole(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) }
    }

    /// As `docs/design/now-playing/geometry.json` has it from GNOME on the same panel.
    #[test]
    fn the_bar_of_a_macbook_is_as_high_as_in_gnome_and_free_where_it_is_there() {
        let notch = Notch::new(hole(664., 0., 184., 31.5)).unwrap();
        assert_eq!((notch.height(), notch.gap()), (px(37.), (px(659.), px(853.))));
    }

    #[test]
    fn a_display_without_one_or_that_is_turned_has_none_in_its_bar() {
        for hole in [hole(0., 0., 0., 0.), hole(1474., 400., 38., 185.), hole(0., 400., 38., 185.)] {
            assert_eq!(Notch::new(hole), None);
        }
        assert_eq!(Notch::new(hole(664., 950., 184., 32.)), None, "on its head");
    }
}
