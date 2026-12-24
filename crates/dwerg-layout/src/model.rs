use std::num::NonZeroU32;

use crate::{Insets, Rect, Size};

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
    /// A display. Given out by the backend, and not used twice in a session.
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

/// Windows that are shown together.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// Its number.
    pub id: WorkspaceId,
    /// The output that shows it.
    pub output: OutputId,
    /// Its windows, the lowest first.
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
    /// Over the others.
    pub above: bool,
    /// On every workspace of its output.
    pub sticky: bool,
    /// At an edge of the work area.
    pub tile: Option<Tile>,
}

/// The half of the work area a window fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// The left one.
    Left,
    /// The right one.
    Right,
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
    /// Where it belongs on the desktop, without its shadow. Never where it is during a motion.
    pub rect: Rect,
    /// The place and size it goes back to from maximized, fullscreen or a tile.
    pub restore: Option<Rect>,
    /// The smallest size it takes.
    pub min_size: Size,
    /// The largest size it takes, when it has one.
    pub max_size: Option<Size>,
}

/// What is known of a window before it has a place.
#[derive(Clone, Debug, PartialEq)]
pub struct NewWindow {
    /// Its number.
    pub id: WindowId,
    /// Where it asked to be, or none for the output in use.
    pub output: Option<OutputId>,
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
}
