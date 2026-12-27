//! What a layout is, and what it is told.

use std::{collections::BTreeMap, fmt};

use crate::{Arrangement, Free, OutputId, Rect, Side, Size, Tile, WindowId, WorkspaceId};

/// A way to arrange the windows of a workspace.
///
/// It has no state: what it needs is in the arrangement it gets. It is asked for each change and never while something
/// moves. What it answers is made usable, whatever it is: a window has the first of its leaves only, one that is not
/// there has none, and one that was left out floats.
///
/// It answers at once. One that has to ask somebody else first answers with what will do until then, and sends what it
/// hears as [`Command::Arrange`](crate::Command::Arrange).
pub trait Layout: fmt::Debug + Sync {
    /// Its name in the settings.
    fn name(&self) -> &str;

    /// What tells it from every other layout, for when two have the same name. Only this is compared.
    fn id(&self) -> &str {
        self.name()
    }

    /// The next arrangement, made of the last one. That may come from any other layout, and is [`Arrangement::default`] when
    /// the workspace had none.
    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement;
}

impl PartialEq for dyn Layout {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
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
    /// A window that has a leaf has another smallest or largest size than this layout was told last, or it was away and has
    /// no room now that it is back.
    Limits(WindowId),
}

/// Where in an arrangement a window is put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Beside a window, on that side.
    Beside(WindowId, Side),
    /// Where that window is. The two change places.
    Swap(WindowId),
    /// A column of its own, in front of the one with this number, or at the end. Counted from 0 among the columns that
    /// have a window to show, with that of the window itself as long as it is there: what the user sees and points at.
    /// [`Field::column`] says where that is in the arrangement.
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

/// Where a window goes when it is asked to move ([`Desktop::step`](crate::Desktop::step)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// To the place of that window or past it.
    To(WindowId),
    /// Out of the column that it shares, or wherever else its layout has a place where no window is.
    Out,
    /// Nowhere: no window lies there. The next display may, and for a window without a tile always.
    End,
    /// Nowhere, although a window lies there: the move would cost one its place.
    Refused,
}

/// The settings `tiling.*`, and which layout a workspace has.
#[derive(Clone, Debug, PartialEq)]
pub struct Tiling {
    /// Layout names whose workspaces switch vertically.
    pub vertical: Vec<&'static str>,
    /// `tiling.layout`.
    pub layout: &'static dyn Layout,
    /// `layout` in `[[display]]`.
    pub displays: Vec<(OutputId, &'static dyn Layout)>,
    /// `[[workspaces.layout]]`, by the workspace's number. They count with a fixed count, since only then a workspace has
    /// a number that stays.
    pub workspaces: Vec<(u32, &'static dyn Layout)>,
    /// `tiling.together`: free windows that are snapped beside each other are a group.
    pub together: bool,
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

impl Tiling {
    /// The layout for the workspace with a number. The first one counts.
    pub(crate) fn of_number(&self, number: u32) -> Option<&'static dyn Layout> {
        self.workspaces.iter().find(|(of, _)| *of == number).map(|(_, layout)| *layout)
    }
}

impl Default for Tiling {
    fn default() -> Self {
        Self {
            vertical: vec!["scrolling"],
            layout: &Free,
            displays: Vec::new(),
            workspaces: Vec::new(),
            together: true,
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
    /// The workspace.
    pub workspace: WorkspaceId,
    /// The number of this question, for a layout that answers it once more later. None when nothing happened and somebody
    /// only wants to know what would be ([`Desktop::first_size`](crate::Desktop::first_size)).
    pub question: Option<u32>,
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
    /// How many windows were opened, or were put among others by the user, before it. Without room for all the last floats.
    pub opened: u32,
    /// Whether it is minimized or floats, and only its leaf is there. One in the user's hand is not away.
    pub away: bool,
    /// What it covers instead of its place, when it is fullscreen or maximized.
    pub cover: Option<Rect>,
    /// How many windows were raised before it, when it can be seen on its workspace: it is not minimized, and no maximized
    /// or fullscreen window lies over it.
    pub(crate) front: Option<usize>,
    /// How many windows were used last before it was.
    pub(crate) used: Option<usize>,
    /// The place it is to have among free windows, with the size as shares of the work area.
    pub(crate) tile: Option<(Tile, Size)>,
}
