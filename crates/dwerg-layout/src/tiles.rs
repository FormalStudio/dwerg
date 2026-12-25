//! What the layouts that arrange every window have in common.

use std::collections::BTreeMap;

use crate::{Arrangement, Axis, Field, Node, Rect, Side, Size, WindowId, resolve::Seen};

impl<'a> Field<'a> {
    /// The least room that a window takes.
    pub(crate) fn least(&self, id: WindowId) -> Size {
        self.windows.get(&id).copied().unwrap_or_default().least()
    }

    /// Where each window is that has a tile, by its own place and not by what it covers.
    pub(crate) fn tiles(&self, arrangement: &Arrangement) -> BTreeMap<WindowId, Rect> {
        self.tree(Seen::Bare(None), arrangement).tiles().collect()
    }

    /// Whether a window that has a tile would have none.
    pub(crate) fn loses(&self, was: &Arrangement, next: &Arrangement) -> bool {
        let next = self.resolve(next).places;
        !self.resolve(was).places.keys().all(|id| next.contains_key(id))
    }

    /// The nearest tile on a side of a window. Among several, the one used last.
    pub(crate) fn toward(&self, arrangement: &Arrangement, id: WindowId, side: Side) -> Option<WindowId> {
        let tiles = self.tiles(arrangement);
        nearest(&tiles, *tiles.get(&id)?, side, |id| self.windows.get(&id)?.used)
    }

    /// The arrangement after a window moved one step to a side, or none where no tile lies there. Where all are at their
    /// smallest sizes the near half of a place may be where the window is already: that is no step.
    pub(crate) fn moved(&self, last: &Arrangement, id: WindowId, side: Side) -> Option<Arrangement> {
        let mut next = last.clone();
        step(&mut next, id, self.toward(last, id, side)?, side);
        if self.tiles(&next) == self.tiles(last) {
            let other = self.toward(&next, id, side)?;
            step(&mut next, id, other, side);
        }
        Some(next)
    }

    /// The first of these arrangements in which a window has another size than now.
    pub(crate) fn resized(
        &self,
        last: &Arrangement,
        id: WindowId,
        mut all: impl Iterator<Item = Arrangement>,
    ) -> Option<Arrangement> {
        let size = |arrangement: &Arrangement| self.tree(Seen::Bare(None), arrangement).place(id).map(Rect::size);
        let now = size(last)?;
        all.find(|next| size(next).is_some_and(|size| size != now))
    }
}

/// The nearest tile that lies on a side of a place and shares a part of that side that can be seen: 8 pixels, or half of
/// the shorter side. Among several, the one used last.
pub(crate) fn nearest(
    tiles: &BTreeMap<WindowId, Rect>,
    from: Rect,
    side: Side,
    used: impl Fn(WindowId) -> Option<usize>,
) -> Option<WindowId> {
    let far = |to: &Rect| match side {
        Side::Left => from.x - to.x - to.width,
        Side::Right => to.x - from.x - from.width,
        Side::Top => from.y - to.y - to.height,
        Side::Bottom => to.y - from.y - from.height,
    };
    let shares = |from: f64, length: f64, to: f64, other: f64| {
        (from + length).min(to + other) - from.max(to) >= (length.min(other) / 2.).min(8.) - 1e-6
    };
    let beside = |to: &Rect| match side.axis() {
        Axis::Horizontal => shares(from.y, from.height, to.y, to.height),
        Axis::Vertical => shares(from.x, from.width, to.x, to.width),
    };
    let there = tiles.iter().filter(|(_, rect)| beside(rect) && far(rect) > -1e-6);
    let first = there.min_by(|(a, x), (b, y)| far(x).total_cmp(&far(y)).then_with(|| used(**b).cmp(&used(**a))));
    first.map(|(id, _)| *id)
}

/// The sizes of a list that come after one, from there on and round again, or those that come before it.
pub(crate) fn round(widths: &[f64], now: f64, back: bool) -> Vec<f64> {
    let mut widths: Vec<_> = widths.iter().copied().filter(|width| *width > 0. && *width <= 1.).collect();
    widths.sort_by(f64::total_cmp);
    if back {
        widths.reverse();
    }
    let next = |width: &f64| if back { *width < now } else { *width > now };
    let at = widths.iter().position(next).unwrap_or(0);
    widths.rotate_left(at);
    widths
}

/// Moves a window one step to a side, where another one is the next. It takes the near half of that one's place, and from
/// there it goes past it: two that share a split keep their sizes.
fn step(arrangement: &mut Arrangement, id: WindowId, other: WindowId, side: Side) {
    let parent = arrangement.nodes_mut().into_iter().find_map(|node| node.parent_mut(id));
    if let Some((axis, parts, from)) = parent
        && axis == side.axis()
        && let Some(to) = parts.iter().position(|(_, part)| *part == Node::Window(other))
    {
        let part = parts.remove(from);
        parts.insert(to, part);
        return;
    }
    arrangement.remove(id);
    arrangement.split(other, side.opposite(), id);
}
