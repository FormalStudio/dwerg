//! Where things are in X11, which has points of its own: one size of text holds for all screens there, so its desktop is
//! ours times a scale. Every place and size on its way to X11 or from there goes through here.

use dwerg_layout::{Point, Rect};
use smithay::utils::{Logical, Rectangle, Size};

/// Points of X11 for each of the desktop's.
const SCALE: f64 = 1.;

/// A length or a coordinate of the X11 protocol, which has 16 bits for it.
fn whole(value: f64) -> i32 {
    value.round().clamp(i16::MIN.into(), i16::MAX.into()) as i32
}

/// A rectangle of the desktop in X11.
pub(super) fn to_x11(rect: Rect) -> Rectangle<i32, Logical> {
    let size = Size::new(whole(rect.width * SCALE).max(1), whole(rect.height * SCALE).max(1));
    Rectangle::new((whole(rect.x * SCALE), whole(rect.y * SCALE)).into(), size)
}

/// A rectangle of X11 on the desktop.
pub(super) fn from_x11(rect: Rectangle<i32, Logical>) -> Rect {
    let [x, y, width, height] = [rect.loc.x, rect.loc.y, rect.size.w, rect.size.h].map(|side| f64::from(side) / SCALE);
    Rect::new(x, y, width, height)
}

/// How much of the top of a window can be taken by a hand when it lies like this.
const GRIP: (f64, f64) = (48., 24.);

/// The place of a window whose top a hand can still reach: its own, or the nearest one in the free part of an output.
pub(super) fn reachable(rect: Rect, areas: &[Rect]) -> Rect {
    let held = |area: &Rect| {
        let across = (rect.x + rect.width).min(area.x + area.width) - rect.x.max(area.x);
        let down = area.y + area.height - rect.y;
        rect.y >= area.y && across >= GRIP.0.min(rect.width) && down >= GRIP.1.min(rect.height)
    };
    if areas.iter().any(held) {
        return rect;
    }
    let middle = |rect: Rect| Point::new(rect.x + rect.width / 2., rect.y + rect.height / 2.);
    let far = |area: &&Rect| {
        let (from, to) = (middle(rect), middle(rect.moved_into(**area)));
        (from.x - to.x).abs() + (from.y - to.y).abs()
    };
    areas.iter().min_by(|a, b| far(a).total_cmp(&far(b))).map_or(rect, |area| rect.moved_into(*area))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_stays_where_it_is_when_its_top_can_be_reached() {
        let areas = [Rect::new(0., 30., 1000., 770.), Rect::new(1000., 0., 500., 500.)];
        let at = |x: f64, y: f64| {
            let Rect { x, y, .. } = reachable(Rect::new(x, y, 300., 200.), &areas);
            (x, y)
        };
        assert_eq!(at(40., 30.), (40., 30.));
        assert_eq!(at(-200., 700.), (-200., 700.));
        assert_eq!(at(1400., 100.), (1400., 100.));
        // Under the bar, over the lower edge, and where a display was.
        assert_eq!(at(40., 0.), (40., 30.));
        assert_eq!(at(40., 790.), (40., 600.));
        assert_eq!(at(3000., 100.), (1200., 100.));
    }
}
