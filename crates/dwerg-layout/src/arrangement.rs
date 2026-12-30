//! How the windows of a workspace share it, as small trees that know no pixel, and how such a tree is changed.

use serde::{Deserialize, Serialize};

use crate::{Rect, Size, Tile, WindowId};

/// How the windows of a workspace share it. Never says a pixel: [`Field::resolve`](crate::Field::resolve) does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Arrangement {
    /// Windows lie where the user put them. What is snapped together is a group, a tree over the whole work area with
    /// room left open in it. Which of them is in front follows from the windows and not from their order here.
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Column {
    /// Its share of the work area's width.
    pub width: f64,
    /// Whether the user gave it that width. One that has no such width fills the area while it is alone.
    pub by_hand: bool,
    /// Its windows.
    pub node: Node,
}

/// A part of an arrangement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(into = "Vec<Written>", try_from = "Vec<Written>")]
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

/// A node in a list where each split stands right before its parts. A file is read to a certain depth only, and a tree of
/// many windows is deeper.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Written {
    Window(WindowId),
    Hole,
    Split(Axis, Vec<f64>),
}

/// How deep a tree that is read can be: more than a workspace has windows, and less than a stack holds.
const DEEPEST: usize = 1000;

impl From<Node> for Vec<Written> {
    fn from(node: Node) -> Self {
        fn write(node: &Node, to: &mut Vec<Written>) {
            match node {
                Node::Window(id) => to.push(Written::Window(*id)),
                Node::Hole => to.push(Written::Hole),
                Node::Split { axis, parts } => {
                    to.push(Written::Split(*axis, parts.iter().map(|(share, _)| *share).collect()));
                    parts.iter().for_each(|(_, part)| write(part, to));
                }
            }
        }
        let mut to = Self::new();
        write(&node, &mut to);
        to
    }
}

impl TryFrom<Vec<Written>> for Node {
    type Error = &'static str;

    fn try_from(from: Vec<Written>) -> Result<Self, Self::Error> {
        fn read(from: &mut std::vec::IntoIter<Written>, depth: usize) -> Option<Node> {
            Some(match from.next()? {
                Written::Window(id) => Node::Window(id),
                Written::Hole => Node::Hole,
                Written::Split(axis, shares) if depth < DEEPEST => {
                    let part = |share| Some((share, read(from, depth + 1)?));
                    Node::Split { axis, parts: shares.into_iter().map(part).collect::<Option<_>>()? }
                }
                Written::Split(..) => return None,
            })
        }
        let mut from = from.into_iter();
        let node = read(&mut from, 0).ok_or("a tree that stops halfway")?;
        from.next().map_or(Ok(node), |_| Err("more than one tree"))
    }
}

/// The parts of a split with their shares.
pub(crate) type Parts = Vec<(f64, Node)>;

/// Gets a split and the number of one of its parts, and says whether that was the one it wants.
type Takes<'a> = dyn FnMut(&mut Axis, &mut Parts, usize) -> bool + 'a;

/// How the parts of a split lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

impl Axis {
    /// The other one.
    pub(crate) fn across(self) -> Self {
        if self == Self::Horizontal { Self::Vertical } else { Self::Horizontal }
    }
}

impl Side {
    /// The direction it lies in.
    pub fn axis(self) -> Axis {
        if matches!(self, Self::Left | Self::Right) { Axis::Horizontal } else { Axis::Vertical }
    }

    /// The one across from it.
    pub(crate) fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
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
        let mut windows = Vec::new();
        self.read(&mut windows);
        windows
    }

    fn read(&self, windows: &mut Vec<WindowId>) {
        match self {
            Self::Window(id) => windows.push(*id),
            Self::Hole => {}
            Self::Split { parts, .. } => parts.iter().for_each(|(_, part)| part.read(windows)),
        }
    }

    /// How many leaves with a window it has.
    fn count(&self) -> usize {
        match self {
            Self::Window(_) => 1,
            Self::Hole => 0,
            Self::Split { parts, .. } => parts.iter().map(|(_, part)| part.count()).sum(),
        }
    }

    /// Whether a window has a leaf in it.
    pub fn contains(&self, id: WindowId) -> bool {
        match self {
            Self::Window(other) => *other == id,
            Self::Hole => false,
            Self::Split { parts, .. } => parts.iter().any(|(_, part)| part.contains(id)),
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

    /// The part of a place that a window has by the shares.
    fn place(&self, id: WindowId, place: Rect) -> Option<Rect> {
        match self {
            Self::Window(other) => (*other == id).then_some(place),
            Self::Hole => None,
            Self::Split { axis, parts } => places(*axis, parts, place).find_map(|(part, place)| part.place(id, place)),
        }
    }

    /// The open room in the smallest split round a window that has some, by the shares.
    pub(crate) fn room_beside(&self, id: WindowId, place: Rect) -> Option<Rect> {
        let Self::Split { axis, parts } = self else { return None };
        let mut parts = places(*axis, parts, place);
        let (own, within) = parts.clone().find(|(part, _)| part.contains(id))?;
        own.room_beside(id, within).or_else(|| parts.find_map(|(part, place)| part.room(place)))
    }

    fn room(&self, place: Rect) -> Option<Rect> {
        match self {
            Self::Window(_) => None,
            Self::Hole => Some(place),
            Self::Split { axis, parts } => places(*axis, parts, place).find_map(|(part, place)| part.room(place)),
        }
    }

    /// Takes the windows out that are not to be kept. Their room stays open when there may be holes, and else the others
    /// share it in proportion. False when nothing is left that takes room.
    pub(crate) fn keep(&mut self, holes: bool, keep: &mut dyn FnMut(WindowId) -> bool) -> bool {
        match self {
            Self::Window(id) if keep(*id) => return true,
            Self::Window(_) | Self::Hole => {}
            Self::Split { parts, .. } => {
                parts.retain_mut(|(share, part)| {
                    *share = usable(*share);
                    part.keep(holes, keep)
                });
                if parts.iter().any(|(_, part)| *part != Self::Hole) {
                    if parts.len() == 1 {
                        if let Some((_, part)) = parts.pop() {
                            *self = part;
                        }
                        return true;
                    }
                    let sum: f64 = parts.iter().map(|(share, _)| share).sum();
                    // Not again and again, or the shares would drift.
                    if (sum - 1.).abs() > 1e-9 {
                        parts.iter_mut().for_each(|(share, _)| *share /= sum);
                    }
                    return true;
                }
            }
        }
        *self = Self::Hole;
        holes
    }

    /// The split that has the leaf of a window as one of its parts, and which one that is.
    pub(crate) fn parent_mut(&mut self, id: WindowId) -> Option<(Axis, &mut Parts, usize)> {
        let Self::Split { axis, parts } = self else { return None };
        if let Some(at) = parts.iter().position(|(_, part)| *part == Self::Window(id)) {
            return Some((*axis, parts, at));
        }
        parts.iter_mut().find_map(|(_, part)| part.parent_mut(id))
    }

    fn at_split(&mut self, id: WindowId, takes: &mut Takes) -> bool {
        let Self::Split { axis, parts } = self else { return false };
        let Some(at) = parts.iter().position(|(_, part)| part.contains(id)) else { return false };
        parts[at].1.at_split(id, takes) || takes(axis, parts, at)
    }

    /// Turns every split.
    pub(crate) fn turn(&mut self) {
        if let Self::Split { axis, parts } = self {
            *axis = axis.across();
            parts.iter_mut().for_each(|(_, part)| part.turn());
        }
    }

    /// Halves the place of `beside` like [`Arrangement::split`], within its split when that lies the same way.
    pub(crate) fn halve(&mut self, beside: WindowId, side: Side, id: WindowId) {
        if let Some((axis, parts, at)) = self.parent_mut(beside)
            && axis == side.axis()
        {
            let share = parts[at].0 / 2.;
            parts[at].0 = share;
            parts.insert(at + usize::from(side.is_after()), (share, Self::Window(id)));
        } else if let Some(leaf) = self.leaf_mut(beside) {
            leaf.divide(side, id);
        }
    }

    /// Puts a window under all others, with as much of the height as they have on average.
    pub(crate) fn append(&mut self, id: WindowId) {
        if let Self::Split { axis: Axis::Vertical, parts } = self {
            let count = parts.len() as f64;
            parts.iter_mut().for_each(|(share, _)| *share *= count / (count + 1.));
            parts.push((1. / (count + 1.), Self::Window(id)));
        } else {
            self.divide(Side::Bottom, id);
        }
    }

    /// Gives half of its place to a window on that side.
    fn divide(&mut self, side: Side, id: WindowId) {
        let was = std::mem::replace(self, Self::Hole);
        let (first, second) = if side.is_after() { (was, Self::Window(id)) } else { (Self::Window(id), was) };
        *self = Self::split(side.axis(), 0.5, first, second);
    }

    fn rename(&mut self, to: &mut dyn FnMut(WindowId) -> WindowId) {
        match self {
            Self::Window(id) => *id = to(*id),
            Self::Hole => {}
            Self::Split { parts, .. } => parts.iter_mut().for_each(|(_, part)| part.rename(to)),
        }
    }
}

/// The parts of a split in this place, each with its own by the shares.
fn places(axis: Axis, parts: &Parts, place: Rect) -> impl Iterator<Item = (&Node, Rect)> + Clone {
    let mut from = 0.;
    parts.iter().map(move |(share, part)| {
        let at = from;
        from += share;
        let place = match axis {
            Axis::Horizontal => Rect { x: place.x + at * place.width, width: share * place.width, ..place },
            Axis::Vertical => Rect { y: place.y + at * place.height, height: share * place.height, ..place },
        };
        (part, place)
    })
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
    pub(crate) fn nodes_mut(&mut self) -> Vec<&mut Node> {
        match self {
            Self::Free { groups } => groups.iter_mut().collect(),
            Self::Fill(node) => vec![node],
            Self::Strip(columns) => columns.iter_mut().map(|column| &mut column.node).collect(),
        }
    }

    /// The windows with a leaf, in the order they are read.
    pub fn windows(&self) -> Vec<WindowId> {
        let mut windows = Vec::new();
        self.nodes().into_iter().for_each(|node| node.read(&mut windows));
        windows
    }

    /// Whether a window has a leaf.
    pub fn contains(&self, id: WindowId) -> bool {
        match self {
            Self::Free { groups } => groups.iter().any(|group| group.contains(id)),
            Self::Fill(node) => node.contains(id),
            Self::Strip(columns) => columns.iter().any(|column| column.node.contains(id)),
        }
    }

    /// The place of a window that is snapped among free windows: the half or quarter that it is nearest to, and its share
    /// of the work area.
    pub(crate) fn tile(&self, id: WindowId) -> Option<(Tile, Size)> {
        let Self::Free { groups } = self else { return None };
        let whole = Rect::new(0., 0., 1., 1.);
        let place = groups.iter().find_map(|group| group.place(id, whole))?;
        Some((Tile::nearest(place, whole), place.size()))
    }

    /// Gives each window of a group one of its own, with its place.
    pub(crate) fn part(&mut self) {
        let Self::Free { groups } = self else { return };
        let alone = |group: Node| {
            let own = |id| {
                let mut own = group.clone();
                own.keep(true, &mut |other| other == id);
                own
            };
            group.windows().into_iter().map(own).collect::<Vec<_>>()
        };
        *groups = std::mem::take(groups).into_iter().flat_map(alone).collect();
    }

    /// Takes the leaf of a window away. The others in its split share its room in proportion, or in a group it stays
    /// open.
    pub fn remove(&mut self, id: WindowId) {
        self.keep(&mut |other| other != id);
    }

    /// Takes the leaves away of all windows that are not to be kept, and the second one of any other. Afterwards every
    /// share can be reckoned with, whoever wrote it.
    pub(crate) fn keep(&mut self, keep: &mut dyn FnMut(WindowId) -> bool) {
        // In order, in one piece: a layout is asked for each window that comes to it.
        let mut seen = Vec::with_capacity(self.nodes().into_iter().map(Node::count).sum());
        let keep = &mut |id| {
            let new = seen.binary_search(&id).err().filter(|_| keep(id));
            new.map(|at| seen.insert(at, id)).is_some()
        };
        match self {
            Self::Free { groups } => groups.retain_mut(|group| group.keep(true, keep) && *group != Node::Hole),
            Self::Fill(node) => drop(node.keep(false, keep)),
            Self::Strip(columns) => columns.retain_mut(|column| {
                column.width = usable(column.width).min(1.);
                column.node.keep(false, keep)
            }),
        }
    }

    /// Halves the place of `beside` and puts a window on that side of it. Changes nothing when `beside` has no leaf.
    pub fn split(&mut self, beside: WindowId, side: Side, id: WindowId) {
        if let Some(leaf) = self.nodes_mut().into_iter().find_map(|node| node.leaf_mut(beside)) {
            leaf.divide(side, id);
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

    /// Hands over the splits that a window is in, the smallest one first, until one is taken. Says whether one was.
    pub(crate) fn at_split(&mut self, id: WindowId, takes: &mut Takes) -> bool {
        self.nodes_mut().into_iter().any(|node| node.at_split(id, takes))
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
