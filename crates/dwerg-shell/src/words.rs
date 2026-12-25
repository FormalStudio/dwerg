//! Every text the shell shows or has read out, in one place so that it can be translated. What stands alone has header
//! capitals, as GNOME writes its menu items, buttons and tooltips. What runs on after something else has none.

use dwerg_ui::gpui::SharedString;

pub const NEW_WINDOW: &str = "New Window";
pub const PIN: &str = "Pin to Dash";
pub const UNPIN: &str = "Unpin";
pub const QUIT: &str = "Quit";

/// The ways the windows of a workspace can be laid out.
pub const WINDOW_LAYOUT: &str = "Window Layout";
pub const FREE: &str = "Free";
pub const SPLIT: &str = "Split";
pub const SCROLLING: &str = "Scrolling";

pub const TOP_BAR: &str = "Top Bar";
pub const SYSTEM: &str = "System";
pub const DASH: &str = "Dash";
/// The button of the app grid.
pub const APPS: &str = "Apps";
/// In the search entry while nothing is written there.
pub const SEARCH_HINT: &str = "Type to search";
pub const CLEAR: &str = "Clear";
/// An app that says neither its name nor its id.
pub const UNKNOWN_APP: &str = "Unknown App";

pub fn activities(workspace: usize, count: usize) -> SharedString {
    format!("Activities, workspace {workspace} of {count}").into()
}

pub fn keyboard(layout: &str) -> SharedString {
    format!("Keyboard, {layout}").into()
}

/// The button that closes a window.
pub fn close(title: &str) -> SharedString {
    format!("Close {title}").into()
}

pub fn app(name: &SharedString, windows: usize) -> SharedString {
    match windows {
        0 => name.clone(),
        1 => format!("{name}, 1 window").into(),
        more => format!("{name}, {more} windows").into(),
    }
}
