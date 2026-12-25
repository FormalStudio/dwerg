//! How the windows of a workspace share it, as small trees that know no pixel, and how such a tree is changed.

use std::collections::BTreeSet;

use crate::WindowId;

/// How the windows of a workspace share it. Never says a pixel: [`Field::resolve`](crate::Field::resolve) does.
#[derive(Clone, Debug, PartialEq)]
pub enum Arrangement {
    /// Windows lie where the user put them. What is snapped together is a group, a tree over the whole work area with
    /// room left open in it. The one in front is the last.
    Free {
        /// The groups, each with a window at least.
        groups: Vec<Node>,
    },
    /// One tree fills the work area. Without a window it is a [`Node::Hole`].
    Fill(Node),
    /// Columns side by side, as long as they need.
    Strip(Vec<Column>),
}

/// One of the columns of a strip.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// Its share of the work area's width.
    pub width: f64,
    /// Whether the user gave it that width. One that has no such width fills the area while it is alone.
    pub by_hand: bool,
    /// Its windows.
    pub node: Node,
}

/// A part of an arrangement.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// Also a window that is away for a while: it is skipped, and its share stays written.
    Window(WindowId),
    /// Room without a window, only in a group.
    Hole,
    /// Several parts, the left or upper one first.
    Split {
        /// How they lie.
        axis: Axis,
        /// Each with its share. They add up to 1.
        parts: Vec<(f64, Node)>,
    },
}

/// How the parts of a split lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side.
    Horizontal,
    /// One over another.
    Vertical,
}

/// A side of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The left one.
    Left,
    /// The right one.
    Right,
    /// The upper one.
    Top,
    /// The lower one.
    Bottom,
}

impl Side {
    /// The direction it lies in.
    pub fn axis(self) -> Axis {
        if matches!(self, Self::Left | Self::Right) { Axis::Horizontal } else { Axis::Vertical }
    }

    /// Whether what lies there comes later in a split.
    pub fn is_after(self) -> bool {
        matches!(self, Self::Right | Self::Bottom)
    }
}

impl Default for Arrangement {
    fn default() -> Self {
        Self::Free { groups: Vec::new() }
    }
}

impl Node {
    /// Two parts, the first with that share.
    pub fn split(axis: Axis, share: f64, first: Self, second: Self) -> Self {
        Self::Split { axis, parts: vec![(share, first), (1. - share, second)] }
    }

    /// The windows in it, left before right and upper before lower.
    pub fn windows(&self) -> Vec<WindowId> {
        match self {
            Self::Window(id) => vec![*id],
            Self::Hole => Vec::new(),
            Self::Split { parts, .. } => parts.iter().flat_map(|(_, part)| part.windows()).collect(),
        }
    }

    /// The leaf of a window.
    pub fn leaf_mut(&mut self, id: WindowId) -> Option<&mut Self> {
        match self {
            Self::Window(other) if *other == id => Some(self),
            Self::Split { parts, .. } => parts.iter_mut().find_map(|(_, part)| part.leaf_mut(id)),
            _ => None,
        }
    }

    /// The same without the windows that are not to be kept. Their room stays open when there may be holes, and else
    /// the others share it in proportion. None when nothing is left.
    pub(crate) fn kept(self, holes: bool, keep: &mut dyn FnMut(WindowId) -> bool) -> Option<Self> {
        let hole = holes.then_some(Self::Hole);
        match self {
            Self::Window(id) if keep(id) => Some(Self::Window(id)),
            Self::Window(_) | Self::Hole => hole,
            Self::Split { axis, parts } => {
                let left = |(share, part): (f64, Self)| Some((usable(share), part.kept(holes, keep)?));
                let mut parts: Vec<_> = parts.into_iter().filter_map(left).collect();
                if parts.iter().all(|(_, part)| *part == Self::Hole) {
                    return hole;
                }
                if parts.len() == 1 {
                    return parts.pop().map(|(_, part)| part);
                }
                let sum: f64 = parts.iter().map(|(share, _)| share).sum();
                // Not again and again, or the shares would drift.
                if (sum - 1.).abs() > 1e-9 {
                    parts.iter_mut().for_each(|(share, _)| *share /= sum);
                }
                Some(Self::Split { axis, parts })
            }
        }
    }

    fn rename(&mut self, to: &mut dyn FnMut(WindowId) -> WindowId) {
        match self {
            Self::Window(id) => *id = to(*id),
            Self::Hole => {}
            Self::Split { parts, .. } => parts.iter_mut().for_each(|(_, part)| part.rename(to)),
        }
    }
}

/// A share as a plugin may have written it, as one that can be reckoned with.
fn usable(share: f64) -> f64 {
    if share.is_finite() { share.clamp(1e-3, 1e3) } else { 1. }
}

impl Arrangement {
    /// Its trees, in the order they are read.
    pub fn nodes(&self) -> Vec<&Node> {
        match self {
            Self::Free { groups } => groups.iter().collect(),
            Self::Fill(node) => vec![node],
            Self::Strip(columns) => columns.iter().map(|column| &column.node).collect(),
        }
    }

    /// The same, to be changed.
    pub fn nodes_mut(&mut self) -> Vec<&mut Node> {
        match self {
            Self::Free { groups } => groups.iter_mut().collect(),
            Self::Fill(node) => vec![node],
            Self::Strip(columns) => columns.iter_mut().map(|column| &mut column.node).collect(),
        }
    }

    /// The windows with a leaf, in the order they are read.
    pub fn windows(&self) -> Vec<WindowId> {
        self.nodes().into_iter().flat_map(Node::windows).collect()
    }

    /// Whether a window has a leaf.
    pub fn contains(&self, id: WindowId) -> bool {
        self.windows().contains(&id)
    }

    /// Takes the leaf of a window away. The others in its split share its room in proportion, or in a group it stays
    /// open.
    pub fn remove(&mut self, id: WindowId) {
        self.keep(&mut |other| other != id);
    }

    /// Takes the leaves away of all windows that are not to be kept, and the second one of any other. Afterwards every
    /// share can be reckoned with, whoever wrote it.
    pub(crate) fn keep(&mut self, keep: &mut dyn FnMut(WindowId) -> bool) {
        let mut seen = BTreeSet::new();
        let keep = &mut |id| keep(id) && seen.insert(id);
        match std::mem::take(self) {
            Self::Free { groups } => {
                let groups = groups.into_iter().filter_map(|group| group.kept(true, keep));
                *self = Self::Free { groups: groups.filter(|group| *group != Node::Hole).collect() };
            }
            Self::Fill(node) => *self = Self::Fill(node.kept(false, keep).unwrap_or(Node::Hole)),
            Self::Strip(columns) => {
                let left = |column: Column| {
                    let width = usable(column.width).clamp(0.05, 1.);
                    Some(Column { width, node: column.node.kept(false, keep)?, ..column })
                };
                *self = Self::Strip(columns.into_iter().filter_map(left).collect());
            }
        }
    }

    /// Halves the place of `beside` and puts a window on that side of it. Changes nothing when `beside` has no leaf.
    pub fn split(&mut self, beside: WindowId, side: Side, id: WindowId) {
        if let Some(leaf) = self.nodes_mut().into_iter().find_map(|node| node.leaf_mut(beside)) {
            let (first, second) = if side.is_after() { (beside, id) } else { (id, beside) };
            *leaf = Node::split(side.axis(), 0.5, Node::Window(first), Node::Window(second));
        }
    }

    /// Two windows change places. When only one has a leaf, the other gets it.
    pub fn swap(&mut self, a: WindowId, b: WindowId) {
        let to = &mut |id| match id {
            _ if id == a => b,
            _ if id == b => a,
            _ => id,
        };
        self.nodes_mut().into_iter().for_each(|node| node.rename(to));
    }

    /// Brings the windows in line with an order: in a tree the places stay and the windows fill them, in a strip the
    /// columns sort by their first window and hold together. Groups stay as they are.
    pub(crate) fn refill(&mut self, order: &[WindowId]) {
        let at = |id: &WindowId| order.iter().position(|other| other == id);
        match self {
            Self::Free { .. } => {}
            Self::Fill(node) => {
                let mut windows = node.windows();
                windows.sort_by_key(at);
                let mut next = windows.into_iter();
                node.rename(&mut |id| next.next().unwrap_or(id));
            }
            Self::Strip(columns) => columns.sort_by_key(|column| column.node.windows().first().and_then(at)),
        }
    }
}
