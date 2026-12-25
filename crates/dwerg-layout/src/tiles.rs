//! What the layouts that arrange every window have in common.

use std::{borrow::Cow, collections::BTreeMap};

use crate::{Arrangement, Axis, Field, Node, Rect, Side, Size, WindowId};

impl<'a> Field<'a> {
    /// The same with every window in its place: none covers more than that, and one of them is not away. So what a layout
    /// decides does not depend on what is maximized or minimized at the moment.
    pub(crate) fn bare(&self, there: Option<WindowId>) -> Cow<'_, Self> {
        if !self.windows.iter().any(|(id, window)| window.cover.is_some() || window.away && Some(*id) == there) {
            return Cow::Borrowed(self);
        }
        let mut bare = self.clone();
        for (id, window) in &mut bare.windows {
            window.cover = None;
            window.away &= Some(*id) != there;
        }
        Cow::Owned(bare)
    }

    /// The least room that a window takes.
    pub(crate) fn least(&self, id: WindowId) -> Size {
        self.windows.get(&id).copied().unwrap_or_default().least()
    }

    /// Where each window is that has a tile, by its own place and not by what it covers.
    pub(crate) fn tiles(&self, arrangement: &Arrangement) -> BTreeMap<WindowId, Rect> {
        let places = self.bare(None).resolve(arrangement).places;
        places.into_iter().map(|(id, (rect, _))| (id, rect)).collect()
    }

    /// Whether a window that has a tile would have none.
    pub(crate) fn loses(&self, was: &Arrangement, next: &Arrangement) -> bool {
        let next = self.resolve(next).places;
        !self.resolve(was).places.keys().all(|id| next.contains_key(id))
    }

    /// The nearest tile on a side of a window. Among several, the one raised last.
    pub(crate) fn toward(&self, arrangement: &Arrangement, id: WindowId, side: Side) -> Option<WindowId> {
        let tiles = self.tiles(arrangement);
        nearest(&tiles, *tiles.get(&id)?, side, |id| self.windows.get(&id)?.front)
    }

    /// The first of these arrangements in which a window has another size than now.
    pub(crate) fn resized(
        &self,
        last: &Arrangement,
        id: WindowId,
        mut all: impl Iterator<Item = Arrangement>,
    ) -> Option<Arrangement> {
        let bare = self.bare(None);
        let size = |arrangement: &Arrangement| bare.place(arrangement, id).map(Rect::size);
        let now = size(last)?;
        all.find(|next| size(next).is_some_and(|size| size != now))
    }
}

/// The nearest tile that lies on a side of a place and shares a part of that side. Among several, the one used last.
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
    let beside = |to: &Rect| match side.axis() {
        Axis::Horizontal => to.y < from.y + from.height && from.y < to.y + to.height,
        Axis::Vertical => to.x < from.x + from.width && from.x < to.x + to.width,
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

/// Moves the leaf of a window past the one that lies on that side of it. Two that share a split keep their sizes, else it
/// takes half the place of the other one.
pub(crate) fn pass(arrangement: &mut Arrangement, id: WindowId, other: WindowId, side: Side) {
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
    arrangement.split(other, side, id);
}
