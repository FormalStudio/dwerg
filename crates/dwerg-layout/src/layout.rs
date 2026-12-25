//! What a layout is, and what it is told.

use std::{collections::BTreeMap, fmt};

use crate::{Arrangement, Free, OutputId, Rect, Side, Size, Tile, WindowId};

/// A way to arrange the windows of a workspace.
///
/// It has no state: what it needs is in the arrangement it gets. It is asked for each change and never while something
/// moves. What it answers is made usable, whatever it is: a window has the first of its leaves only, one that is not
/// there has none, and one that was left out floats.
pub trait Layout: fmt::Debug + Sync {
    /// Its name in the settings. Two layouts with the same name are the same one.
    fn name(&self) -> &str;

    /// The next arrangement. `last` may come from any other layout, and is [`Arrangement::default`] when the workspace had
    /// none.
    fn next(&self, last: &Arrangement, event: &Event, field: &Field) -> Arrangement;
}

impl PartialEq for dyn Layout {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

/// What a layout is told.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// A window is new here and has no leaf. It goes beside [`Field::beside`].
    Opened(WindowId),
    /// A window is gone from here and still has its leaf.
    Closed(WindowId),
    /// The user put a window somewhere. It still has its leaf, or none when it comes from elsewhere or floated.
    Put(WindowId, Place),
    /// The user asked for something, for a window that has a leaf.
    Asked(WindowId, Ask),
    /// The area was another one until now.
    Area {
        /// The old one.
        was: Rect,
    },
}

/// Where in an arrangement a window is put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Beside a window, on that side.
    Beside(WindowId, Side),
    /// Where that window is. The two change places.
    Swap(WindowId),
    /// A column of its own, in front of the one with this number, counted from 0.
    Column(usize),
}

/// What a key asks of the layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Move the window that way.
    Move(Side),
    /// Into the column on that side, or out of a shared one.
    Column(Side),
    /// The next size.
    NextSize,
    /// The size before, or where a layout has splits, the split turned.
    Turn,
}

/// The settings `tiling.*`, and which layout a workspace has.
#[derive(Clone, Debug, PartialEq)]
pub struct Tiling {
    /// `tiling.layout`.
    pub layout: &'static dyn Layout,
    /// `layout` in `[[display]]`.
    pub displays: Vec<(OutputId, &'static dyn Layout)>,
    /// `[[workspaces.layout]]`, by the workspace's number. They count with a fixed count, since only then a workspace has
    /// a number that stays.
    pub workspaces: Vec<(u32, &'static dyn Layout)>,
    /// `tiling.gap`, between two tiles.
    pub gap: f64,
    /// `tiling.outer-gap`, between tiles and the edges of the work area.
    pub outer_gap: f64,
    /// `tiling.widths`.
    pub widths: Vec<f64>,
    /// `tiling.column-width`.
    pub column_width: f64,
    /// `tiling.follow`.
    pub follow: Follow,
}

/// Where a strip goes when a column gets the focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Follow {
    /// As little as possible until the column is whole in the view.
    #[default]
    Least,
    /// Until the column is in the middle, as far as the strip reaches.
    Centre,
}

impl Default for Tiling {
    fn default() -> Self {
        Self {
            layout: &Free,
            displays: Vec::new(),
            workspaces: Vec::new(),
            gap: 0.,
            outer_gap: 0.,
            widths: vec![1. / 3., 0.5, 2. / 3., 1.],
            column_width: 0.5,
            follow: Follow::Least,
        }
    }
}

/// What a layout and the way from its arrangement to rectangles need to know of a workspace.
#[derive(Clone, Debug)]
pub struct Field<'a> {
    /// The work area without the outer gap, on the desktop.
    pub area: Rect,
    /// The settings.
    pub tiling: &'a Tiling,
    /// Every window of the workspace, whether it has a leaf or not, in the workspace's order.
    pub order: &'a [WindowId],
    /// The window that a new one goes beside: the one with a leaf that was used last, or for one that returns the one
    /// before it in the order. None while no window has a leaf.
    pub beside: Option<WindowId>,
    /// What is known of each of them.
    pub windows: BTreeMap<WindowId, Occupant>,
}

/// What an arrangement needs to know of a window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Occupant {
    /// The smallest size it takes.
    pub min_size: Size,
    /// How many windows were opened before it.
    pub opened: u32,
    /// Whether it is minimized or floats, and only its leaf is there. One in the user's hand is not away.
    pub away: bool,
    /// What it covers instead of its place, when it is fullscreen or maximized.
    pub cover: Option<Rect>,
    /// Whether it can be seen on its workspace: it is not minimized, and no maximized or fullscreen window lies over it.
    pub seen: bool,
    /// The place it wants among free windows, with the size as shares of the work area.
    pub tile: Option<(Tile, Size)>,
}
