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
