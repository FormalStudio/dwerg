//! Windows: `xdg_toplevel` in the layout and the scene, and `xdg_popup`.
//!
//! Until WP 1C lands a window gets the size it asks for and is never told another one, and popups are not shown.

use std::collections::BTreeMap;

use dwerg_layout::{Command, NewWindow, Size, WindowId, WindowState};
use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            DisplayHandle,
            protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::Serial,
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
        },
    },
};

use crate::{State, surface::surface_size};

struct Entry {
    toplevel: ToplevelSurface,
    /// It had a picture, so the layout knows it.
    mapped: bool,
}

/// All windows.
pub struct Xdg {
    state: XdgShellState,
    windows: BTreeMap<WindowId, Entry>,
    last: u32,
}

/// What a window says of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowInfo {
    /// The app it belongs to.
    pub app_id: String,
    /// Its title.
    pub title: String,
}

impl Xdg {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self { state: XdgShellState::new::<State>(display), windows: BTreeMap::new(), last: 0 }
    }

    /// The surface of a window.
    pub fn surface(&self, window: WindowId) -> Option<&WlSurface> {
        self.windows.get(&window).map(|entry| entry.toplevel.wl_surface())
    }

    /// The window of a surface.
    pub fn window(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows.iter().find(|(_, entry)| entry.toplevel.wl_surface() == surface).map(|(id, _)| *id)
    }

    /// What a window says of itself.
    pub fn info(&self, window: WindowId) -> WindowInfo {
        let Some(surface) = self.surface(window) else { return WindowInfo::default() };
        with_states(surface, |states| {
            let data = states.data_map.get::<XdgToplevelSurfaceData>().and_then(|data| data.lock().ok());
            data.map(|data| WindowInfo {
                app_id: data.app_id.clone().unwrap_or_default(),
                title: data.title.clone().unwrap_or_default(),
            })
            .unwrap_or_default()
        })
    }

    /// Asks a window to close.
    pub fn close(&self, window: WindowId) {
        if let Some(entry) = self.windows.get(&window) {
            entry.toplevel.send_close();
        }
    }

    /// Tells the windows which one is active.
    pub(crate) fn activate(&self, window: Option<WindowId>) {
        for (id, entry) in &self.windows {
            entry.toplevel.with_pending_state(|state| {
                if Some(*id) == window {
                    state.states.set(xdg_toplevel::State::Activated);
                } else {
                    state.states.unset(xdg_toplevel::State::Activated);
                }
            });
            if entry.mapped {
                entry.toplevel.send_pending_configure();
            }
        }
    }
}

impl State {
    pub(crate) fn commit_window(&mut self, root: &WlSurface) {
        let Some(id) = self.xdg.window(root) else { return };
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        let Some(size) = surface_size(root) else {
            if entry.mapped {
                entry.mapped = false;
                self.unmap_window(id, root);
            } else if !entry.toplevel.is_initial_configure_sent() {
                entry.toplevel.send_configure();
            }
            return;
        };
        if entry.mapped {
            self.resized(id, size);
            return;
        }
        entry.mapped = true;
        self.apply(Command::AddWindow(NewWindow {
            id,
            output: None,
            place: None,
            parent: None,
            size,
            min_size: Size::default(),
            max_size: None,
            state: WindowState::default(),
            focus: true,
            listed: true,
        }));
        if let Some(node) = self.window_node(id) {
            self.show_tree(root, node);
        }
    }

    fn unmap_window(&mut self, id: WindowId, root: &WlSurface) {
        self.drop_tree(root);
        self.apply(Command::RemoveWindow(id));
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg.state
    }

    fn new_toplevel(&mut self, toplevel: ToplevelSurface) {
        self.xdg.last += 1;
        if let Some(id) = WindowId::new(self.xdg.last) {
            self.xdg.windows.insert(id, Entry { toplevel, mapped: false });
        }
    }

    fn toplevel_destroyed(&mut self, toplevel: ToplevelSurface) {
        let Some(id) = self.xdg.window(toplevel.wl_surface()) else { return };
        if self.xdg.windows.remove(&id).is_some_and(|entry| entry.mapped) {
            self.unmap_window(id, toplevel.wl_surface());
        }
    }

    fn app_id_changed(&mut self, toplevel: ToplevelSurface) {
        self.window_changed(toplevel.wl_surface());
    }

    fn title_changed(&mut self, toplevel: ToplevelSurface) {
        self.window_changed(toplevel.wl_surface());
    }

    fn new_popup(&mut self, popup: PopupSurface, positioner: PositionerState) {
        popup.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
    }

    fn grab(&mut self, popup: PopupSurface, _: WlSeat, _: Serial) {
        popup.send_popup_done();
    }

    fn reposition_request(&mut self, popup: PopupSurface, positioner: PositionerState, token: u32) {
        popup.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        popup.send_repositioned(token);
    }
}
