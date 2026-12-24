//! Windows: `xdg_toplevel` in the layout and the scene. Popups are in [`popup`](self::popup), title bars in `decoration`.
//!
//! The layout decides where a window is and what state it has, and the window hears it with a configure. A window that has
//! no state with a size of its own may take another size by itself, which the layout then hears.

mod decoration;
mod popup;

use std::collections::BTreeMap;

use dwerg_layout::{Command, NewWindow, OutputId, Point, Rect, Size, Tile, WindowId, WindowState};
use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            DisplayHandle, Resource,
            protocol::{wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::Serial,
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, SurfaceCachedState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
    },
};

use crate::{State, surface::geometry};

struct Entry {
    toplevel: ToplevelSurface,
    /// It had a picture, so the layout knows it.
    mapped: bool,
    /// What it asked to be, and the output it asked for, before the layout knew it.
    wanted: (WindowState, Option<OutputId>),
    /// The size the window has, or was asked to take last.
    size: Size,
    /// The configure that asked for that size, until the window has answered it.
    resize: Option<Serial>,
    /// Configures so far.
    configures: u64,
}

/// All windows.
pub struct Xdg {
    state: XdgShellState,
    windows: BTreeMap<WindowId, Entry>,
    last: u32,
    popups: Vec<popup::Popup>,
    decorations: decoration::Decorations,
    #[cfg(feature = "test-control")]
    wishes: BTreeMap<String, Wish>,
}

/// What a window says of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowInfo {
    /// The app it belongs to.
    pub app_id: String,
    /// Its title.
    pub title: String,
}

/// What the next window of an app asks for beyond `xdg_toplevel`. An X11 window says such things by itself; until there
/// are any, tests say them.
#[cfg(feature = "test-control")]
#[derive(Clone, Copy, Debug)]
pub struct Wish {
    /// The point of the desktop for its upper left corner.
    pub place: Option<Point>,
    /// Which windows it is over.
    pub level: dwerg_layout::Level,
    /// Whether the dash, the switcher and the overview have it.
    pub listed: bool,
    /// Whether it may take the focus.
    pub focus: bool,
}

impl Xdg {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            state: XdgShellState::new::<State>(display),
            windows: BTreeMap::new(),
            last: 0,
            popups: Vec::new(),
            decorations: decoration::Decorations::new(display),
            #[cfg(feature = "test-control")]
            wishes: BTreeMap::new(),
        }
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
}

/// Whether a window with this state has the size it was given and no other.
fn has_fixed_size(state: &WindowState) -> bool {
    state.fullscreen || state.maximized || state.tile.is_some()
}

fn whole(size: Size) -> (i32, i32) {
    (size.width.round() as i32, size.height.round() as i32)
}

impl Entry {
    /// Tells a window its state, its size and the room there is, when something of that is news.
    fn configure(&mut self, state: &WindowState, active: bool, size: Size, room: Rect) {
        let flags = [
            (xdg_toplevel::State::Activated, active),
            (xdg_toplevel::State::Maximized, state.maximized),
            (xdg_toplevel::State::Fullscreen, state.fullscreen),
            (xdg_toplevel::State::TiledLeft, state.tile == Some(Tile::Left)),
            (xdg_toplevel::State::TiledRight, state.tile == Some(Tile::Right)),
            (xdg_toplevel::State::TiledTop, state.tile.is_some()),
            (xdg_toplevel::State::TiledBottom, state.tile.is_some()),
        ];
        self.toplevel.with_pending_state(|pending| {
            for (flag, on) in flags {
                if on {
                    pending.states.set(flag)
                } else {
                    pending.states.unset(flag)
                };
            }
            pending.bounds = Some(whole(room.size()).into());
        });
        let resized = whole(size) != whole(self.size);
        if resized || self.toplevel.has_pending_changes() {
            self.send(resized.then_some(size));
        }
    }

    /// Sends what is pending, whether or not it is news. `size` when it asks for another one.
    fn send(&mut self, size: Option<Size>) {
        self.size = size.unwrap_or(self.size);
        self.toplevel.with_pending_state(|pending| pending.size = Some(whole(self.size).into()));
        let serial = self.toplevel.send_configure();
        self.configures += 1;
        if size.is_some() {
            self.resize = Some(serial);
        }
    }

    /// Whether the picture that was committed last is the answer to the last size it was asked for.
    fn has_answered(&self) -> bool {
        let answered = self.toplevel.with_cached_state(|state| state.last_acked.as_ref().map(|acked| acked.serial));
        self.resize.is_none_or(|asked| answered.is_some_and(|answered| answered.is_no_older_than(&asked)))
    }
}

/// The smallest and the largest size a window takes. A side without a limit is 0 in the protocol.
fn limits(root: &WlSurface) -> (Size, Option<Size>) {
    let SurfaceCachedState { min_size, max_size, .. } =
        with_states(root, |states| *states.cached_state.get::<SurfaceCachedState>().current());
    let most = |side: i32| if side > 0 { f64::from(side) } else { f64::INFINITY };
    let max = (max_size.w > 0 || max_size.h > 0).then(|| Size::new(most(max_size.w), most(max_size.h)));
    (Size::new(min_size.w.into(), min_size.h.into()), max)
}

impl State {
    /// Says what the next window of an app asks for.
    #[cfg(feature = "test-control")]
    pub fn wish(&mut self, app_id: String, wish: Wish) {
        self.xdg.wishes.insert(app_id, wish);
    }

    /// Moves the upper left corner of a window, which is known by its client and by the number of its surface there.
    #[cfg(feature = "test-control")]
    pub fn put_window(&mut self, client: &crate::access::Kind, surface: u32, at: Point) {
        let of_client = |surface: &WlSurface| {
            let client_of = surface.client();
            client_of
                .is_some_and(|c| c.get_data::<crate::state::ClientState>().is_some_and(|data| data.kind == *client))
        };
        let found = self.xdg.windows.iter().find(|(_, entry)| {
            let root = entry.toplevel.wl_surface();
            root.id().protocol_id() == surface && of_client(root)
        });
        let Some(window) = found.map(|(id, _)| *id) else { return };
        if let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) {
            self.apply(Command::SetRect { window, rect: Rect::new(at.x, at.y, rect.width, rect.height) });
        }
    }

    /// Handles a commit in the tree of a window.
    pub(crate) fn commit_window(&mut self, root: &WlSurface) {
        let Some(id) = self.xdg.window(root) else { return };
        let (geometry, (min_size, max_size)) = (geometry(root), limits(root));
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        if max_size.is_some_and(|max| max.width < min_size.width || max.height < min_size.height) {
            let error = xdg_toplevel::Error::InvalidSize;
            return entry.toplevel.xdg_toplevel().post_error(error, "the smallest size is over the largest");
        }
        let Some(geometry) = geometry else {
            if std::mem::take(&mut entry.mapped) {
                (entry.size, entry.resize, entry.wanted) = Default::default();
                self.unmap_window(id, root);
            } else if !entry.toplevel.is_initial_configure_sent() {
                self.configure_unmapped(id);
            }
            return;
        };
        if !entry.mapped {
            entry.mapped = true;
            self.map_window(id, root, geometry.size());
        } else {
            let answered = entry.has_answered();
            if answered {
                (entry.size, entry.resize) = (geometry.size(), None);
            }
            self.apply(Command::SetLimits { window: id, min_size, max_size });
            if answered && self.desktop.layout().window(id).is_some_and(|window| !has_fixed_size(&window.state)) {
                self.resized(id, geometry.size());
            }
        }
        self.move_tree(root, Point::new(-geometry.x, -geometry.y));
    }

    fn map_window(&mut self, id: WindowId, root: &WlSurface, size: Size) {
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        (entry.size, entry.resize) = (size, None);
        let (state, output) = entry.wanted;
        let parent = entry.toplevel.parent().and_then(|parent| self.xdg.window(&parent));
        let (min_size, max_size) = limits(root);
        #[allow(unused_mut, reason = "only a test wishes for something else")]
        let mut new = NewWindow {
            id,
            output: output.or_else(|| self.output_in_use()),
            place: None,
            parent,
            size,
            min_size,
            max_size,
            state,
            focus: true,
            listed: true,
        };
        #[cfg(feature = "test-control")]
        if let Some(wish) = self.xdg.wishes.remove(&self.xdg.info(id).app_id) {
            (new.place, new.listed, new.focus) = (wish.place, wish.listed, wish.focus);
            new.state.level = wish.level;
        }
        self.apply(Command::AddWindow(new));
        if let Some(node) = self.window_node(id) {
            self.show_tree(root, node);
        }
    }

    fn unmap_window(&mut self, id: WindowId, root: &WlSurface) {
        self.dismiss_popups_of(root);
        self.drop_tree(root);
        self.apply(Command::RemoveWindow(id));
    }

    /// The first configure of a window, or another one for what it asked for before its first picture.
    fn configure_unmapped(&mut self, id: WindowId) {
        let Some((state, output)) = self.xdg.windows.get(&id).map(|entry| entry.wanted) else { return };
        let output = output.or_else(|| self.output_in_use());
        let Some(room) = output.and_then(|output| self.room(output, state.fullscreen)) else { return };
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        let size = if has_fixed_size(&state) { room.size() } else { Size::default() };
        let root = entry.toplevel.wl_surface().clone();
        entry.configure(&state, false, size, room);
        self.scale_for(&root);
    }

    /// What a window can cover on an output, on the desktop.
    fn room(&self, output: OutputId, fullscreen: bool) -> Option<Rect> {
        if fullscreen { self.outputs.rect(output) } else { self.desktop.layout().work_area(output) }
    }

    /// The output a window belongs to.
    pub(crate) fn window_output(&self, id: WindowId) -> Option<OutputId> {
        let layout = self.desktop.layout();
        let workspace = layout.window(id)?.workspace;
        layout.outputs().map(|output| output.id).find(|output| layout.workspaces(*output).any(|w| w.id == workspace))
    }

    /// Tells a window what the layout made of it. Called for each window that changed, while the changes are gone through,
    /// so it does nothing to the layout itself.
    pub(crate) fn window_placed(&mut self, id: WindowId) {
        let output = self.window_output(id);
        let layout = self.desktop.layout();
        let Some(window) = layout.window(id).cloned() else { return };
        let active = layout.focus() == Some(id);
        let room = output.and_then(|output| self.room(output, window.state.fullscreen)).unwrap_or(window.rect);
        let Some(entry) = self.xdg.windows.get(&id).filter(|entry| entry.mapped) else { return };
        let root = entry.toplevel.wl_surface().clone();
        let moved = self.is_tree_elsewhere(&root);
        let left = if moved { self.tree_enters(&root) } else { None };
        if let Some(entry) = self.xdg.windows.get_mut(&id) {
            entry.configure(&window.state, active, window.rect.size(), room);
        }
        if moved {
            self.tree_leaves(&root, left.as_ref());
            self.popups_on_output(&root);
        }
        self.place_popups_again(&root);
    }

    /// Tells every window what the layout made of it: which one is active, and where they are.
    pub(crate) fn windows_placed(&mut self) {
        let mapped = self.xdg.windows.iter().filter(|(_, entry)| entry.mapped).map(|(id, _)| *id);
        for id in mapped.collect::<Vec<_>>() {
            self.window_placed(id);
        }
    }

    /// A window asks to be something else. It gets a configure in any case, as the protocol says.
    fn window_wants(&mut self, toplevel: &ToplevelSurface, output: Option<OutputId>, to: impl Fn(&mut WindowState)) {
        let Some(id) = self.xdg.window(toplevel.wl_surface()) else { return };
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        let before = entry.configures;
        if entry.mapped {
            let Some(mut state) = self.desktop.layout().window(id).map(|window| window.state) else { return };
            to(&mut state);
            let layout = self.desktop.layout();
            let workspace =
                output.filter(|_| output != self.window_output(id)).and_then(|o| layout.active_workspace(o));
            if let Some(workspace) = workspace {
                self.apply(Command::MoveToWorkspace { window: id, workspace });
            }
            self.apply(Command::SetState { window: id, state });
        } else {
            to(&mut entry.wanted.0);
            entry.wanted.1 = output;
            if !entry.toplevel.is_initial_configure_sent() {
                return;
            }
            self.configure_unmapped(id);
        }
        if let Some(entry) = self.xdg.windows.get_mut(&id).filter(|entry| entry.configures == before) {
            entry.send(None);
        }
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg.state
    }

    fn new_toplevel(&mut self, toplevel: ToplevelSurface) {
        self.xdg.last += 1;
        if let Some(id) = WindowId::new(self.xdg.last) {
            let entry = Entry {
                toplevel,
                mapped: false,
                wanted: Default::default(),
                size: Size::default(),
                resize: None,
                configures: 0,
            };
            self.xdg.windows.insert(id, entry);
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

    fn parent_changed(&mut self, toplevel: ToplevelSurface) {
        if let Some(window) = self.xdg.window(toplevel.wl_surface()) {
            let parent = toplevel.parent().and_then(|parent| self.xdg.window(&parent));
            self.apply(Command::SetParent { window, parent });
        }
    }

    fn maximize_request(&mut self, toplevel: ToplevelSurface) {
        self.window_wants(&toplevel, None, |state| state.maximized = true);
    }

    fn unmaximize_request(&mut self, toplevel: ToplevelSurface) {
        self.window_wants(&toplevel, None, |state| state.maximized = false);
    }

    fn fullscreen_request(&mut self, toplevel: ToplevelSurface, output: Option<WlOutput>) {
        let output = output.and_then(|output| self.outputs.from_resource(&output));
        self.window_wants(&toplevel, output, |state| state.fullscreen = true);
    }

    fn unfullscreen_request(&mut self, toplevel: ToplevelSurface) {
        self.window_wants(&toplevel, None, |state| state.fullscreen = false);
    }

    fn minimize_request(&mut self, toplevel: ToplevelSurface) {
        self.window_wants(&toplevel, None, |state| state.minimized = true);
    }

    fn new_popup(&mut self, popup: PopupSurface, positioner: PositionerState) {
        self.add_popup(popup, positioner);
    }

    fn grab(&mut self, popup: PopupSurface, _: WlSeat, _: Serial) {
        self.grab_popup(&popup);
    }

    fn reposition_request(&mut self, popup: PopupSurface, positioner: PositionerState, token: u32) {
        self.reposition_popup(&popup, positioner, token);
    }

    fn popup_destroyed(&mut self, popup: PopupSurface) {
        self.remove_popup(&popup);
    }
}
