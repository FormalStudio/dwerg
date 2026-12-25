//! From an arrangement to rectangles, and from a border that is pulled back to shares. The only place that knows both.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Arrangement, Axis, Column, Edges, Field, Node, Rect, Side, Size, WindowId, layout::Occupant};

/// No tile is smaller than that.
const LEAST: Size = Size::new(200., 120.);

/// Where the windows of an arrangement are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolved {
    /// Each window that has a place now. In a strip it is that of a view at its start. A window in a group that is away
    /// has one too, since its room stays open.
    pub places: BTreeMap<WindowId, (Rect, Edges)>,
    /// The columns, when it is a strip.
    pub strip: Option<Scroll>,
}

/// The columns of a strip that has windows to show, and where it can rest. All lengths are from the strip's start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scroll {
    /// What is at the left edge of the area now. Negative while a strip that is narrower than the area is in its middle.
    pub view: f64,
    /// The values of `view` it can rest at, ascending. Never empty.
    pub stops: Vec<f64>,
    /// The columns with a window to show, from the left.
    pub columns: Vec<Extent>,
}

/// Where a column is in its strip.
#[derive(Clone, Debug, PartialEq)]
pub struct Extent {
    /// Its left edge.
    pub x: f64,
    /// Its width.
    pub width: f64,
    /// The first and the last `view` in which it is whole in the area, or fills it.
    pub whole: (f64, f64),
    /// Its windows, from the top.
    pub windows: Vec<WindowId>,
}

impl Scroll {
    /// The column of a window.
    pub fn column(&self, id: WindowId) -> Option<&Extent> {
        self.columns.iter().find(|column| column.windows.contains(&id))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// What is away keeps its room, and there are holes.
    Group,
    Fill,
    /// As wide as its windows need.
    Column,
}

/// A tree while it gets its pixels.
struct Tree<'a> {
    field: &'a Field<'a>,
    kind: Kind,
    /// Those there is no room for.
    out: BTreeSet<WindowId>,
}

/// Down to a whole pixel, with sums of shares that are a hair below one taken as whole.
fn whole(length: f64) -> f64 {
    (length + 1e-6).floor()
}

fn along(size: Size, axis: Axis) -> f64 {
    if axis == Axis::Horizontal { size.width } else { size.height }
}

fn sized(axis: Axis, along: f64, across: f64) -> Size {
    if axis == Axis::Horizontal { Size::new(along, across) } else { Size::new(across, along) }
}

fn across(axis: Axis) -> Axis {
    if axis == Axis::Horizontal { Axis::Vertical } else { Axis::Horizontal }
}

/// Shares a length out. A part that would get less than it needs gets that, and the others give way.
fn share_out(length: f64, parts: &[(f64, f64)]) -> Vec<f64> {
    let mut fixed = vec![None; parts.len()];
    loop {
        let open = || parts.iter().zip(&fixed).filter(|(_, fixed)| fixed.is_none()).map(|(part, _)| part.0);
        let left = length - fixed.iter().flatten().sum::<f64>();
        let sizes: Vec<f64> = {
            let sum: f64 = open().sum();
            parts.iter().zip(&fixed).map(|((share, _), fixed)| fixed.unwrap_or(left * share / sum)).collect()
        };
        let short = |i: &usize| fixed[*i].is_none() && sizes[*i] < parts[*i].1 - 1e-6;
        let short: Vec<usize> = (0..parts.len()).filter(short).collect();
        if short.is_empty() {
            return sizes;
        }
        short.into_iter().for_each(|i| fixed[i] = Some(parts[i].1));
    }
}

impl Field<'_> {
    /// Where the windows of an arrangement are. The whole of it is a function of the two: nothing is remembered.
    pub fn resolve(&self, arrangement: &Arrangement) -> Resolved {
        let mut resolved = Resolved::default();
        match arrangement {
            Arrangement::Free { groups } => {
                for group in groups {
                    let tree = Tree::fitted(self, Kind::Group, group);
                    tree.lay(group, self.area, self.outer(), &mut resolved.places);
                }
            }
            Arrangement::Fill(node) => {
                Tree::fitted(self, Kind::Fill, node).lay(node, self.area, self.outer(), &mut resolved.places)
            }
            Arrangement::Strip(columns) => {
                resolved.strip = Some(self.strip(columns, &mut resolved.places)).filter(|s| !s.columns.is_empty());
            }
        }
        for (id, (rect, edges)) in &mut resolved.places {
            if let Some(cover) = self.windows.get(id).and_then(|w| w.cover) {
                let x = if resolved.strip.is_some() { rect.x } else { cover.x };
                (*rect, *edges) = (Rect { x, ..cover }, Edges::default());
            }
        }
        resolved
    }

    /// The sides of a tree that touch the work area's edge.
    fn outer(&self) -> Edges {
        let touches = self.tiling.outer_gap == 0.;
        Edges { left: touches, right: touches, top: touches, bottom: touches }
    }

    /// The width of a column by its share, so that columns whose shares add up to 1 fit the area with their gaps.
    fn wide(&self, column: &Column, alone: bool) -> f64 {
        if alone && !column.by_hand {
            return self.area.width;
        }
        whole((self.area.width + self.tiling.gap) * column.width - self.tiling.gap)
    }

    fn strip(&self, columns: &[Column], places: &mut BTreeMap<WindowId, (Rect, Edges)>) -> Scroll {
        let trees = columns.iter().map(|column| (column, Tree::fitted(self, Kind::Column, &column.node)));
        let shown: Vec<_> =
            trees.filter_map(|(column, tree)| Some((column, tree.least(&column.node)?, tree))).collect();
        let mut x = 0.;
        let mut extents: Vec<(Extent, f64)> = Vec::new();
        for (column, least, tree) in &shown {
            let windows: Vec<_> = column.node.windows().into_iter().filter(|id| tree.counts(*id)).collect();
            let covers = windows.iter().filter_map(|id| self.windows.get(id)?.cover);
            let cover = covers.max_by(|a, b| a.width.total_cmp(&b.width));
            let own = self.wide(column, shown.len() == 1).max(least.width);
            let width = cover.map_or(own, |cover| cover.width);
            // A window that covers more than the area is in its place when it is over the edges of the area.
            let whole = match cover {
                Some(cover) => (x + self.area.x - cover.x, x + self.area.x - cover.x),
                None if width > self.area.width => (x, x + width - self.area.width),
                None => (x + width - self.area.width, x),
            };
            extents.push((Extent { x, width, whole, windows }, own));
            x += width + self.tiling.gap;
        }
        let length = x - self.tiling.gap;
        let last = length - self.area.width;
        for (i, ((column, _, tree), (extent, own))) in shown.iter().zip(&extents).enumerate() {
            let place = Rect { x: self.area.x + extent.x, width: *own, ..self.area };
            let (gap, outer) = (self.tiling.gap == 0., self.outer());
            let edges = Edges {
                left: if i > 0 { gap } else { outer.left && last >= 0. },
                right: if i + 1 < shown.len() { gap } else { outer.right && last >= 0. },
                ..outer
            };
            tree.lay(&column.node, place, edges, places);
        }
        let mut stops: Vec<f64> = if last > 0. {
            extents
                .iter()
                .flat_map(|(extent, _)| [extent.whole.0, extent.whole.1])
                .map(|at| at.clamp(0., last))
                .collect()
        } else {
            vec![whole(last / 2.)]
        };
        stops.sort_by(f64::total_cmp);
        stops.dedup();
        Scroll { view: 0., stops, columns: extents.into_iter().map(|(extent, _)| extent).collect() }
    }

    /// The tree of a window and where it lies, with a column as if the view was at its start.
    fn tree_of<'n>(&self, arrangement: &'n mut Arrangement, id: WindowId) -> Option<(&'n mut Node, Rect, Tree<'_>)> {
        let extent = self.resolve(arrangement).strip.and_then(|strip| strip.column(id).cloned());
        let kind = match arrangement {
            Arrangement::Free { .. } => Kind::Group,
            Arrangement::Fill(_) => Kind::Fill,
            Arrangement::Strip(_) => Kind::Column,
        };
        let area =
            extent.map_or(self.area, |extent| Rect { x: self.area.x + extent.x, width: extent.width, ..self.area });
        let node = arrangement.nodes_mut().into_iter().find(|node| node.windows().contains(&id))?;
        let tree = Tree::fitted(self, kind, node);
        // One that covers the area has no border.
        (tree.counts(id) && tree.occupant(id).cover.is_none()).then_some((node, area, tree))
    }

    /// Moves the border at a side of a window by a distance, to the right or down, as far as the smallest sizes allow.
    /// The windows that touch it change their size, and those behind them keep theirs. A column takes its width from its
    /// own two sides. Changes nothing where there is no border.
    pub fn pull(&self, arrangement: &mut Arrangement, id: WindowId, side: Side, by: f64) {
        let Some((node, rect, tree)) = self.tree_of(arrangement, id) else { return };
        if tree.pull(node, rect, id, side, by) || side.axis() == Axis::Vertical {
            return;
        }
        let least = tree.least(node).map_or(0., |least| least.width);
        let Arrangement::Strip(columns) = arrangement else { return };
        for column in columns.iter_mut().filter(|column| column.node.windows().contains(&id)) {
            let width = rect.width + if side.is_after() { by } else { -by };
            let width = width.min(self.area.width).max(least);
            column.width = (width + self.tiling.gap) / (self.area.width + self.tiling.gap);
            column.by_hand = true;
        }
    }

    /// The windows that change their size when the border at a side of a window is pulled. None when there is no border.
    pub fn pulled(&self, arrangement: &Arrangement, id: WindowId, side: Side) -> Vec<WindowId> {
        let mut arrangement = arrangement.clone();
        let Some((node, _, tree)) = self.tree_of(&mut arrangement, id) else { return Vec::new() };
        let column = tree.kind == Kind::Column && side.axis() == Axis::Horizontal;
        let windows = tree.at_border(node, id, side).or_else(|| column.then(|| node.windows()));
        let mut windows = windows.unwrap_or_default();
        windows.retain(|id| tree.counts(*id) && !tree.occupant(*id).away);
        windows
    }
}

impl<'a> Tree<'a> {
    /// The tree with as many of its windows as fit into the area: the one opened last goes first.
    fn fitted(field: &'a Field<'a>, kind: Kind, node: &Node) -> Self {
        let mut tree = Self { field, kind, out: BTreeSet::new() };
        let mut windows = node.windows();
        windows.retain(|id| tree.counts(*id));
        windows.sort_by_key(|id| tree.occupant(*id).opened);
        // A column is as wide as it has to be.
        let fits = |least: Size| {
            (kind == Kind::Column || least.width <= field.area.width) && least.height <= field.area.height
        };
        while !tree.least(node).is_none_or(fits) {
            let Some(id) = windows.pop() else { break };
            tree.out.insert(id);
        }
        tree
    }

    fn occupant(&self, id: WindowId) -> Occupant {
        self.field.windows.get(&id).copied().unwrap_or_default()
    }

    /// Whether a window has room in the tree.
    fn counts(&self, id: WindowId) -> bool {
        !self.out.contains(&id) && (self.kind == Kind::Group || !self.occupant(id).away)
    }

    /// The least room a part takes, or none when it is skipped.
    fn least(&self, node: &Node) -> Option<Size> {
        match node {
            Node::Window(id) if self.counts(*id) => {
                let min = self.occupant(*id).min_size;
                Some(Size::new(min.width.max(LEAST.width).ceil(), min.height.max(LEAST.height).ceil()))
            }
            Node::Window(_) | Node::Hole => (self.kind == Kind::Group).then_some(Size::default()),
            Node::Split { axis, parts } => {
                let least: Vec<_> = parts.iter().filter_map(|(_, part)| self.least(part)).collect();
                let gaps = self.field.tiling.gap * least.len().checked_sub(1)? as f64;
                let long: f64 = least.iter().map(|least| along(*least, *axis)).sum();
                let wide = least.iter().map(|least| along(*least, across(*axis))).fold(0., f64::max);
                Some(sized(*axis, long + gaps, wide))
            }
        }
    }

    /// Whether a window lies in a part.
    fn is_taken(&self, node: &Node) -> bool {
        node.windows().into_iter().any(|id| self.counts(id) && !self.occupant(id).away)
    }

    /// Where the parts of a split are. A skipped one is nowhere.
    fn cut(&self, axis: Axis, parts: &[(f64, Node)], rect: Rect) -> Vec<Option<Rect>> {
        let least: Vec<_> = parts.iter().map(|(_, part)| self.least(part).map(|least| along(least, axis))).collect();
        let counted: Vec<_> =
            parts.iter().zip(&least).filter_map(|((share, _), least)| Some((*share, (*least)?))).collect();
        let (gap, length) = (self.field.tiling.gap, along(rect.size(), axis));
        let sizes = share_out(length - gap * counted.len().saturating_sub(1) as f64, &counted);
        let (mut sizes, mut at) = (sizes.into_iter().peekable(), 0.);
        let place = |least: &Option<f64>| {
            (*least)?;
            let size = sizes.next()?;
            let from = whole(at);
            // The last one reaches the edge, also where that is not on a whole pixel.
            let to = if sizes.peek().is_none() { length } else { whole(at + size) };
            at += size + gap;
            Some(match axis {
                Axis::Horizontal => Rect { x: rect.x + from, width: to - from, ..rect },
                Axis::Vertical => Rect { y: rect.y + from, height: to - from, ..rect },
            })
        };
        least.iter().map(place).collect()
    }

    fn lay(&self, node: &Node, rect: Rect, edges: Edges, places: &mut BTreeMap<WindowId, (Rect, Edges)>) {
        match node {
            Node::Window(id) if self.counts(*id) => drop(places.insert(*id, (rect, edges))),
            Node::Window(_) | Node::Hole => {}
            Node::Split { axis, parts } => {
                let there: Vec<_> = parts
                    .iter()
                    .zip(self.cut(*axis, parts, rect))
                    .filter_map(|((_, part), rect)| Some((part, rect?)))
                    .collect();
                for (i, (part, rect)) in there.iter().enumerate() {
                    let beside = |at: Option<usize>, outer: bool| match at.and_then(|at| there.get(at)) {
                        Some((part, _)) => self.field.tiling.gap == 0. && self.is_taken(part),
                        None => outer,
                    };
                    let (before, after) = (i.checked_sub(1), Some(i + 1));
                    let edges = match axis {
                        Axis::Horizontal => {
                            Edges { left: beside(before, edges.left), right: beside(after, edges.right), ..edges }
                        }
                        Axis::Vertical => {
                            Edges { top: beside(before, edges.top), bottom: beside(after, edges.bottom), ..edges }
                        }
                    };
                    self.lay(part, *rect, edges, places);
                }
            }
        }
    }

    /// The part of a split with a window in it and the one at its side, the first one first.
    fn neighbours(&self, parts: &[(f64, Node)], id: WindowId, side: Side) -> Option<(usize, usize)> {
        let at = parts.iter().position(|(_, part)| part.windows().contains(&id))?;
        let counts = |i: &usize| self.least(&parts[*i].1).is_some();
        if side.is_after() {
            Some((at, (at + 1..parts.len()).find(counts)?))
        } else {
            Some(((0..at).rev().find(counts)?, at))
        }
    }

    /// The part of a split along the border at its end or its start.
    fn outermost(&self, parts: &[(f64, Node)], end: bool) -> Option<usize> {
        let mut counted = (0..parts.len()).filter(|i| self.least(&parts[*i].1).is_some());
        if end { counted.next_back() } else { counted.next() }
    }

    /// The windows at the border at a side of a window.
    fn at_border(&self, node: &Node, id: WindowId, side: Side) -> Option<Vec<WindowId>> {
        let Node::Split { axis, parts } = node else { return None };
        let part = parts.iter().map(|(_, part)| part).find(|part| part.windows().contains(&id))?;
        if let Some(inner) = self.at_border(part, id, side) {
            return Some(inner);
        }
        let (first, second) = self.neighbours(parts, id, side).filter(|_| *axis == side.axis())?;
        let mut windows = self.touching(&parts[first].1, *axis, true);
        windows.extend(self.touching(&parts[second].1, *axis, false));
        Some(windows)
    }

    /// The windows of a part that reach its end or its start.
    fn touching(&self, node: &Node, along: Axis, end: bool) -> Vec<WindowId> {
        match node {
            Node::Split { axis, parts } if *axis == along => {
                let part = self.outermost(parts, end).map(|i| self.touching(&parts[i].1, along, end));
                part.unwrap_or_default()
            }
            Node::Split { parts, .. } => parts.iter().flat_map(|(_, part)| self.touching(part, along, end)).collect(),
            _ => node.windows(),
        }
    }

    /// Moves the border at a side of a window. Says whether there is one.
    fn pull(&self, node: &mut Node, rect: Rect, id: WindowId, side: Side, by: f64) -> bool {
        let Node::Split { axis, parts } = node else { return false };
        let places = self.cut(*axis, parts, rect);
        let Some(at) = parts.iter().position(|(_, part)| part.windows().contains(&id)) else { return false };
        if let Some(rect) = places[at]
            && self.pull(&mut parts[at].1, rect, id, side, by)
        {
            return true;
        }
        let Some((first, second)) = self.neighbours(parts, id, side).filter(|_| *axis == side.axis()) else {
            return false;
        };
        let (Some(a), Some(b)) = (places[first], places[second]) else { return false };
        let least = -self.gives(&parts[first].1, a, *axis, true);
        let by = by.min(self.gives(&parts[second].1, b, *axis, false)).max(least);
        self.stretch(&mut parts[first].1, a, *axis, true, by);
        self.stretch(&mut parts[second].1, b, *axis, false, -by);
        let by = |i| {
            if i == first {
                by
            } else if i == second {
                -by
            } else {
                0.
            }
        };
        write(parts, &places, *axis, by);
        true
    }

    /// How much shorter a part can be when only the windows at one end of it give way.
    fn gives(&self, node: &Node, rect: Rect, along_: Axis, end: bool) -> f64 {
        let length = along(rect.size(), along_);
        match node {
            Node::Split { axis, parts } => {
                let places = self.cut(*axis, parts, rect);
                let gives = |i: usize| places[i].map(|rect| self.gives(&parts[i].1, rect, along_, end));
                if *axis == along_ {
                    self.outermost(parts, end).and_then(gives).unwrap_or(0.)
                } else {
                    (0..parts.len()).filter_map(gives).fold(length, f64::min)
                }
            }
            // Room that is open stays wide enough for a window.
            Node::Hole => (length - along(LEAST, along_)).max(0.),
            Node::Window(_) => (length - self.least(node).map_or(0., |least| along(least, along_))).max(0.),
        }
    }

    /// Writes the shares anew for a part that will be longer by a length, so that only the windows at one end take it.
    fn stretch(&self, node: &mut Node, rect: Rect, along: Axis, end: bool, by: f64) {
        let Node::Split { axis, parts } = node else { return };
        let places = self.cut(*axis, parts, rect);
        let taking = self.outermost(parts, end);
        for (i, (_, part)) in parts.iter_mut().enumerate() {
            if let Some(rect) = places[i].filter(|_| *axis != along || Some(i) == taking) {
                self.stretch(part, rect, along, end, by);
            }
        }
        if *axis == along {
            write(parts, &places, *axis, |i| if Some(i) == taking { by } else { 0. });
        }
    }
}

/// The shares of parts that are as long as they are and some of them longer. A skipped part keeps its own.
fn write(parts: &mut [(f64, Node)], places: &[Option<Rect>], axis: Axis, more: impl Fn(usize) -> f64) {
    let sizes: Vec<_> =
        places.iter().enumerate().map(|(i, rect)| rect.map(|r| (along(r.size(), axis) + more(i)).max(1.))).collect();
    let long: f64 = sizes.iter().flatten().sum();
    let shares: f64 = parts.iter().zip(&sizes).filter(|(_, size)| size.is_some()).map(|((share, _), _)| share).sum();
    for ((share, _), size) in parts.iter_mut().zip(sizes) {
        if let Some(size) = size {
            *share = size / long * shares;
        }
    }
}
