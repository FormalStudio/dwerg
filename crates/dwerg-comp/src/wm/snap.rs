//! Where a window goes that is let go at an edge.

use dwerg_layout::{Output, Place, Point, Tile};
use dwerg_settings::ScreenEdges;

/// How near to the left or right edge of the work area the pointer has to be, and how near to its upper or lower one for a
/// quarter.
const EDGE: f64 = 48.;
const CORNER: f64 = 96.;

/// What the place of the hand makes of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Snap {
    Maximized,
    Tile(Tile),
    /// It goes among windows that are laid out.
    Place(Place),
}

/// The pointer decides, and not the window.
pub(super) fn snap(output: &Output, at: Point, edges: ScreenEdges) -> Option<Snap> {
    if edges == ScreenEdges::Off {
        return None;
    }
    let (area, corners) = (output.work_area(), edges == ScreenEdges::Quarters);
    let top = corners && at.y < area.y + CORNER;
    let bottom = corners && at.y >= area.y + area.height - CORNER;
    let tile = if at.x < area.x + EDGE {
        match (top, bottom) {
            (true, _) => Tile::TopLeft,
            (_, true) => Tile::BottomLeft,
            _ => Tile::Left,
        }
    } else if at.x >= area.x + area.width - EDGE {
        match (top, bottom) {
            (true, _) => Tile::TopRight,
            (_, true) => Tile::BottomRight,
            _ => Tile::Right,
        }
    } else {
        // A work area that begins at the display's edge has that row of pixels.
        return (at.y < area.y.max(output.rect.y + 1.)).then_some(Snap::Maximized);
    };
    Some(Snap::Tile(tile))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use dwerg_layout::{Insets, OutputId, Rect};

    use super::*;

    #[test]
    fn the_edges_of_the_work_area_are_48_wide_and_the_panel_maximizes() {
        let reserved = Insets { top: 32., ..Insets::default() };
        let rect = Rect::new(1000., 0., 1920., 1080.);
        let output = Output { id: OutputId::new(1).unwrap(), rect, reserved, bar: reserved, notch: None };
        let at = |x: f64, y: f64| snap(&output, Point::new(1000. + x, y), ScreenEdges::Quarters);
        assert_eq!((at(47., 500.), at(48., 500.)), (Some(Snap::Tile(Tile::Left)), None));
        assert_eq!((at(1872., 500.), at(1871., 500.)), (Some(Snap::Tile(Tile::Right)), None));
        assert_eq!((at(900., 31.), at(900., 32.)), (Some(Snap::Maximized), None));
        assert_eq!((at(0., 127.), at(0., 128.)), (Some(Snap::Tile(Tile::TopLeft)), Some(Snap::Tile(Tile::Left))));
        assert_eq!((at(1919., 1079.), at(900., 1079.)), (Some(Snap::Tile(Tile::BottomRight)), None));
        let halves = snap(&output, Point::new(1000., 40.), ScreenEdges::Halves);
        assert_eq!(halves, Some(Snap::Tile(Tile::Left)));
        let bare = Output { reserved: Insets::default(), ..output };
        assert_eq!(snap(&bare, Point::new(1900., 0.), ScreenEdges::Halves), Some(Snap::Maximized));
    }
}
