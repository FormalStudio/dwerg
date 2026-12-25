//! What an X11 window says of itself, and what follows from it. The rules are in `docs/ARCHITECTURE.md`, "X11", and none of
//! them has a program's name in it.

use dwerg_layout::{Level, Point, WindowState};
use smithay::{
    reexports::x11rb::properties::WmSizeHintsSpecification,
    xwayland::{
        X11Surface,
        xwm::{WmInputModel, WmWindowType},
    },
};

use super::place::from_x11;
use crate::xdg::WindowInfo;

/// A copy, so that nothing of the window manager is kept with it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Said {
    pub info: WindowInfo,
    /// The X11 window that it is a dialog of.
    pub parent: Option<u32>,
    pub modal: bool,
    /// Where it wants to be on the desktop, when it said so.
    pub place: Option<Point>,
    /// Whether the dash, the switcher and the overview have it.
    pub listed: bool,
    /// Whether it gets the keyboard when it opens.
    pub focus: bool,
    /// What it is when it opens.
    pub state: WindowState,
}

/// Whether it is something that is shown for a while beside the windows, and never used with the keyboard.
fn is_shown_only(kind: WmWindowType) -> bool {
    use WmWindowType::{Combo, Dnd, DropdownMenu, Menu, Notification, PopupMenu, Tooltip};
    matches!(kind, Combo | Dnd | DropdownMenu | Menu | Notification | PopupMenu | Tooltip)
}

/// `asked` when it has asked for its place with a request, and `silent` when it said that it opens without the user.
pub(super) fn said_by(window: &X11Surface, asked: bool, silent: bool) -> Said {
    use WmWindowType::{Desktop, Dock, Normal, Splash};
    let kind = window.window_type().unwrap_or(Normal);
    // One that no window manager is to touch, or that is as good as that.
    let bare = window.is_override_redirect() || is_shown_only(kind);
    let types = window.input_model() != WmInputModel::None;
    let aside = matches!(kind, Desktop | Dock | Splash);
    // The layout gives the keyboard to no window that is in no list, so one that needs it stays in them.
    let skipped = (window.is_skip_taskbar() || window.is_skip_pager()) && !types;
    let rect = from_x11(window.last_configure());
    let own = Point::new(rect.x, rect.y);
    let hinted = match window.size_hints().and_then(|hints| hints.position) {
        Some((WmSizeHintsSpecification::UserSpecified, ..)) => true,
        // Many a toolkit says this of every window, wherever it is.
        Some(_) => own != Point::default(),
        None => false,
    };
    let level = match kind {
        Desktop => Level::Normal,
        _ if bare => Level::OverFullscreen,
        _ if window.is_above() && !types => Level::OverFullscreen,
        _ if window.is_above() || kind == Dock => Level::Above,
        _ => Level::Normal,
    };
    let class = Some(window.class()).filter(|class| !class.is_empty()).unwrap_or_else(|| window.instance());
    Said {
        info: WindowInfo { app_id: class, title: window.title() },
        parent: window.is_transient_for().filter(|_| !bare),
        modal: window.is_modal(),
        place: (bare || asked || hinted).then_some(own),
        listed: !bare && !aside && !skipped,
        focus: !bare && !aside && types && !silent,
        state: WindowState {
            minimized: !bare && window.is_hidden(),
            maximized: !bare && window.is_maximized(),
            fullscreen: !bare && window.is_fullscreen(),
            level,
            sticky: bare || aside || window.is_sticky(),
        },
    }
}
