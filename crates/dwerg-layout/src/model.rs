use std::num::NonZeroU32;

use crate::{Insets, Point, Rect, Size};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(NonZeroU32);

        impl $name {
            /// From the number the shell protocol uses, where 0 means none.
            pub fn new(raw: u32) -> Option<Self> {
                NonZeroU32::new(raw).map(Self)
            }

            /// The number the shell protocol uses.
            pub fn raw(self) -> u32 {
                self.0.get()
            }
        }
    };
}

id!(
    /// A monitor, not its connection: one that comes back has the same number for as long as the session lasts, on
    /// whichever connector. Given out by the compositor.
    OutputId
);
id!(
    /// A workspace. Given out by [`Desktop`](crate::Desktop), and not used twice in a session.
    WorkspaceId
);
id!(
    /// A window. Given out by the compositor, and not used twice in a session.
    WindowId
);

impl OutputId {
    /// The output that nobody sees, which holds the windows while no other is connected.
    pub(crate) const UNSEEN: Self = Self(NonZeroU32::MAX);
}

impl WorkspaceId {
    pub(crate) fn nth(number: NonZeroU32) -> Self {
        Self(number)
    }
}

/// A display and what of it can be used.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// Its number.
    pub id: OutputId,
    /// Its place on the desktop.
    pub rect: Rect,
    /// What is taken from the edges by the panel and by layer-shell surfaces.
    pub reserved: Insets,
    /// What the display does not show, in the output's own coordinates.
    pub notch: Option<Rect>,
}

impl Output {
    /// What a maximized window covers: without what is reserved, and without the strip beside a notch, whether or not
    /// a panel is there.
    pub fn work_area(&self) -> Rect {
        let mut edges = self.reserved;
        if let Some(notch) = self.notch {
            let Rect { width, height, .. } = self.rect;
            let cuts = [notch.y + notch.height, width - notch.x, height - notch.y, notch.x + notch.width];
            let least = cuts.into_iter().fold(f64::MAX, f64::min);
            let [top, right, bottom, left] = cuts.map(|cut| if cut == least { cut } else { 0. });
            edges.top = edges.top.max(top);
            if top == 0. {
                edges.right = edges.right.max(right);
                edges.bottom = edges.bottom.max(bottom);
                edges.left = edges.left.max(left);
            }
        }
        self.rect.inset(edges)
    }
}

/// Windows that are shown together.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// Its number.
    pub id: WorkspaceId,
    /// The output that shows it.
    pub output: OutputId,
    /// Its windows, the lowest first, also minimized ones and those in no list.
    pub windows: Vec<WindowId>,
}

/// What a window is at the moment. Every combination is possible; fullscreen counts before maximized, and that before
/// a tile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowState {
    /// Not shown, but in the switcher.
    pub minimized: bool,
    /// As large as the work area.
    pub maximized: bool,
    /// As large as the output.
    pub fullscreen: bool,
    /// Which windows it is over.
    pub level: Level,
    /// On every workspace of its output: it is always on the active one, and comes along when that changes.
    pub sticky: bool,
    /// At an edge of the work area.
    pub tile: Option<Tile>,
}

/// What a window is over. Within a level the one used last is in front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// The windows behind it.
    #[default]
    Normal,
    /// All normal windows, by the user's choice or the app's.
    Above,
    /// A fullscreen window as well: a notification an app draws itself.
    OverFullscreen,
}

/// The half of the work area a window fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// The left one.
    Left,
    /// The right one.
    Right,
}

/// The sides of a window that touch an edge of the work area or a neighbour, where it needs no corners and no shadow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    /// The left one.
    pub left: bool,
    /// The right one.
    pub right: bool,
    /// The upper one.
    pub top: bool,
    /// The lower one.
    pub bottom: bool,
}

/// A window.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// Its number.
    pub id: WindowId,
    /// Where it is.
    pub workspace: WorkspaceId,
    /// The window this is a dialog of.
    pub parent: Option<WindowId>,
    /// What it is.
    pub state: WindowState,
    /// Where it belongs on the desktop, without its shadow. Never where it is during a motion. It may lie partly or
    /// wholly outside of its output, which is always that of its workspace and never found from this.
    pub rect: Rect,
    /// The place and size it goes back to from maximized, fullscreen or a tile.
    pub restore: Option<Rect>,
    /// The smallest size it takes.
    pub min_size: Size,
    /// The largest size it takes, when it has one.
    pub max_size: Option<Size>,
    /// Whether the dash, the switcher and the overview have it. One in no list is drawn, but never has the focus.
    pub listed: bool,
}

/// What is known of a window before it has a place.
#[derive(Clone, Debug, PartialEq)]
pub struct NewWindow {
    /// Its number.
    pub id: WindowId,
    /// Where it asked to be, or none for the output in use.
    pub output: Option<OutputId>,
    /// The point of the desktop its upper left corner asked for, or none for a place the layout chooses. Kept to the
    /// pixel, except for a state that has a place of its own.
    pub place: Option<Point>,
    /// The window this is a dialog of.
    pub parent: Option<WindowId>,
    /// The size it came with.
    pub size: Size,
    /// The smallest size it takes.
    pub min_size: Size,
    /// The largest size it takes, when it has one.
    pub max_size: Option<Size>,
    /// What it asked to be.
    pub state: WindowState,
    /// Whether it may take the focus.
    pub focus: bool,
    /// Whether the dash, the switcher and the overview have it. An app's own notification or a tool palette asks for none of them.
    pub listed: bool,
}
