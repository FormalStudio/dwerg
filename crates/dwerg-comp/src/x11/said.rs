//! What an X11 window says of itself, and what follows from it. The rules are in `docs/ARCHITECTURE.md`, "X11", and none of
//! them has a program's name in it.

use dwerg_layout::{Level, Point, Standing, WindowState};
use smithay::{
    reexports::x11rb::properties::WmSizeHintsSpecification,
    xwayland::{
        X11Surface,
        xwm::{MwmDecorationsHint, WmInputModel, WmWindowType},
    },
};

use crate::xdg::WindowInfo;

/// A copy, so that nothing of the window manager is kept with it.
#[derive(Clone, Debug)]
pub(crate) struct Said {
    pub info: WindowInfo,
    /// The X11 window that it is a dialog of.
    pub parent: Option<u32>,
    pub modal: bool,
    /// Where it wants to be on the desktop, when it said so.
    pub place: Option<Point>,
    /// A normal main window, eligible for tiling even if it gives a position.
    pub main: bool,
    /// Its position came from size hints, not just a configure request.
    pub hinted: bool,
    /// What the user can do with it.
    pub standing: Standing,
    /// Whether it gets the keyboard when it opens.
    pub focus: bool,
    /// What it is when it opens.
    pub state: WindowState,
    /// Whether it is a window as those of other apps, which gets a shadow and round corners when it has none.
    pub framed: bool,
    /// Whether it gets a title bar.
    pub barred: bool,
}

/// Whether it is something that is shown for a while beside the windows, and never used with the keyboard.
fn is_shown_only(kind: WmWindowType) -> bool {
    use WmWindowType::{Combo, Dnd, DropdownMenu, Menu, Notification, PopupMenu, Tooltip};
    matches!(kind, Combo | Dnd | DropdownMenu | Menu | Notification | PopupMenu | Tooltip)
}

/// Whether its app leaves the title bar to the desktop: it draws no shadow, and its Motif hints take none away.
fn wants_bar(window: &X11Surface) -> bool {
    let extents = window.frame_extents();
    let own = [extents.left, extents.top, extents.right, extents.bottom] != [0; 4];
    let titled = |hints: MwmDecorationsHint| {
        // With the first one they are what is not to be there.
        hints.contains(MwmDecorationsHint::ALL) != hints.contains(MwmDecorationsHint::TITLE)
    };
    !own && window.motif_hints().decorations.is_none_or(titled)
}

/// `own` is where it is on the desktop, `asked` when it has asked for its place with a request, and `silent` when it said that it opens without the user.
pub(super) fn said_by(window: &X11Surface, own: Point, asked: bool, silent: bool) -> Said {
    use WmWindowType::{Desktop, Dock, Normal, Splash};
    let kind = window.window_type().unwrap_or(Normal);
    // One that no window manager is to touch, or that is as good as that.
    let bare = window.is_override_redirect() || is_shown_only(kind);
    let types = window.input_model() != WmInputModel::None;
    let aside = matches!(kind, Desktop | Dock | Splash);
    let skipped = window.is_skip_taskbar() || window.is_skip_pager();
    let is_moved = window.last_configure().loc != Default::default();
    let hinted = match window.size_hints().and_then(|hints| hints.position) {
        Some((WmSizeHintsSpecification::UserSpecified, ..)) => true,
        // Many a toolkit says this of every window, wherever it is.
        Some(_) => is_moved,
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
        hinted,
        main: !bare && kind == Normal && !skipped && window.is_transient_for().is_none() && !window.is_modal(),
        standing: match (bare || aside, skipped) {
            (false, false) => Standing::Listed,
            (false, true) if types => Standing::Unlisted,
            _ => Standing::Drawn,
        },
        focus: !bare && !aside && types && !silent,
        framed: !bare && !aside,
        barred: !bare && !aside && wants_bar(window),
        state: WindowState {
            minimized: !bare && window.is_hidden(),
            maximized: !bare && window.is_maximized(),
            fullscreen: !bare && window.is_fullscreen(),
            level,
            sticky: bare || aside || window.is_sticky(),
        },
    }
}
