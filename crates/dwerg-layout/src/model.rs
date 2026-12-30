use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::{Insets, Point, Rect, Side, Size};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Output {
    /// Its number.
    pub id: OutputId,
    /// Its place on the desktop.
    pub rect: Rect,
    /// What is taken from the edges by the panel and by layer-shell surfaces.
    pub reserved: Insets,
    /// What the bar covers, also one that hides and that windows go under.
    pub bar: Insets,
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

    /// What the bar leaves of the work area while it is there, as it is in the overview.
    pub fn beside_bar(&self) -> Rect {
        let (area, bar) = (self.work_area(), self.rect.inset(self.bar));
        let (x, y) = (area.x.max(bar.x), area.y.max(bar.y));
        let right = (area.x + area.width).min(bar.x + bar.width);
        let bottom = (area.y + area.height).min(bar.y + bar.height);
        Rect::new(x, y, (right - x).max(0.), (bottom - y).max(0.))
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

/// What a window is at the moment. Every combination is possible, and fullscreen counts before maximized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
}

/// What a window is over. Within a level the one used last is in front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    /// The windows behind it.
    #[default]
    Normal,
    /// All normal windows, by the user's choice or the app's.
    Above,
    /// A fullscreen window as well: a notification an app draws itself.
    OverFullscreen,
}

/// The half or the quarter of the work area that a window has among free windows. A border that was pulled makes it
/// another share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// The left half.
    Left,
    /// The right half.
    Right,
    /// The upper half.
    Top,
    /// The lower half.
    Bottom,
    /// The upper left quarter.
    TopLeft,
    /// The upper right quarter.
    TopRight,
    /// The lower left quarter.
    BottomLeft,
    /// The lower right quarter.
    BottomRight,
}

impl Tile {
    /// Where it lies from side to side and from top to bottom. A half has one of the two.
    pub(crate) fn sides(self) -> (Option<Side>, Option<Side>) {
        let x = match self {
            Self::Left | Self::TopLeft | Self::BottomLeft => Some(Side::Left),
            Self::Right | Self::TopRight | Self::BottomRight => Some(Side::Right),
            Self::Top | Self::Bottom => None,
        };
        let y = match self {
            Self::Top | Self::TopLeft | Self::TopRight => Some(Side::Top),
            Self::Bottom | Self::BottomLeft | Self::BottomRight => Some(Side::Bottom),
            Self::Left | Self::Right => None,
        };
        (x, y)
    }

    /// The one that is nearest to a place in the area.
    pub(crate) fn nearest(place: Rect, area: Rect) -> Self {
        let (middle, of) = (place.center(), area.center());
        let (left, top) = (middle.x < of.x, middle.y < of.y);
        let high = place.height > 0.9 * area.height;
        let wide = place.width > 0.9 * area.width && !high;
        match (left, top) {
            (true, _) if high => Self::Left,
            (false, _) if high => Self::Right,
            (_, true) if wide => Self::Top,
            (_, false) if wide => Self::Bottom,
            (true, true) => Self::TopLeft,
            (false, true) => Self::TopRight,
            (true, false) => Self::BottomLeft,
            (false, false) => Self::BottomRight,
        }
    }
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

/// What the user can do with a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Find it in the dash, the switcher and the overview.
    Listed,
    /// Use it where it is, in none of those. An app's tool palette can be one.
    Unlisted,
    /// Only see it, like an app's own notification.
    Drawn,
}

impl Standing {
    /// Whether the dash, the switcher and the overview have it.
    pub fn is_listed(self) -> bool {
        self == Self::Listed
    }

    /// Whether it can have the focus.
    pub fn takes_focus(self) -> bool {
        self != Self::Drawn
    }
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
    /// The place and size of its own it goes back to from maximized, fullscreen or a tile of any layout.
    pub restore: Option<Rect>,
    /// Where the user put it, for as long as it is on another output, or on that one with another size. Its place there is
    /// found from this, and it is back at its own when the output is. Also for one that was seen on a neighbour of its output
    /// only, for as long as that one is away.
    pub given: Option<Given>,
    /// For a dialog of a window that has a tile: how it lies to that one. It goes along with it, and its place is found
    /// from this.
    pub over: Option<Over>,
    /// The smallest size it takes.
    pub min_size: Size,
    /// The largest size it takes, when it has one.
    pub max_size: Option<Size>,
    /// What the user can do with it.
    pub standing: Standing,
    /// Whether the user or a rule said that it floats where windows are laid out, or that it does not.
    pub floats: Option<bool>,
    /// Whether it floats when nobody said anything. Decided when it opened and when it became a dialog, never by what it
    /// says of itself later.
    pub loose: bool,
    /// Whether it has to be answered before the window it is a dialog of can be used again.
    pub modal: bool,
    /// How many windows were opened, or were put among others by the user, before it. Without room for all the last floats.
    pub opened: u32,
}

/// Where the user put a window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Given {
    /// Its place within the output.
    pub place: Rect,
    /// The output.
    pub output: OutputId,
    /// The size that one had.
    pub size: Size,
}

/// Where a dialog lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Over {
    /// The window it goes along with.
    pub window: WindowId,
    /// From the middle of that window to the dialog's upper left corner.
    pub at: Point,
}

impl Over {
    /// How a place lies to a window.
    pub(crate) fn new(window: &Window, place: Rect) -> Self {
        let middle = middle(window);
        Self { window: window.id, at: Point::new(place.x - middle.x, place.y - middle.y) }
    }

    /// The place that lies like this to a window.
    pub(crate) fn place(self, window: &Window, size: Size) -> Rect {
        let middle = middle(window);
        Rect::new(middle.x + self.at.x, middle.y + self.at.y, size.width, size.height)
    }
}

/// On a whole pixel.
fn middle(window: &Window) -> Point {
    let middle = window.rect.center();
    Point::new(middle.x.floor(), middle.y.floor())
}

impl Window {
    /// Whether nothing but the place is different.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        *self == Self { rect: self.rect, restore: self.restore, given: self.given, over: self.over, ..other.clone() }
    }

    /// Its own place and size, whatever the desktop gives it now.
    pub(crate) fn own(&mut self) -> &mut Rect {
        self.restore.as_mut().unwrap_or(&mut self.rect)
    }
}

/// What is known of a window before it has a place.
#[derive(Clone, Debug, PartialEq)]
pub struct NewWindow {
    /// Its number.
    pub id: WindowId,
    /// Where it asked to be, or none for the output in use.
    pub output: Option<OutputId>,
    /// The workspace that a rule has it on, also one that is not shown. Without one it is on that which its output shows.
    pub workspace: Option<WorkspaceId>,
    /// The point of the desktop its upper left corner asked for, or none for a place the layout chooses. Kept to the
    /// pixel, except for a state that has a place of its own.
    pub place: Option<Point>,
    /// The window this is a dialog of.
    pub parent: Option<WindowId>,
    /// The size it came with.
    pub size: Size,
    /// Whether that is one the user wants, so that a large one is no reason to open maximized.
    pub sized: bool,
    /// The smallest size it takes.
    pub min_size: Size,
    /// The largest size it takes, when it has one.
    pub max_size: Option<Size>,
    /// What it asked to be.
    pub state: WindowState,
    /// Whether it may take the focus.
    pub focus: bool,
    /// What the user can do with it.
    pub standing: Standing,
    /// Whether a rule says that it floats where windows are laid out, or that it does not. None to go by what it is.
    pub floats: Option<bool>,
    /// Whether it has to be answered before its parent can be used again.
    pub modal: bool,
}
