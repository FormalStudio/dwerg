//! `zwlr_foreign_toplevel_manager_v1`: every window for the shell, the portal and allowed programs. Everybody else gets a
//! short list of its own windows and those taken for games, on which its requests do nothing. An overlay finds the game
//! that way.

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Command, View, WindowId, WindowState};
use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, State as Said, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource,
            backend::ClientId,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use super::{Access, Restricted};
use crate::{State, xdg::WindowInfo};

/// The least time between two rounds of new names. An app can change its title as often as it likes, and libwayland ends a
/// client that has not read as much as fits its buffer.
const BETWEEN: Duration = Duration::from_millis(100);

/// What a list says of a window.
#[derive(Clone, PartialEq)]
struct Known {
    id: WindowId,
    surface: WlSurface,
    game: bool,
    info: WindowInfo,
    state: WindowState,
    active: bool,
    output: Option<Output>,
    parent: Option<WindowId>,
}

/// A list that a client asked for.
struct List {
    manager: ZwlrForeignToplevelManagerV1,
    client: Client,
    /// It has all windows, and its requests count.
    whole: bool,
    /// None for a window whose handle the client has destroyed, since it does not want to hear of it.
    handles: BTreeMap<WindowId, Option<ZwlrForeignToplevelHandleV1>>,
}

impl List {
    fn has(&self, window: &Known) -> bool {
        self.whole || window.game || window.surface.id().same_client_as(&self.manager.id())
    }

    fn handle(&self, window: WindowId) -> Option<&ZwlrForeignToplevelHandleV1> {
        self.handles.get(&window)?.as_ref()
    }

    /// Says what is different from what it was told before.
    fn tell(&mut self, display: &DisplayHandle, before: &[Known], now: &[Known]) {
        let shown: Vec<_> = now.iter().filter(|window| self.has(window)).collect();
        let gone = self.handles.extract_if(.., |id, _| !shown.iter().any(|window| window.id == *id));
        gone.filter_map(|(_, handle)| handle).for_each(|handle| handle.closed());
        let mut news = Vec::new();
        for window in &shown {
            let old = self.handles.get(&window.id).and_then(|_| before.iter().find(|old| old.id == window.id));
            if old == Some(window) {
                continue;
            }
            if old.is_none() {
                let version = self.manager.version();
                let made = self.client.create_resource::<_, _, State>(display, version, Handle(window.id));
                // It fails for a client that is gone.
                let Ok(handle) = made else { return };
                self.manager.toplevel(&handle);
                self.handles.insert(window.id, Some(handle));
            }
            news.push((old, *window));
        }
        // A window can come before the one it is a dialog of.
        for (old, window) in news {
            self.say(old, window);
        }
    }

    fn say(&self, old: Option<&Known>, now: &Known) {
        let Some(handle) = self.handle(now.id) else { return };
        if old.is_none_or(|old| old.info.title != now.info.title) {
            handle.title(now.info.title.clone());
        }
        if old.is_none_or(|old| old.info.app_id != now.info.app_id) {
            handle.app_id(now.info.app_id.clone());
        }
        let (from, to) = (old.and_then(|old| old.output.as_ref()), now.output.as_ref());
        if from != to {
            let resources = |output: Option<&Output>| -> Vec<_> {
                output.into_iter().flat_map(|output| output.client_outputs(&self.client).collect::<Vec<_>>()).collect()
            };
            resources(from).iter().for_each(|output| handle.output_leave(output));
            resources(to).iter().for_each(|output| handle.output_enter(output));
        }
        if old.is_none_or(|old| (old.state, old.active) != (now.state, now.active)) {
            handle.state(states(now, handle.version()));
        }
        if handle.version() >= zwlr_foreign_toplevel_handle_v1::EVT_PARENT_SINCE
            && old.map_or(now.parent.is_some(), |old| old.parent != now.parent)
        {
            handle.parent(now.parent.and_then(|parent| self.handle(parent)));
        }
        handle.done();
    }
}

/// An array of numbers, as the protocol has it.
fn states(window: &Known, version: u32) -> Vec<u8> {
    let fullscreen = version >= zwlr_foreign_toplevel_handle_v1::REQ_SET_FULLSCREEN_SINCE;
    let all = [
        (Said::Maximized, window.state.maximized),
        (Said::Minimized, window.state.minimized),
        (Said::Activated, window.active),
        (Said::Fullscreen, window.state.fullscreen && fullscreen),
    ];
    all.into_iter().filter(|(_, is)| *is).flat_map(|(state, _)| u32::from(state).to_ne_bytes()).collect()
}

/// The lists there are, and what they were told last.
#[derive(Default)]
pub(crate) struct Lists {
    lists: Vec<List>,
    known: Vec<Known>,
    /// No other name of a window is said before that.
    next: Time,
    /// A timer runs until then, since there is one to say.
    waits: bool,
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

/// Offers the lists, to the same clients that are offered layer-shell: to a sandboxed app with the same question.
pub(super) fn offer(display: &DisplayHandle, access: &Access) {
    let filter = Box::new(access.filter(Restricted::LayerShell));
    display.create_global::<State, ZwlrForeignToplevelManagerV1, _>(3, Global(filter));
}

impl State {
    /// Brings the lists up to the windows there are. Once for each turn of the event loop, since what is a game depends on
    /// the last commit as well.
    pub(crate) fn tell_lists(&mut self) {
        if self.access.lists.lists.is_empty() {
            return;
        }
        let (mut now, time) = (self.known_windows(), self.now());
        let Lists { lists, known, next, waits } = &mut self.access.lists;
        let mut renamed: Vec<_> = now
            .iter_mut()
            .filter_map(|window| Some((known.iter().find(|old| old.id == window.id)?, window)))
            .filter(|(old, window)| old.info != window.info)
            .collect();
        let mut later = None;
        if !renamed.is_empty() && time >= *next {
            *next = time + BETWEEN;
        } else if !renamed.is_empty() {
            renamed.iter_mut().for_each(|(old, window)| window.info.clone_from(&old.info));
            later = (!std::mem::replace(waits, true)).then_some(*next);
        }
        if *known != now {
            lists.iter_mut().for_each(|list| list.tell(&self.display, known, &now));
            *known = now;
        }
        if let Some(at) = later {
            // This is called again at the end of that turn.
            self.at(at, |state| state.access.lists.waits = false);
        }
    }

    fn known_windows(&self) -> Vec<Known> {
        let layout = self.desktop.layout();
        let known = |window: &dwerg_layout::Window| {
            let surface = self.xdg.surface(window.id)?.clone();
            Some(Known {
                id: window.id,
                game: self.is_game(&surface),
                surface,
                info: self.xdg.info(window.id),
                state: window.state,
                active: layout.focus() == Some(window.id),
                output: self.window_output(window.id).and_then(|id| self.outputs.output(id)).cloned(),
                parent: window.parent,
            })
        };
        layout.windows().filter_map(known).collect()
    }

    /// A client has an object for an output only now, and may have the windows on it for longer.
    pub(crate) fn tell_lists_of_output(&self, output: &Output, resource: &WlOutput) {
        let Lists { lists, known, .. } = &self.access.lists;
        for list in lists.iter().filter(|list| list.manager.id().same_client_as(&resource.id())) {
            for window in known.iter().filter(|window| window.output.as_ref() == Some(output)) {
                if let Some(handle) = list.handle(window.id) {
                    handle.output_enter(resource);
                    handle.done();
                }
            }
        }
    }

    /// Whether what a client asks of a window through its list is done.
    fn obeys(&self, handle: &ZwlrForeignToplevelHandleV1) -> bool {
        self.access
            .lists
            .lists
            .iter()
            .any(|list| list.whole && list.handles.values().flatten().any(|own| own == handle))
    }
}

impl GlobalDispatch2<ZwlrForeignToplevelManagerV1, State> for Global {
    fn bind(
        &self,
        state: &mut State,
        display: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        let manager = init.init(resource, Manager);
        let whole = state.access.filter(Restricted::ForeignToplevel)(client);
        let mut list = List { manager, client: client.clone(), whole, handles: BTreeMap::new() };
        if state.access.lists.lists.is_empty() {
            state.access.lists.known = state.known_windows();
        }
        list.tell(display, &[], &state.access.lists.known);
        state.access.lists.lists.push(list);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

struct Manager;

impl Dispatch2<ZwlrForeignToplevelManagerV1, State> for Manager {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            state.access.lists.lists.retain(|list| list.manager != *manager);
            manager.finished();
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, manager: &ZwlrForeignToplevelManagerV1) {
        state.access.lists.lists.retain(|list| list.manager != *manager);
    }
}

struct Handle(WindowId);

impl Dispatch2<ZwlrForeignToplevelHandleV1, State> for Handle {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        handle: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Request;
        if !state.obeys(handle) {
            return;
        }
        let window = self.0;
        let Some(mut now) = state.desktop.layout().window(window).map(|window| window.state) else { return };
        let was_away = now.minimized;
        match request {
            Request::Activate { .. } => {
                state.show(View::Desktop);
                return state.apply(Command::ActivateWindow(window));
            }
            Request::Close => return state.xdg.close(window),
            Request::SetMaximized => (now.maximized, now.minimized) = (true, false),
            Request::UnsetMaximized => now.maximized = false,
            Request::SetMinimized => now.minimized = true,
            Request::UnsetMinimized => now.minimized = false,
            Request::SetFullscreen { output } => {
                let layout = state.desktop.layout();
                let output = output.and_then(|output| state.outputs.from_resource(&output));
                let workspace = output.filter(|output| state.window_output(window) != Some(*output));
                if let Some(workspace) = workspace.and_then(|output| layout.active_workspace(output)) {
                    state.apply(Command::MoveToWorkspace { window, workspace });
                }
                (now.fullscreen, now.minimized) = (true, false);
            }
            Request::UnsetFullscreen => now.fullscreen = false,
            _ => return,
        }
        state.apply(Command::SetState { window, state: now });
        if was_away && !now.minimized {
            state.apply(Command::ActivateWindow(window));
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, handle: &ZwlrForeignToplevelHandleV1) {
        for list in &mut state.access.lists.lists {
            list.handles.values_mut().for_each(|own| _ = own.take_if(|own| own == handle));
        }
    }
}
