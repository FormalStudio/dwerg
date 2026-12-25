//! Overlays and other layer-shell surfaces of apps, commits that wait, and the short list of windows.

pub mod layers;
pub(crate) mod nested;
mod short_list;
mod turns;
mod waiting;

use dwerg_comp::control::{Command, Level};
use dwerg_test::Desk;

use crate::windows::client::{App, Window};

const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
const RED: u32 = 0xffe0_1b24;

/// Opens a window whose corner is at a place of the desktop.
fn window_at(desk: &Desk, app: &mut App, place: (f64, f64), size: (i32, i32), color: u32) -> Window {
    let wish = Command::Wish { app: "app".into(), place: Some(place), level: Level::Normal, listed: true, focus: true };
    desk.control(&wish);
    let window = app.bare_window();
    window.toplevel.set_app_id("app".into());
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
    window
}
