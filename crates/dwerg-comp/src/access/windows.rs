//! `zwlr_foreign_toplevel_manager_v1`: every window for the shell, the portal and allowed programs. Everybody else gets a
//! short list of those taken for games, on which its requests do nothing: which game it is, whether it is in use and
//! fullscreen, and on which output. An overlay finds the game that way.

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

use super::Restricted;
use crate::{State, xdg::WindowInfo};

/// How long a list pays for the news of one window. An app can change its windows as often as it likes, and libwayland ends
/// a client that has not read as much as fits its buffer.
const PRICE: Duration = Duration::from_millis(20);

/// How many windows' news go out at once before that, so that what a user does is told without a wait. With names as long
/// as [`LONGEST`] they fill less than half of a socket.
const AT_ONCE: u32 = 100;

/// How long the news that were held back wait.
const LATER: Duration = Duration::from_millis(100);

/// The most bytes of a title or an app id that a list is told.
const LONGEST: usize = 256;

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
    /// The client wants no new windows any more, and keeps the ones it has.
    stopped: bool,
    /// None for a window whose handle the client has destroyed, since it does not want to hear of it.
    handles: BTreeMap<WindowId, Option<ZwlrForeignToplevelHandleV1>>,
    /// What it was told of them.
    told: Vec<Known>,
    /// When everything it was told is paid for.
    due: Time,
    /// Windows with news that were held back, the ones that have waited longest first.
    held: Vec<WindowId>,
}

impl List {
    /// What it may know of a window.
    fn sees(&self, window: &Known) -> Option<Known> {
        if self.whole {
            return Some(window.clone());
        }
        let app_id = &window.info.app_id;
        window.game.then(|| Known {
            // It has to have a title, and what the game calls itself can say what is done in it.
            info: WindowInfo { title: app_id.clone(), app_id: app_id.clone() },
            state: WindowState { fullscreen: window.state.fullscreen, ..WindowState::default() },
            parent: None,
            ..window.clone()
        })
    }

    fn handle(&self, window: WindowId) -> Option<&ZwlrForeignToplevelHandleV1> {
        self.handles.get(&window)?.as_ref()
    }

    /// Says what is different from what it was told before, as much as there is room for.
    fn tell(&mut self, display: &DisplayHandle, windows: &[Known], time: Time) {
        let mut now: Vec<_> = windows.iter().filter_map(|window| self.sees(window)).collect();
        parents_in(&mut now);
        let before = std::mem::take(&mut self.told);
        let old = |id| before.iter().find(|old| old.id == id);
        now.retain(|window| old(window.id).is_some() || !self.stopped);
        let is_news =
            |window: &&Known| old(window.id) != Some(*window) && !matches!(self.handles.get(&window.id), Some(None));
        let mut news: Vec<_> = now.iter().filter(is_news).map(|window| window.id).collect();
        // One that changes all the time goes behind the others, or they would never have their turn.
        news.sort_by_key(|id| self.held.iter().position(|held| held == id).unwrap_or(usize::MAX));
        let mut room = 0;
        while room < news.len() && self.due < time + PRICE * AT_ONCE {
            self.due = self.due.max(time) + PRICE;
            room += 1;
        }
        self.held = news.split_off(room);
        now.retain_mut(|window| {
            !self.held.contains(&window.id) || old(window.id).map(|old| *window = old.clone()).is_some()
        });
        // One that is held back is told as the parent later.
        parents_in(&mut now);
        let gone = self.handles.extract_if(.., |id, _| !now.iter().any(|window| window.id == *id));
        gone.filter_map(|(_, handle)| handle).for_each(|handle| handle.closed());
        for window in now.iter().filter(|window| old(window.id).is_none()) {
            let version = self.manager.version();
            let made = self.client.create_resource::<_, _, State>(display, version, Handle(window.id));
            // It fails for a client that is gone.
            let Ok(handle) = made else { return };
            self.manager.toplevel(&handle);
            self.handles.insert(window.id, Some(handle));
        }
        // A window can come before the one it is a dialog of.
        for window in &now {
            let old = old(window.id);
            if old != Some(window) {
                self.say(old, window);
            }
        }
        self.told = now;
    }

    /// Whether anybody hears of it.
    fn is_used(&self) -> bool {
        !self.stopped || self.handles.values().any(Option::is_some)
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

/// Leaves out the parents that are not among the windows.
fn parents_in(windows: &mut [Known]) {
    let ids: Vec<_> = windows.iter().map(|window| window.id).collect();
    windows.iter_mut().for_each(|window| window.parent = window.parent.filter(|parent| ids.contains(parent)));
}

/// As much of a name as a list is told.
fn short(mut name: String) -> String {
    name.truncate(name.floor_char_boundary(LONGEST));
    name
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

/// The lists there are.
#[derive(Default)]
pub(crate) struct Lists {
    lists: Vec<List>,
    /// The windows at the end of the last turn.
    known: Vec<Known>,
    /// A timer runs for the news that were held back.
    waits: bool,
}

impl Lists {
    /// Has a list tell of no more windows. The ones it told of go on.
    fn stop(&mut self, manager: &ZwlrForeignToplevelManagerV1) {
        self.lists.iter_mut().filter(|list| list.manager == *manager).for_each(|list| list.stopped = true);
        self.lists.retain(List::is_used);
    }
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

/// Offers the lists, to the same clients that are offered layer-shell: to a sandboxed app with the same question.
pub(super) fn offer(display: &DisplayHandle, filter: impl Fn(&Client) -> bool + Send + Sync + 'static) {
    display.create_global::<State, ZwlrForeignToplevelManagerV1, _>(3, Global(Box::new(filter)));
}

impl State {
    /// Brings the lists up to the windows there are. Once for each turn of the event loop, since what is a game depends on
    /// the last commit as well.
    pub(crate) fn tell_lists(&mut self) {
        if self.access.lists.lists.is_empty() {
            return;
        }
        let (now, time) = (self.known_windows(), self.now());
        let Lists { lists, known, waits } = &mut self.access.lists;
        if *known == now && !lists.iter().any(|list| !list.held.is_empty()) {
            return;
        }
        lists.iter_mut().for_each(|list| list.tell(&self.display, &now, time));
        lists.retain(List::is_used);
        *known = now;
        if lists.iter().any(|list| !list.held.is_empty()) && !std::mem::replace(waits, true) {
            // This is called again at the end of that turn.
            self.at(time + LATER, |state| state.access.lists.waits = false);
        }
    }

    fn known_windows(&self) -> Vec<Known> {
        let layout = self.desktop.layout();
        let known = |window: &dwerg_layout::Window| {
            let surface = self.xdg.surface(window.id)?.clone();
            let info = self.xdg.info(window.id);
            Some(Known {
                id: window.id,
                game: self.is_game(&surface),
                surface,
                info: WindowInfo { title: short(info.title), app_id: short(info.app_id) },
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
        for list in self.access.lists.lists.iter().filter(|list| list.manager.id().same_client_as(&resource.id())) {
            for window in list.told.iter().filter(|window| window.output.as_ref() == Some(output)) {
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
        _: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        let manager = init.init(resource, Manager);
        let whole = state.access.filter(Restricted::ForeignToplevel)(client);
        let list = List {
            manager,
            client: client.clone(),
            whole,
            stopped: false,
            handles: BTreeMap::new(),
            told: Vec::new(),
            due: Time::default(),
            held: Vec::new(),
        };
        state.access.lists.lists.push(list);
        state.access.lists.known.clear();
        // Now, since the client may ask for a sync next and take what came before for all there is.
        state.tell_lists();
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
            manager.finished();
            state.access.lists.stop(manager);
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, manager: &ZwlrForeignToplevelManagerV1) {
        state.access.lists.stop(manager);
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
            Request::Close => return state.close_window(window),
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
        state.access.lists.lists.retain(List::is_used);
    }
}
