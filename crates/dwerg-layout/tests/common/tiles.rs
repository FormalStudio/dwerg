//! Windows on one display with a layout, and what is asked about them all the time.

use dwerg_layout::{
    Change, Command, Desktop, Edges, Layout, NewWindow, Point, Rules, Size, Spot, Tiling, WindowState, WorkspaceId,
};

use super::{desktop, o, row, w, window};

pub const NONE: Edges = Edges { left: false, right: false, top: false, bottom: false };
pub const LEFT: Edges = Edges { left: true, ..NONE };
pub const RIGHT: Edges = Edges { right: true, ..NONE };
pub const TOP: Edges = Edges { top: true, ..NONE };

/// One output with a work area of 1920 x 1048 at 0, 32, and windows 1 to `count` in a layout.
pub fn laid(layout: &'static dyn Layout, count: u32) -> Desktop {
    with(Tiling { layout, ..Tiling::default() }, count)
}

pub fn with(tiling: Tiling, count: u32) -> Desktop {
    let mut desktop = desktop(1, Rules { tiling, ..Rules::default() });
    (1..=count).for_each(|raw| open(&mut desktop, raw));
    desktop
}

pub fn open(desktop: &mut Desktop, raw: u32) {
    desktop.apply(Command::AddWindow(window(raw)));
}

pub fn put(desktop: &mut Desktop, raw: u32, spot: Spot) -> Vec<Change> {
    let on = desktop.window(w(raw)).unwrap().workspace;
    desktop.apply(Command::Put { window: w(raw), on, spot })
}

/// One step with the pointer on a border.
pub fn step(desktop: &mut Desktop, raw: u32, sides: Edges, x: f64, y: f64) {
    desktop.apply(Command::Pull { window: w(raw), sides, to: Point::new(x, y) });
}

pub fn pull(desktop: &mut Desktop, raw: u32, sides: Edges, x: f64, y: f64) {
    step(desktop, raw, sides, x, y);
    desktop.apply(Command::EndPull);
}

pub fn state(desktop: &mut Desktop, raw: u32, state: WindowState) {
    desktop.apply(Command::SetState { window: w(raw), state });
}

pub fn minimized(desktop: &mut Desktop, raw: u32, minimized: bool) {
    let was = desktop.window(w(raw)).unwrap().state;
    state(desktop, raw, WindowState { minimized, ..was });
}

/// Left and right edge.
pub fn x(desktop: &Desktop, raw: u32) -> (f64, f64) {
    let rect = desktop.window(w(raw)).unwrap().rect;
    (rect.x, rect.x + rect.width)
}

/// Upper and lower edge.
pub fn y(desktop: &Desktop, raw: u32) -> (f64, f64) {
    let rect = desktop.window(w(raw)).unwrap().rect;
    (rect.y, rect.y + rect.height)
}

pub fn pulled(desktop: &Desktop, raw: u32, sides: Edges) -> Vec<u32> {
    desktop.pulled(w(raw), sides).into_iter().map(|id| id.raw()).collect()
}

pub fn order(desktop: &Desktop) -> Vec<u32> {
    desktop.order(row(desktop, 1)[0]).iter().map(|id| id.raw()).collect()
}

pub fn choose(desktop: &mut Desktop, layout: &'static dyn Layout) {
    let workspace = row(desktop, 1)[0];
    desktop.apply(Command::SetLayout { workspace, layout: Some(layout) });
}

/// Opens a window with a smallest size.
pub fn open_large(desktop: &mut Desktop, raw: u32, width: f64, height: f64) {
    desktop.apply(Command::AddWindow(NewWindow { min_size: Size::new(width, height), ..window(raw) }));
}

/// The windows among 1 to `count` that have a tile.
pub fn placed(desktop: &Desktop, count: u32) -> Vec<u32> {
    (1..=count).filter(|raw| desktop.is_placed(w(*raw))).collect()
}

/// The first workspace of the first output.
pub fn first(desktop: &Desktop) -> WorkspaceId {
    row(desktop, 1)[0]
}

/// The windows of a workspace from the back to the front.
pub fn stack(desktop: &Desktop, on: WorkspaceId) -> Vec<u32> {
    let workspace = desktop.workspaces(o(1)).find(|w| w.id == on).unwrap();
    workspace.windows.iter().map(|id| id.raw()).collect()
}
