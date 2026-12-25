//! From an arrangement to rectangles, and from a border that is pulled back to shares. The only place that knows both.

use std::collections::BTreeMap;

use crate::{Arrangement, Axis, Column, Edges, Field, Node, Occupant, Rect, Side, Size, WindowId};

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

/// A node of an arrangement with its pixels.
#[derive(Clone, Copy)]
struct Part {
    what: What,
    share: f64,
    /// The number of the first node after all that is in this one.
    next: usize,
    /// The least room it takes, or none when it is skipped.
    least: Option<Size>,
    /// Whether a window lies in it.
    taken: bool,
    /// Whether it is a window that has room.
    room: bool,
    /// Whether it gets its least, because its share is less.
    short: bool,
    rect: Rect,
}

#[derive(Clone, Copy)]
enum What {
    Window(WindowId),
    Hole,
    Split(Axis),
}

/// How the windows are looked at.
#[derive(Clone, Copy)]
pub(crate) enum Seen {
    /// As they are now.
    Now,
    /// Each in its own place: none covers more than that, and one of them is not away. So what a layout decides does not
    /// depend on what is maximized or minimized at the moment.
    Bare(Option<WindowId>),
}

/// The nodes of an arrangement in one list, each split right before its parts. So nothing is allocated for a node, and
/// what is known of one is found out once.
pub(crate) struct Tree<'a> {
    field: &'a Field<'a>,
    seen: Seen,
    kind: Kind,
    parts: Vec<Part>,
    /// The numbers of its trees.
    roots: Vec<usize>,
    strip: Option<Scroll>,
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

impl Occupant {
    /// The least room it takes in whole pixels.
    pub(crate) fn least(&self) -> Size {
        let min = self.min_size;
        Size::new(min.width.max(LEAST.width).ceil(), min.height.max(LEAST.height).ceil())
    }
}

impl Field<'_> {
    /// Where the windows of an arrangement are. The whole of it is a function of the two: nothing is remembered.
    pub fn resolve(&self, arrangement: &Arrangement) -> Resolved {
        self.tree(Seen::Now, arrangement).resolved()
    }

    /// Where a window of an arrangement is, as [`Field::resolve`] has it, for less. A layout asks this for each window that
    /// is new, to choose the longer side.
    pub fn place(&self, arrangement: &Arrangement, id: WindowId) -> Option<Rect> {
        self.tree(Seen::Now, arrangement).place(id)
    }

    pub(crate) fn tree(&self, seen: Seen, arrangement: &Arrangement) -> Tree<'_> {
        Tree::new(self, seen, arrangement)
    }

    /// The strip that the user sees, when it is another one: each window that has no room under the others of its column
    /// has a column of its own beside them. The arrangement does not know, so the column is whole again when there is room.
    pub(crate) fn spread(&self, arrangement: &Arrangement) -> Option<Arrangement> {
        Tree::fitted(self, Seen::Now, arrangement).spread(arrangement)
    }

    /// Moves the border at a side of a window by a distance, to the right or down, as far as the smallest sizes allow.
    /// The windows that touch it change their size, and those behind them keep theirs. A column takes its width from its
    /// own two sides. Changes nothing where there is no border.
    pub(crate) fn pull(&self, arrangement: &mut Arrangement, id: WindowId, side: Side, by: f64) {
        if let Some(spread) = self.spread(arrangement) {
            *arrangement = spread;
        }
        let mut tree = self.tree(Seen::Now, arrangement);
        let Some((i, leaf)) = tree.find(id) else { return };
        let root = tree.roots[i];
        if tree.pull(root, leaf, side, by) {
            arrangement.nodes_mut().into_iter().skip(i).take(1).for_each(|node| tree.write(node, root));
        } else if let (Arrangement::Strip(columns), Axis::Horizontal) = (arrangement, side.axis()) {
            let least = tree.parts[root].least.map_or(0., |least| least.width);
            let width = tree.parts[root].rect.width + if side.is_after() { by } else { -by };
            let width = width.min(self.area.width).max(least);
            columns[i].width = (width + self.tiling.gap) / (self.area.width + self.tiling.gap);
            columns[i].by_hand = true;
        }
    }

    /// The windows that change their size when the border at a side of a window is pulled. None when there is no border.
    pub(crate) fn pulled(&self, arrangement: &Arrangement, id: WindowId, side: Side) -> Vec<WindowId> {
        let tree = self.tree(Seen::Now, arrangement);
        let Some((i, leaf)) = tree.find(id) else { return Vec::new() };
        let mut windows = Vec::new();
        let within = tree.at_border(tree.roots[i], leaf, side, &mut windows);
        if !within && tree.kind == Kind::Column && side.axis() == Axis::Horizontal {
            windows = tree.windows(tree.roots[i]);
        }
        windows.retain(|id| !tree.occupant(*id).away);
        windows
    }

    /// Where in the list of columns one of its own is put for a window, by [`Place::Column`](crate::Place::Column), when
    /// that window has been taken out.
    pub fn column(&self, last: &Arrangement, id: WindowId, number: usize) -> usize {
        let Arrangement::Strip(columns) = last else { return 0 };
        let tree = self.tree(Seen::Now, last);
        let mut shown = (0..columns.len()).filter(|i| tree.parts[tree.roots[*i]].least.is_some());
        let before = shown.nth(number).unwrap_or(columns.len());
        columns[..before].iter().filter(|column| column.node != Node::Window(id)).count()
    }
}

impl<'a> Tree<'a> {
    fn new(field: &'a Field<'a>, seen: Seen, arrangement: &Arrangement) -> Self {
        let mut tree = Self::fitted(field, seen, arrangement);
        let spread = tree.spread(arrangement);
        if let Some(spread) = &spread {
            tree = Self::fitted(field, seen, spread);
        }
        if let Arrangement::Strip(columns) = spread.as_ref().unwrap_or(arrangement) {
            tree.strip = tree.line_up(columns);
        }
        (0..tree.parts.len()).for_each(|at| tree.cut(at));
        tree
    }

    /// The nodes, with who has room and without a place for anybody.
    fn fitted(field: &'a Field<'a>, seen: Seen, arrangement: &Arrangement) -> Self {
        let kind = match arrangement {
            Arrangement::Free { .. } => Kind::Group,
            Arrangement::Fill(_) => Kind::Fill,
            Arrangement::Strip(_) => Kind::Column,
        };
        let (nodes, many) = (arrangement.nodes(), 2 * field.windows.len());
        let (parts, roots) = (Vec::with_capacity(many), Vec::with_capacity(nodes.len()));
        let mut tree = Self { field, seen, kind, parts, roots, strip: None };
        for node in nodes {
            let root = tree.parts.len();
            tree.roots.push(root);
            tree.push(1., node);
            tree.fit(root);
            tree.parts[root].rect = field.area;
        }
        tree
    }

    /// [`Field::spread`].
    fn spread(&self, arrangement: &Arrangement) -> Option<Arrangement> {
        let Arrangement::Strip(columns) = arrangement else { return None };
        let lost = |part: &Part| {
            let What::Window(id) = part.what else { return None };
            let occupant = self.occupant(id);
            let fits = !occupant.away && occupant.least().height <= self.field.area.height;
            (!part.room && fits).then_some(id)
        };
        let mut lost: Vec<_> = self.parts.iter().filter_map(lost).collect();
        if lost.is_empty() {
            return None;
        }
        lost.sort();
        let is_lost = |id: &WindowId| lost.binary_search(id).is_ok();
        let mut spread = Vec::with_capacity(columns.len() + lost.len());
        for column in columns {
            let mut rest = column.clone();
            rest.node.keep(false, &mut |id| !is_lost(&id));
            spread.push(rest);
            let alone = |id| Column { node: Node::Window(id), ..*column };
            spread.extend(column.node.windows().into_iter().filter(is_lost).map(alone));
        }
        Some(Arrangement::Strip(spread))
    }

    pub(crate) fn resolved(self) -> Resolved {
        let mut places = BTreeMap::new();
        let shown = || self.roots.iter().filter(|root| self.parts[**root].least.is_some());
        let (count, touches) = (shown().count(), self.field.tiling.outer_gap == 0.);
        // A strip that is narrower than the area is in its middle.
        let ends = touches && self.strip.as_ref().is_none_or(|strip| strip.stops[0] >= 0.);
        for (i, root) in shown().enumerate() {
            let beside = |last: bool| if last || self.strip.is_none() { ends } else { self.field.tiling.gap == 0. };
            let edges = Edges { left: beside(i == 0), right: beside(i + 1 == count), top: touches, bottom: touches };
            self.read(*root, edges, &mut places);
        }
        for (id, (rect, edges)) in &mut places {
            if let Some(cover) = self.covered(*id, *rect) {
                (*rect, *edges) = (cover, Edges::default());
            }
        }
        Resolved { places, strip: self.strip }
    }

    pub(crate) fn place(&self, id: WindowId) -> Option<Rect> {
        let rect = self.parts[self.leaf(id).filter(|leaf| self.parts[*leaf].room)?].rect;
        Some(self.covered(id, rect).unwrap_or(rect))
    }

    /// Every window that has room, and its place.
    pub(crate) fn tiles(&self) -> impl Iterator<Item = (WindowId, Rect)> {
        self.parts.iter().filter(|part| part.room).filter_map(|part| match part.what {
            What::Window(id) => Some((id, part.rect)),
            _ => None,
        })
    }

    /// What a window covers instead of its place. In a strip it does so where its column is.
    fn covered(&self, id: WindowId, place: Rect) -> Option<Rect> {
        let cover = self.occupant(id).cover?;
        Some(Rect { x: if self.strip.is_some() { place.x } else { cover.x }, ..cover })
    }

    /// Whether another window has room in the split that halves the place of one, with all that have room now.
    pub(crate) fn takes(&self, beside: WindowId, axis: Axis, new: WindowId) -> bool {
        let Some(leaf) = self.leaf(beside).filter(|leaf| self.parts[*leaf].room) else { return false };
        let Some(root) = self.roots.iter().copied().rfind(|root| *root <= leaf) else { return false };
        let both = self.add(axis, self.parts[leaf].least, self.occupant(new).least());
        self.fits(self.with(root, leaf, both))
    }

    fn push(&mut self, share: f64, node: &Node) {
        let at = self.parts.len();
        let what = match node {
            Node::Window(id) => What::Window(*id),
            Node::Hole => What::Hole,
            Node::Split { axis, .. } => What::Split(*axis),
        };
        let room = matches!(what, What::Window(id) if self.kind == Kind::Group || !self.occupant(id).away);
        let (least, taken, short, rect) = (None, false, false, Rect::default());
        self.parts.push(Part { what, share, next: at + 1, least, taken, room, short, rect });
        if let Node::Split { parts, .. } = node {
            parts.iter().for_each(|(share, part)| self.push(*share, part));
        }
        self.parts[at].next = self.parts.len();
    }

    /// Writes the shares back into the node they came from.
    fn write(&self, node: &mut Node, at: usize) {
        if let Node::Split { parts, .. } = node {
            for (part, (share, node)) in self.split(at).zip(parts) {
                *share = self.parts[part].share;
                self.write(node, part);
            }
        }
    }

    /// The parts of a split.
    fn split(&self, at: usize) -> impl Iterator<Item = usize> {
        let end = self.parts[at].next;
        let next = |part: &usize| self.parts.get(*part).map(|part| part.next);
        std::iter::successors(Some(at + 1), next).take_while(move |part| *part < end)
    }

    /// The parts of a split that are not skipped.
    fn counted(&self, at: usize) -> impl Iterator<Item = usize> {
        self.split(at).filter(|part| self.parts[*part].least.is_some())
    }

    /// The windows in a part that have room.
    fn windows(&self, at: usize) -> Vec<WindowId> {
        let window = |part: &Part| if let What::Window(id) = part.what { part.room.then_some(id) } else { None };
        self.parts[at..self.parts[at].next].iter().filter_map(window).collect()
    }

    fn leaf(&self, id: WindowId) -> Option<usize> {
        self.parts.iter().position(|part| matches!(part.what, What::Window(other) if other == id))
    }

    /// The column or group of a window that has a border to pull, and its leaf.
    fn find(&self, id: WindowId) -> Option<(usize, usize)> {
        let leaf = self.leaf(id)?;
        // One that covers the area has no border.
        let there = self.parts[leaf].room && self.occupant(id).cover.is_none();
        there.then_some((self.roots.iter().rposition(|root| *root <= leaf)?, leaf))
    }

    fn occupant(&self, id: WindowId) -> Occupant {
        let occupant = self.field.windows.get(&id).copied().unwrap_or_default();
        match self.seen {
            Seen::Now => occupant,
            Seen::Bare(there) => Occupant { cover: None, away: occupant.away && Some(id) != there, ..occupant },
        }
    }

    /// Finds out who has room: from the window opened first, each that fits beside those before it. So one that would
    /// not even fit alone costs nobody else a place.
    fn fit(&mut self, root: usize) {
        self.measure(root);
        if self.parts[root].least.is_none_or(|least| self.fits(least)) {
            return;
        }
        let mut windows = Vec::with_capacity(self.parts[root].next - root);
        for at in root..self.parts[root].next {
            if let (true, What::Window(id)) = (std::mem::take(&mut self.parts[at].room), self.parts[at].what) {
                let occupant = self.occupant(id);
                windows.push((occupant.opened, at, occupant.least()));
            }
        }
        windows.sort_unstable_by_key(|(opened, at, _)| (*opened, *at));
        self.measure(root);
        for (_, at, least) in windows {
            if self.fits(self.with(root, at, least)) {
                self.parts[at].room = true;
                self.measure_to(root, at);
            }
        }
    }

    fn fits(&self, least: Size) -> bool {
        let area = self.field.area;
        // A column is as wide as it has to be.
        (self.kind == Kind::Column || least.width <= area.width) && least.height <= area.height
    }

    /// The least room of parts of a split and one more.
    fn add(&self, axis: Axis, sum: Option<Size>, least: Size) -> Size {
        let Some(sum) = sum else { return least };
        let long = along(sum, axis) + self.field.tiling.gap + along(least, axis);
        sized(axis, long, along(sum, axis.across()).max(along(least, axis.across())))
    }

    /// The least room of a node if that of a leaf in it was another one.
    fn with(&self, at: usize, leaf: usize, least: Size) -> Size {
        // Where nobody has room yet it is alone. Leaves without room can lie in each other a hundred deep.
        let Part { what: What::Split(axis), least: Some(_), .. } = self.parts[at] else { return least };
        let of = |part: usize| {
            let within = part <= leaf && leaf < self.parts[part].next;
            if within { Some(self.with(part, leaf, least)) } else { self.parts[part].least }
        };
        self.split(at).filter_map(of).fold(None, |sum, least| Some(self.add(axis, sum, least))).unwrap_or(least)
    }

    /// Finds the least room of all nodes of a tree, the last one first, so that the parts of a split come before it.
    fn measure(&mut self, root: usize) {
        (root..self.parts[root].next).rev().for_each(|at| self.measure_node(at));
    }

    /// The same for a leaf and what it lies in.
    fn measure_to(&mut self, at: usize, leaf: usize) {
        if let Some(part) = self.part_with(at, leaf).filter(|_| at != leaf) {
            self.measure_to(part, leaf);
        }
        self.measure_node(at);
    }

    fn measure_node(&mut self, at: usize) {
        let part = self.parts[at];
        let open = (self.kind == Kind::Group).then_some(Size::default());
        let (least, taken) = match part.what {
            What::Window(id) if part.room => {
                let occupant = self.occupant(id);
                (Some(occupant.least()), !occupant.away)
            }
            What::Window(_) | What::Hole => (open, false),
            What::Split(axis) => {
                let least = self.split(at).filter_map(|part| self.parts[part].least);
                let least = least.fold(None, |sum, least| Some(self.add(axis, sum, least)));
                (least, self.split(at).any(|part| self.parts[part].taken))
            }
        };
        (self.parts[at].least, self.parts[at].taken) = (least, taken);
    }

    /// Gives the parts of a split their places. A skipped one is nowhere.
    ///
    /// Shares are rounded where the parts begin and end, so that these always meet. A part that would get less than it
    /// needs gets that, and the others give way.
    fn cut(&mut self, at: usize) {
        let (What::Split(axis), Some(_)) = (self.parts[at].what, self.parts[at].least) else { return };
        let (rect, gap, end) = (self.parts[at].rect, self.field.tiling.gap, self.parts[at].next);
        let length = along(rect.size(), axis);
        let mut count = self.counted(at).count();
        let room = length - gap * count.saturating_sub(1) as f64;
        let least = |part: &Part| part.least.map_or(0., |least| along(least, axis));
        let (open, left) = loop {
            let (mut open, mut left) = (0., room);
            for part in self.counted(at).map(|part| &self.parts[part]) {
                if part.short { left -= least(part) } else { open += part.share }
            }
            let (mut next, mut more) = (at + 1, false);
            while next < end {
                let part = &mut self.parts[next];
                if part.least.is_some() && !part.short && left * part.share / open < least(part) - 1e-6 {
                    (part.short, more) = (true, true);
                }
                next = part.next;
            }
            if !more {
                break (open, left);
            }
        };
        let (mut next, mut from) = (at + 1, 0.);
        while next < end {
            let part = &mut self.parts[next];
            next = part.next;
            if part.least.is_none() {
                continue;
            }
            count -= 1;
            let to = from + if part.short { least(part) } else { left * part.share / open };
            // The last one reaches the edge, also where that is not on a whole pixel.
            let (start, end) = (whole(from), if count == 0 { length } else { whole(to) });
            part.rect = match axis {
                Axis::Horizontal => Rect { x: rect.x + start, width: end - start, ..rect },
                Axis::Vertical => Rect { y: rect.y + start, height: end - start, ..rect },
            };
            from = to + gap;
        }
    }

    /// Puts the columns side by side, as if the view was at the start.
    fn line_up(&mut self, columns: &[Column]) -> Option<Scroll> {
        let (area, gap) = (self.field.area, self.field.tiling.gap);
        let shown: Vec<_> = columns
            .iter()
            .zip(&self.roots)
            .filter_map(|(column, root)| Some((column, *root, self.parts[*root].least?.width)))
            .collect();
        // Rounded by itself and always down: no column depends on another one, and those that share the area fit into it.
        let wide = |column: &Column, least: f64| {
            let fills = shown.len() == 1 && !column.by_hand;
            if fills { area.width } else { whole((area.width + gap) * column.width - gap) }.max(least)
        };

        let (mut x, mut extents) = (0., Vec::new());
        for (column, root, least) in &shown {
            let own = wide(column, *least);
            let windows = self.windows(*root);
            let covers = windows.iter().filter_map(|id| self.occupant(*id).cover);
            // Unless another window in the column needs even more.
            let cover = covers.max_by(|a, b| a.width.total_cmp(&b.width)).filter(|cover| cover.width >= own);
            let width = cover.map_or(own, |cover| cover.width);
            // A window that covers more than the area is in its place when it is over the edges of the area.
            let whole = match cover {
                Some(cover) => (x + area.x - cover.x, x + area.x - cover.x),
                None if width > area.width => (x, x + width - area.width),
                None => (x + width - area.width, x),
            };
            self.parts[*root].rect = Rect { x: area.x + x, width: own, ..area };
            extents.push(Extent { x, width, whole, windows });
            x += width + gap;
        }
        let last = x - gap - area.width;
        let mut stops: Vec<f64> = if last > 0. {
            extents.iter().flat_map(|extent| [extent.whole.0, extent.whole.1]).map(|at| at.clamp(0., last)).collect()
        } else if last > -(extents.len() as f64) {
            // What the rounding leaves is open at the end.
            vec![0.]
        } else {
            vec![whole(last / 2.)]
        };
        stops.sort_by(f64::total_cmp);
        stops.dedup();
        (!extents.is_empty()).then_some(Scroll { view: 0., stops, columns: extents })
    }

    /// Tells where the windows of a part are.
    fn read(&self, at: usize, edges: Edges, places: &mut BTreeMap<WindowId, (Rect, Edges)>) {
        match self.parts[at].what {
            What::Window(id) if self.parts[at].room => drop(places.insert(id, (self.parts[at].rect, edges))),
            What::Window(_) | What::Hole => {}
            What::Split(axis) => {
                let beside = |part: usize| self.field.tiling.gap == 0. && self.parts[part].taken;
                let mut parts = self.counted(at).peekable();
                let mut before = None;
                while let Some(part) = parts.next() {
                    let after = parts.peek().copied();
                    let edges = match axis {
                        Axis::Horizontal => Edges {
                            left: before.map_or(edges.left, beside),
                            right: after.map_or(edges.right, beside),
                            ..edges
                        },
                        Axis::Vertical => Edges {
                            top: before.map_or(edges.top, beside),
                            bottom: after.map_or(edges.bottom, beside),
                            ..edges
                        },
                    };
                    self.read(part, edges, places);
                    before = Some(part);
                }
            }
        }
    }

    /// The part of a split with a leaf in it.
    fn part_with(&self, at: usize, leaf: usize) -> Option<usize> {
        self.split(at).find(|part| leaf < self.parts[*part].next)
    }

    /// The two parts of a split that meet at a side of one of them, the first one first.
    fn neighbours(&self, at: usize, part: usize, side: Side) -> Option<(usize, usize)> {
        if side.is_after() {
            Some((part, self.counted(at).find(|other| *other > part)?))
        } else {
            Some((self.counted(at).take_while(|other| *other < part).last()?, part))
        }
    }

    /// The part of a split along the border at its end or its start.
    fn outermost(&self, at: usize, end: bool) -> Option<usize> {
        if end { self.counted(at).last() } else { self.counted(at).next() }
    }

    /// Collects the windows at the border at a side of a leaf. Says whether there is one within the node.
    fn at_border(&self, at: usize, leaf: usize, side: Side, windows: &mut Vec<WindowId>) -> bool {
        let What::Split(axis) = self.parts[at].what else { return false };
        let Some(part) = self.part_with(at, leaf) else { return false };
        if self.at_border(part, leaf, side, windows) {
            return true;
        }
        let Some((first, second)) = self.neighbours(at, part, side).filter(|_| axis == side.axis()) else {
            return false;
        };
        self.touching(first, axis, true, windows);
        self.touching(second, axis, false, windows);
        true
    }

    /// Collects the windows of a part that reach its end or its start.
    fn touching(&self, at: usize, along: Axis, end: bool, windows: &mut Vec<WindowId>) {
        match self.parts[at].what {
            What::Window(id) if self.parts[at].room => windows.push(id),
            What::Window(_) | What::Hole => {}
            What::Split(axis) if axis == along => {
                self.outermost(at, end).into_iter().for_each(|part| self.touching(part, along, end, windows));
            }
            What::Split(_) => self.counted(at).for_each(|part| self.touching(part, along, end, windows)),
        }
    }

    /// Moves the border at a side of a leaf. Says whether there is one within the node.
    fn pull(&mut self, at: usize, leaf: usize, side: Side, by: f64) -> bool {
        let What::Split(axis) = self.parts[at].what else { return false };
        let Some(part) = self.part_with(at, leaf) else { return false };
        if self.pull(part, leaf, side, by) {
            return true;
        }
        let Some((first, second)) = self.neighbours(at, part, side).filter(|_| axis == side.axis()) else {
            return false;
        };
        let by = by.min(self.gives(second, axis, false)).max(-self.gives(first, axis, true));
        self.stretch(first, axis, true, by);
        self.stretch(second, axis, false, -by);
        self.share(at, axis, [(first, by), (second, -by)]);
        true
    }

    /// How much shorter a part can be when only the windows at one end of it give way.
    fn gives(&self, at: usize, along_: Axis, end: bool) -> f64 {
        let part = &self.parts[at];
        let length = along(part.rect.size(), along_);
        match part.what {
            What::Split(axis) if axis == along_ => {
                self.outermost(at, end).map_or(0., |part| self.gives(part, along_, end))
            }
            What::Split(_) => self.counted(at).map(|part| self.gives(part, along_, end)).fold(length, f64::min),
            // Room that is open stays wide enough for a window.
            What::Hole => (length - along(LEAST, along_)).max(0.),
            What::Window(_) => (length - part.least.map_or(0., |least| along(least, along_))).max(0.),
        }
    }

    /// Gives a part new shares for when it is longer by a length, so that only the windows at one end take it.
    fn stretch(&mut self, at: usize, along: Axis, end: bool, by: f64) {
        let What::Split(axis) = self.parts[at].what else { return };
        if axis == along {
            if let Some(part) = self.outermost(at, end) {
                self.stretch(part, along, end, by);
                self.share(at, axis, [(part, by), (part, 0.)]);
            }
            return;
        }
        let mut next = at + 1;
        while next < self.parts[at].next {
            if self.parts[next].least.is_some() {
                self.stretch(next, along, end, by);
            }
            next = self.parts[next].next;
        }
    }

    /// Gives the parts of a split the shares of their lengths, with two of them longer. A skipped one keeps its own.
    fn share(&mut self, at: usize, axis: Axis, longer: [(usize, f64); 2]) {
        let by = |part: usize| longer.iter().filter(|(other, _)| *other == part).map(|(_, by)| by).sum::<f64>();
        let length = |tree: &Self, part: usize| (along(tree.parts[part].rect.size(), axis) + by(part)).max(1.);
        let long: f64 = self.counted(at).map(|part| length(self, part)).sum();
        let shares: f64 = self.counted(at).map(|part| self.parts[part].share).sum();
        let mut next = at + 1;
        while next < self.parts[at].next {
            if self.parts[next].least.is_some() {
                self.parts[next].share = length(self, next) / long * shares;
            }
            next = self.parts[next].next;
        }
    }
}
