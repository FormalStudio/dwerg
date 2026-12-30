//! Where a window can be that puts itself somewhere.

use dwerg_layout::{Point, Rect};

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

/// How far from the point it belongs to a menu can be and still be at it.
const TOUCH: f64 = 24.;

/// The place of a menu that belongs to a point at the edge of the free part of an output: its own if it is there already. The
/// end that is nearer to the edge comes to be at the point, and its side stays where it was if the point is under it.
pub(super) fn hung(rect: Rect, at: Point, free: Rect) -> Rect {
    let is_near = |from: f64, length: f64, at: f64| at >= from - TOUCH && at <= from + length + TOUCH;
    let is_over = is_near(rect.x, rect.width, at.x);
    if rect.moved_into(free) == rect && is_over && is_near(rect.y, rect.height, at.y) {
        return rect;
    }
    let x = if is_over { rect.x } else { at.x };
    let y = if at.y - free.y <= free.height / 2. { at.y } else { at.y - rect.height };
    Rect::new(x, y, rect.width, rect.height).moved_into(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_hangs_at_its_icon() {
        let (free, at) = (Rect::new(0., 30., 1000., 770.), Point::new(900., 30.));
        let hung = |x: f64, y: f64| {
            let Rect { x, y, .. } = hung(Rect::new(x, y, 200., 300.), at, free);
            (x, y)
        };
        assert_eq!(hung(700., 30.), (700., 30.), "its other corner is there");
        assert_eq!(hung(780., 44.), (780., 44.));
        // Under the bar, at the corner of the screen, and where the pointer was before.
        assert_eq!(hung(780., 0.), (780., 30.));
        assert_eq!(hung(0., 0.), (800., 30.));
        assert_eq!(hung(300., 400.), (800., 30.));
        let below = super::hung(Rect::new(0., 0., 200., 300.), Point::new(500., 799.), free);
        assert_eq!((below.x, below.y), (500., 499.), "a bar at the lower edge");
    }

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
