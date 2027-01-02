//! The window manager: what X11 windows ask for goes to the layout, and what the layout made of it goes to them.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read as _,
    os::fd::OwnedFd,
};

use dwerg_layout::{Command, Edges, Level, OutputId, Point, Rect, WindowId, WindowState};
use rustix::{
    process::{Pid, PidfdFlags, pidfd_open},
    system::uname,
};
use smithay::{
    input::dnd::DndGrabHandler,
    reexports::{
        wayland_server::protocol::wl_surface::WlSurface,
        x11rb::{
            self,
            connection::Connection as _,
            connection::RequestConnection as _,
            errors::{ConnectionError, ReplyOrIdError},
            protocol::{
                render, res,
                xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, InputFocus, PropMode},
            },
            wrapper::ConnectionExt as _,
        },
    },
    utils::{Logical, Rectangle, SERIAL_COUNTER},
    wayland::{
        selection::SelectionTarget,
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XwmHandler,
        xwm::{PingError, Reorder, ResizeEdge, WmInputModel, WmWindowProperty, XwmDndSource, XwmId},
    },
};

#[cfg(feature = "test-control")]
use crate::control::X11Fault;
#[cfg(feature = "test-control")]
use smithay::{reexports::x11rb::errors::ReplyError, wayland::compositor::with_states};

use super::{
    asks::Asks,
    drag::is_picture,
    place::reachable,
    said::{Said, said_by},
    screen::Screen,
    tray::{frame_of, is_tray},
    typing::Bound,
};
use crate::{
    State,
    access::Program,
    surface::{OfX11, root_of},
    xdg::Limits,
};

/// How much is read of what a process has in its memory, which can be as much as it wants.
const MAPS: u64 = 1 << 20;

x11rb::atom_manager! {
    /// The names that Smithay's window manager does not tell.
    pub(super) Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_TAKE_FOCUS,
        _NET_WM_USER_TIME,
        _NET_WORKAREA,
        _NET_CURRENT_DESKTOP,
        _NET_NUMBER_OF_DESKTOPS,
        _GTK_WORKAREAS,
        _GTK_WORKAREAS_D0,
        _NET_SUPPORTED,
        _NET_FRAME_EXTENTS,
        _DWERG_TRAY,
    }
}

/// Who a window is of. To the compositor all of them are Xwayland.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum X11App {
    /// The process at the other end of the connection.
    Process(u32),
    /// The connection, where Xwayland does not know that.
    Client(u32),
}

/// Smithay's window manager with its windows. All handles into the module are in here.
pub(super) struct Manager {
    pub wm: X11Wm,
    pub atoms: Atoms,
    pub asks: Asks,
    /// Its clients have been let in.
    pub is_open: bool,
    windows: BTreeMap<u32, Window>,
    /// The apps that have had a window.
    apps: HashSet<X11App>,
    /// The window that got the keyboard last.
    focused: Option<u32>,
    pub screen: Screen,
    pub bound: Bound,
}

struct Window {
    surface: X11Surface,
    id: Option<WindowId>,
    /// It has asked for a place since it was seen last.
    asked: bool,
    /// What it was told last.
    told: Option<(Rectangle<i32, Logical>, WindowState, bool)>,
    /// Where it put itself, on the desktop and in X11. As long as it is there it hears of no other place.
    own: Option<(Rect, Rectangle<i32, Logical>)>,
    /// The display that it fills in the output for games.
    plays_on: Option<OutputId>,
    /// It has not asked to be fullscreen, and is that because it covers a display.
    covers: bool,
    /// The height of its title bar, as it was told that last.
    bar: Option<u32>,
    /// It has said that it answers when it is asked whether it lives.
    answers: bool,
    /// It has said that the user did not ask for it, by when it opened last.
    silent: bool,
    /// The tray has it in a frame of its own, or had until the tray ended.
    is_icon: bool,
    /// It has asked to be shown since it is one.
    wants_out: bool,
    /// The number of the process at the other end of its connection.
    number: Option<u32>,
    /// That process. Held from its first opening on, since the number of one that has ended can be that of another later.
    process: Option<OwnedFd>,
}

impl Window {
    fn hold_process(&mut self) {
        let Some(number) = self.number.filter(|_| self.id.is_some() && self.process.is_none()) else { return };
        let number = number.try_into().ok().and_then(Pid::from_raw);
        self.process = number.and_then(|number| pidfd_open(number, PidfdFlags::empty()).ok());
    }
}

impl Manager {
    /// It waits for answers, which only the start does.
    pub fn new(wm: X11Wm) -> Result<Self, ReplyOrIdError> {
        let connection = wm.connection();
        // x11rb waits for this at the first request to each, and here it comes with the answer below.
        connection.prefetch_extension_information(res::X11_EXTENSION_NAME)?;
        connection.prefetch_extension_information(render::X11_EXTENSION_NAME)?;
        // And for this at the first request that is larger than X11 had room for at first, as a large pointer is.
        connection.prefetch_maximum_request_bytes();
        let atoms = Atoms::new(connection)?.reply()?;
        connection.maximum_request_bytes();
        let root = connection.setup().roots.first().map_or(x11rb::NONE, |screen| screen.root);
        let asks = Asks::new(connection, root)?;
        let (windows, apps, screen, bound) = Default::default();
        let manager = Self { wm, atoms, asks, is_open: false, windows, apps, focused: None, screen, bound };
        manager.support()?;
        Ok(manager)
    }

    pub fn root(&self) -> u32 {
        self.wm.connection().setup().roots.first().map_or(x11rb::NONE, |screen| screen.root)
    }

    /// The process of a window's app, which is that at the other end of its connection if the window says so.
    fn process(&mut self, window: u32) -> Option<OwnedFd> {
        let known = self.windows.get_mut(&window)?;
        known.number.filter(|number| known.surface.pid() == Some(*number))?;
        known.process.take()
    }

    /// The X11 client that a window is of. Each has a range of numbers to itself.
    fn client(&self, window: u32) -> u32 {
        window & !self.wm.connection().setup().resource_id_mask
    }

    /// Whether two windows are of one app: of the same X11 client, or of processes that are the same, were started as one app or
    /// are served by one program. Wine has the icons of its programs in a process of its own.
    pub fn are_of_one_app(&self, one: u32, other: u32) -> bool {
        let clients = [one, other].map(|window| self.client(window));
        if clients[0] == clients[1] {
            return true;
        }
        // The answer for a window that has just come can be on its way.
        let number = |client: u32| {
            let mut its = self.windows.iter().filter(|(window, _)| self.client(**window) == client);
            its.find_map(|(_, known)| known.number)
        };
        let [Some(one), Some(other)] = clients.map(number) else { return false };
        // Only what starts an app names its unit like this. That of the session has everything in it.
        let unit = |process: u32| Program::of_process(process).unit.filter(|unit| unit.starts_with("app-"));
        one == other || unit(one).is_some_and(|its| unit(other) == Some(its)) || are_served_by_one(one, other)
    }

    /// The window that the tray hears with.
    pub fn tray(&self) -> Option<u32> {
        self.windows().find(|window| is_tray(window)).map(X11Surface::window_id)
    }

    /// Whether the tray says that it has this window in a frame, and that is there and the tray's.
    pub fn is_in_tray(&self, window: &X11Surface) -> bool {
        frame_of(window)
            .filter(|frame| self.windows.contains_key(frame))
            .zip(self.tray())
            .is_some_and(|(frame, tray)| self.client(frame) == self.client(tray))
    }

    /// Whether a window is of the X11 client whose window fills a display in the output for games.
    fn plays(&self, window: &X11Surface, on: Option<OutputId>) -> bool {
        let client = self.client(window.window_id());
        self.windows.iter().any(|(number, known)| known.plays_on == on && self.client(*number) == client)
    }

    /// Whether the client of a window has the keyboard, in whichever of its windows.
    pub fn has_keyboard(&self, window: u32) -> bool {
        self.focused.is_some_and(|focused| self.client(focused) == self.client(window))
    }

    pub fn window(&self, number: u32) -> Option<&X11Surface> {
        self.windows.get(&number).map(|known| &known.surface)
    }

    pub fn windows(&self) -> impl Iterator<Item = &X11Surface> {
        self.windows.values().map(|known| &known.surface)
    }

    pub fn is_focused(&self) -> bool {
        self.focused.is_some()
    }

    pub fn is_focus(&self, window: u32) -> bool {
        self.focused == Some(window)
    }

    /// The corner of a screen farthest from a point that no window of X11 is on, or else the farthest.
    pub fn bare_corner(&self, screen: Rectangle<i32, Logical>, from: Point) -> [i16; 2] {
        let Rectangle { loc, size } = screen;
        let (right, below) = (loc.x + size.w - 1, loc.y + size.h - 1);
        let mut corners = [(loc.x, loc.y), (right, loc.y), (loc.x, below), (right, below)];
        let far = |(x, y): (i32, i32)| (f64::from(x) - from.x).hypot(f64::from(y) - from.y);
        corners.sort_by(|one, other| far(*other).total_cmp(&far(*one)));
        let open = || self.windows.values().filter(|known| known.id.is_some() || known.is_icon);
        let is_bare = |at: &(i32, i32)| !open().any(|known| known.surface.last_configure().contains(*at));
        let (x, y) = corners.into_iter().find(is_bare).unwrap_or(corners[0]);
        [x, y].map(|at| at.clamp(i16::MIN.into(), i16::MAX.into()) as i16)
    }

    /// Gives a window the keyboard as it wants it, or takes it from all. A menu takes it by no model: it says nothing of that,
    /// since its program grabs the keyboard, and that hears nothing while no window of X11 has it.
    fn focus(&mut self, to: Option<u32>, is_menu: bool) -> Result<(), ConnectionError> {
        self.focused = to;
        let connection = self.wm.connection();
        let Some((window, surface)) = to.and_then(|to| Some((to, &self.windows.get(&to)?.surface))) else {
            connection.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?;
            return connection.flush();
        };
        let model = surface.input_model();
        if is_menu || matches!(model, WmInputModel::Passive | WmInputModel::LocallyActive) {
            connection.set_input_focus(InputFocus::NONE, window, x11rb::CURRENT_TIME)?;
        }
        if !is_menu && matches!(model, WmInputModel::GloballyActive | WmInputModel::LocallyActive) {
            let word = [self.atoms.WM_TAKE_FOCUS, x11rb::CURRENT_TIME, 0, 0, 0];
            let event = ClientMessageEvent::new(32, window, self.atoms.WM_PROTOCOLS, word);
            connection.send_event(false, window, EventMask::NO_EVENT, event)?;
        }
        connection.flush()
    }

    /// Tells a window where it is and what it is, as far as that is news.
    fn tell(
        &mut self,
        window: u32,
        mut rect: Rectangle<i32, Logical>,
        bar: u32,
        state: WindowState,
        active: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Some(known) = self.windows.get_mut(&window) else { return Ok(()) };
        let surface = &known.surface;
        let [left, top, right, below] = shadow(surface);
        rect.loc -= (left, top).into();
        rect.size += (left + right, top + below).into();
        let now = (rect, state, active);
        let before = known.told.replace(now);
        if known.bar.replace(bar) != Some(bar) && !surface.is_override_redirect() {
            let connection = self.wm.connection();
            let sides = [0, 0, bar, 0];
            connection.change_property32(
                PropMode::REPLACE,
                window,
                self.atoms._NET_FRAME_EXTENTS,
                AtomEnum::CARDINAL,
                &sides,
            )?;
            connection.flush()?;
        }
        if before == Some(now) || surface.is_override_redirect() {
            return Ok(());
        }
        if before.is_none_or(|(before, ..)| before != rect) {
            surface.configure(rect)?;
        }
        // set_hidden rewrites WM_STATE even when nothing but the geometry changed.
        if before.is_some_and(|(_, was, focused)| was == state && focused == active) {
            return Ok(());
        }
        surface.set_maximized(state.maximized)?;
        surface.set_fullscreen(state.fullscreen)?;
        surface.set_hidden(state.minimized)?;
        surface.set_above(state.level != Level::Normal)?;
        surface.set_sticky(state.sticky)?;
        surface.set_activated(active)?;
        if active && before.is_none_or(|(.., before)| !before) {
            let surface = surface.clone();
            self.wm.raise_window(&surface)?;
        }
        Ok(self.wm.connection().flush()?)
    }

    /// The smallest and the largest size of a window, and what of its picture is no shadow.
    fn limits(surface: &X11Surface) -> Limits {
        let shadow @ [left, top, right, below] = shadow(surface);
        let around = (left + right, top + below);
        let within = |size: smithay::utils::Size<i32, Logical>| {
            ((size.w.clamp(0, i16::MAX.into()) - around.0).max(0), (size.h.clamp(0, i16::MAX.into()) - around.1).max(0))
        };
        let min = surface.min_size().map(within).unwrap_or_default();
        let max = |max: i32, min: i32| if max > 0 { max.max(min) } else { 0 };
        let own = surface.max_size().map(within).unwrap_or_default();
        Limits { min, max: (max(own.0, min.0), max(own.1, min.1)), shadow }
    }
}

/// What went wrong is mostly that the window or Xwayland is gone, which is heard of in another way.
pub(super) fn note(done: Option<Result<(), impl std::fmt::Display>>) {
    if let Some(Err(error)) = done {
        tracing::debug!(%error, "X11 was not told");
    }
}

impl State {
    fn open_x11_window(&mut self, surface: WlSurface, window: &X11Surface) {
        if is_picture(window) && self.wants_x11_picture() {
            return self.hang_x11_picture(window, surface);
        }
        let hangs = self.hang_x11_menu(window);
        let (mut said, scale) = self.say_x11_window(window);
        said.place = hangs.or(said.place);
        let of = OfX11 { scale, limits: Manager::limits(window) };
        let id = self.xdg.add_x11_window(surface.clone(), window.window_id(), said, of);
        if let Some(known) = self.x11_window(window) {
            known.id = id;
            known.hold_process();
        }
        if hangs.is_some() {
            self.x11_menu_hangs(window, id);
        }
        // It can have a picture already.
        self.commit_window(&surface);
    }

    fn map_x11_window(&mut self, window: &X11Surface) {
        self.ask_for_silence(window.window_id());
        note(Some(window.set_mapped(true)));
    }

    /// The mark of an icon can be known before the frame that it names and before the tray, since Smithay reads the properties
    /// of a window when it hears of that one. So each of those has the icons looked at again.
    fn x11_mark_known(&mut self, window: &X11Surface) {
        self.x11_window_marked(window);
        let Some(manager) = self.x11.manager() else { return };
        let waits = |known: &&Window| !known.is_icon && known.surface != *window && frame_of(&known.surface).is_some();
        let waiting: Vec<_> = manager.windows.values().filter(waits).map(|known| known.surface.clone()).collect();
        waiting.iter().for_each(|other| self.x11_window_marked(other));
    }

    /// The tray has taken a window in, or given it back.
    fn x11_window_marked(&mut self, window: &X11Surface) {
        let Some(manager) = self.x11.manager() else { return };
        let is_icon = manager.is_in_tray(window);
        let Some(known) = manager.windows.get_mut(&window.window_id()) else { return };
        let was_icon = std::mem::replace(&mut known.is_icon, is_icon);
        let (wants_out, is_open) = (std::mem::take(&mut known.wants_out), known.id.is_some());
        if is_icon && is_open {
            self.unmap_x11_window(window);
            return;
        }
        if !was_icon || is_icon || is_open {
            return;
        }
        // It can have opened as a window before the tray got to that.
        if wants_out {
            self.map_x11_window(window);
        } else if let Some(surface) = window.wl_surface() {
            self.open_x11_window(surface, window);
        }
    }

    fn x11_window(&mut self, window: &X11Surface) -> Option<&mut Window> {
        self.x11.manager()?.windows.get_mut(&window.window_id())
    }

    /// The window of the layout, once it has a picture.
    fn laid_x11_window(&mut self, window: &X11Surface) -> Option<WindowId> {
        let id = self.x11_window(window)?.id?;
        self.desktop.layout().window(id).map(|window| window.id)
    }

    /// Where a window is on the desktop that has this place in X11, and the points of X11 for each of the desktop's there.
    /// `used` when it is one of the windows that the desktop places.
    pub(super) fn place_of_x11(
        &mut self,
        window: &X11Surface,
        rect: Rectangle<i32, Logical>,
        used: bool,
    ) -> (Rect, f64) {
        let on = self.x11.screens.games_at(rect).map(|(display, _)| display.id);
        // What a game opens there is a part of its picture.
        let is_its = on.is_some() && !used && self.x11.manager().is_some_and(|manager| manager.plays(window, on));
        let screens = &self.x11.screens;
        match screens.games_at(rect) {
            Some(there) if is_its => (screens.games_to_desktop(there, rect), there.0.scale),
            Some(there) => (screens.edges_to_desktop(there, rect), screens.scale),
            None => (screens.to_desktop(rect), screens.scale),
        }
    }

    fn say_x11_window(&mut self, window: &X11Surface) -> (Said, f64) {
        let whole = window.last_configure();
        let rect = without_shadow(window, whole);
        let (asked, silent) = self.x11_window(window).map_or((false, false), |known| (known.asked, known.silent));
        let used = said_by(window, Point::default(), false, false).standing.takes_focus();
        let (own, scale) = self.place_of_x11(window, rect, used);
        let mut said = said_by(window, Point::new(own.x, own.y), asked, silent);
        let covered = self.x11.screens.covered_by(whole).filter(|_| used && window.is_decorated());
        let covers = covered.is_some() && !said.state.fullscreen;
        if covers {
            said.state.fullscreen = true;
            // That is on the display it covers.
            said.place = Some(Point::new(own.x, own.y));
        }
        if let Some(known) = self.x11_window(window) {
            known.covers = covers;
            known.own = (!used).then_some((own, rect));
        }
        (said, scale)
    }

    /// A window whose first picture is still to come is somewhere else in X11 now, or of another size.
    fn x11_window_opens_anew(&mut self, window: &X11Surface) {
        let Some((id, covered)) = self.x11_window(window).and_then(|known| Some((known.id?, known.covers))) else {
            return;
        };
        let asked = !covered && self.xdg.opens_fullscreen(id);
        let (said, scale) = self.say_x11_window(window);
        let Some(known) = self.x11_window(window) else { return };
        known.covers &= !asked;
        let covers = known.covers;
        self.xdg.set_x11_place(id, said.place, scale);
        if covers != covered {
            self.x11_window_wants(window, None, |state| state.fullscreen = covers);
        }
    }

    /// The size that an X11 window has in X11 by now, without its shadow.
    pub(crate) fn x11_size(&mut self, id: WindowId) -> Option<(i32, i32)> {
        let number = self.xdg.x11_window(id)?;
        let size = self.in_x11(|state| {
            let window = state.x11.manager()?.window(number)?;
            Some(without_shadow(window, window.last_configure()).size)
        });
        size.flatten().map(|size| (size.w, size.h))
    }

    /// The layout has a window here now, under a title bar of this height.
    pub(crate) fn x11_window_placed(&mut self, window: u32, rect: Rect, bar: f64, state: WindowState, active: bool) {
        let screens = &self.x11.screens;
        let games = screens.to_games(rect).filter(|_| state.fullscreen);
        let there = games.map_or_else(|| screens.to_x11(rect), |(_, there, _)| there);
        let (plays_on, scale) = (games.map(|(id, ..)| id), games.map_or(screens.scale, |(.., scale)| scale));
        let (mut own, mut told) = (None, true);
        if let Some(known) = self.x11.manager().and_then(|manager| manager.windows.get_mut(&window)) {
            known.plays_on = plays_on;
            told = !known.surface.is_override_redirect();
            own = known.own.filter(|(place, _)| *place == rect).map(|(_, own)| own);
        }
        if let Some(id) = self.xdg.of_x11_window(window).filter(|_| told && own.is_none()) {
            let size = (there.size.w, there.size.h);
            self.set_x11_scale(id, scale, size, if games.is_some() { size } else { (i32::MAX - 1, i32::MAX - 1) });
        }
        let bar = (bar * scale).round() as u32;
        let told = self.in_x11(|state_of| {
            let manager = state_of.x11.manager();
            manager.map_or(Ok(()), |manager| manager.tell(window, own.unwrap_or(there), bar, state, active))
        });
        note(told);
    }

    /// Tells a window its place in X11 again, where the displays have others now. One that nobody tells anything stays where it is
    /// there, which can be somewhere else on the desktop.
    pub(super) fn place_x11_window_anew(&mut self, id: WindowId) {
        let Some(number) = self.xdg.x11_window(id) else { return };
        let window = self.x11.manager().and_then(|manager| manager.window(number)).cloned();
        if let Some(window) = window.filter(X11Surface::is_override_redirect) {
            return match self.laid_x11_window(&window) {
                Some(_) => self.x11_window_moved(id, &window),
                None => self.x11_window_opens_anew(&window),
            };
        }
        if let Some(known) = self.x11.manager().and_then(|manager| manager.windows.get_mut(&number)) {
            known.own = None;
        }
        self.window_placed(id);
    }

    /// The keyboard went to a surface, or to none.
    pub(crate) fn x11_focus(&mut self, surface: Option<&WlSurface>) {
        let to = surface.and_then(|surface| self.xdg.x11_window(self.xdg.window(&root_of(surface))?));
        if self.x11.manager().is_some_and(|manager| manager.focused != to) {
            if self.x11_menu_keeps_focus() {
                return;
            }
            let is_menu = self.x11_menu_has_keys() && self.x11_menu() == to;
            self.x11_menu_has_focus(to.filter(|_| is_menu));
            let told = self.in_x11(|state| state.x11.manager().map_or(Ok(()), |manager| manager.focus(to, is_menu)));
            note(told);
        }
    }

    /// Asks a window to close.
    pub(crate) fn close_x11_window(&mut self, window: WindowId) {
        let Some(window) = self.xdg.x11_window(window) else { return };
        let told = self.in_x11(|state| {
            let known = state.x11.manager().and_then(|manager| manager.windows.get(&window));
            known.map_or(Ok(()), |known| known.surface.close())
        });
        note(told);
    }

    /// The process at the other end of a window's connection, which is right for a sandboxed app too: what the window says is a
    /// number inside of its sandbox.
    pub(crate) fn x11_process_number(&mut self, window: WindowId) -> Option<u32> {
        let window = self.xdg.x11_window(window)?;
        let known = self.x11.manager()?.windows.get(&window)?;
        known.number
    }

    /// The app of a window that is one of X11.
    pub(crate) fn x11_app(&self, window: WindowId) -> Option<X11App> {
        let window = self.xdg.x11_window(window)?;
        let manager = self.x11.server.as_ref()?.manager.as_ref()?;
        let process = manager.windows.get(&window).and_then(|known| known.number);
        Some(process.map_or_else(|| X11App::Client(manager.client(window)), X11App::Process))
    }

    /// Whether an app has had no window before the one that opens.
    pub(crate) fn is_first_of_x11(&mut self, app: X11App) -> bool {
        self.x11.manager().is_some_and(|manager| manager.apps.insert(app))
    }

    /// Asks a window whether its app lives, if that is one that answers.
    pub(crate) fn ask_x11_window(&mut self, window: u32) -> bool {
        let asked = self.in_x11(|state| {
            let known = state.x11.manager()?.windows.get_mut(&window)?;
            let sent = known.surface.send_ping(SERIAL_COUNTER.next_serial().into());
            known.answers = matches!(sent, Ok(()) | Err(PingError::PingAlreadyPending(_)));
            Some(known.answers)
        });
        asked.flatten().unwrap_or(false)
    }

    /// Whether an app that says nothing is one that would be known to hang.
    pub(crate) fn x11_window_can_hang(&mut self, window: WindowId) -> bool {
        let Some(number) = self.xdg.x11_window(window) else { return false };
        self.x11.manager().and_then(|manager| manager.windows.get(&number)).is_some_and(|known| known.answers)
    }

    /// Ends the connection of a window's app, and all of its windows with that. Then the app's process can go, if that is known.
    /// Nothing ends when the window goes before that, since its number can then be that of another app's window.
    pub(crate) fn end_x11_client(&mut self, window: u32, then: impl FnOnce(Option<OwnedFd>) + 'static) {
        let Some(manager) = self.x11.manager() else { return };
        let Some(surface) = manager.window(window).cloned() else { return };
        let process = manager.process(window);
        let name = AtomEnum::WM_CLIENT_MACHINE;
        self.ask_x11(
            move |connection, _| connection.get_property(false, window, name, AtomEnum::ANY, 0, 64),
            move |state, machine| {
                // Xwayland tells of the end of a window before it answers for the next one with its number.
                if machine.is_none() || !surface.alive() {
                    return tracing::debug!("the window of an app that is to end has gone by itself");
                }
                let ended = state.in_x11(|state| -> Result<(), ConnectionError> {
                    let Some(manager) = state.x11.manager() else { return Ok(()) };
                    let connection = manager.wm.connection();
                    connection.kill_client(window)?;
                    connection.flush()
                });
                note(ended);
                // For an app on another machine it is `ssh`, with which the session there would end, and the numbers can be the
                // same by chance.
                let is_here = machine.is_some_and(|it| it.value == uname().nodename().to_bytes());
                let process = process.filter(|_| is_here);
                // Not before its connection, which takes its windows along even when it is slow to end.
                state.after_x11(move |_| then(process));
            },
        );
    }

    /// Asks for the process at the other end of a window's connection.
    fn ask_for_x11_process(&mut self, window: u32) {
        let of = res::ClientIdSpec { client: window, mask: res::ClientIdMask::LOCAL_CLIENT_PID };
        self.ask_x11(
            move |connection, _| res::query_client_ids(connection, &[of]),
            move |state, answer: Option<res::QueryClientIdsReply>| {
                let number = answer.and_then(|answer| answer.ids.first()?.value.first().copied());
                if let Some(known) = state.x11.manager().and_then(|manager| manager.windows.get_mut(&window)) {
                    known.number = number;
                    known.hold_process();
                }
            },
        );
    }

    /// Asks whether an app says that the user did not ask for this window. Xwayland answers before it tells that the window
    /// has its surface, if it is asked before the window is mapped.
    fn ask_for_silence(&mut self, window: u32) {
        let Some(name) = self.x11.manager().map(|manager| manager.atoms._NET_WM_USER_TIME) else { return };
        self.ask_x11(
            move |connection, _| connection.get_property(false, window, name, AtomEnum::CARDINAL, 0, 1),
            move |state, time| {
                let time = time.and_then(|time| time.value32()?.next());
                if let Some(known) = state.x11.manager().and_then(|manager| manager.windows.get_mut(&window)) {
                    known.silent = time == Some(0);
                }
            },
        );
    }

    /// The free parts of all outputs.
    fn free_areas(&self) -> Vec<Rect> {
        let layout = self.desktop.layout();
        self.outputs.ids().into_iter().filter_map(|id| layout.work_area(id)).collect()
    }

    /// Where a window goes that wants to be here. The top of one that is used stays in reach, unless it covers a display.
    pub(crate) fn place_for_x11(&self, own: Rect, used: bool) -> Rect {
        let covers = |rect: Rect| {
            own.x <= rect.x
                && own.y <= rect.y
                && own.x + own.width >= rect.x + rect.width
                && own.y + own.height >= rect.y + rect.height
        };
        if !used || self.outputs.ids().into_iter().filter_map(|id| self.outputs.rect(id)).any(covers) {
            return own;
        }
        reachable(own, &self.free_areas())
    }

    pub(super) fn unmap_x11_window(&mut self, window: &X11Surface) {
        // The X server takes the keyboard from it, and it can come back under the same number.
        if let Some(manager) = self.x11.manager() {
            manager.focused.take_if(|focused| *focused == window.window_id());
        }
        let id = self.x11_window(window).and_then(|known| {
            known.told = None;
            known.id.take()
        });
        if let Some(id) = id {
            self.remove_x11_window(id);
        }
    }

    fn x11_window_wants(&mut self, window: &X11Surface, on: Option<OutputId>, to: impl Fn(&mut WindowState)) {
        let Some(id) = self.x11_window(window).and_then(|known| known.id) else { return };
        // It may believe that it is that already.
        if let Some(known) = self.x11_window(window) {
            known.told = None;
        }
        self.window_wants(id, on, to);
    }

    /// A window that has answered to a press asks for the hand.
    fn x11_window_taken(&mut self, window: &X11Surface, sides: Option<Edges>) {
        let Some(id) = self.laid_x11_window(window) else { return };
        // The X11 request carries no Wayland serial. A key may have gone down while
        // the client waited for the pointer to cross its drag threshold. Prefer the
        // held button or finger, retaining the last press for a pen.
        let serial = self
            .press_on(|client| self.x11.is_server(client))
            .map(|(serial, _)| serial)
            .or_else(|| self.pressed().map(|pressed| pressed.last));
        if let Some((surface, serial)) = self.xdg.surface(id).cloned().zip(serial) {
            self.window_taken(&surface, serial, sides);
        }
    }
}

/// Whether two processes run the same file and have some of the same memory, which they can only read. It has no name by which
/// anybody else could open it, so one program has handed it to both, as Wine's server does to all that run in it.
fn are_served_by_one(one: u32, other: u32) -> bool {
    let file = |process: u32| fs::read_link(format!("/proc/{process}/exe")).ok();
    let handed = |process: u32| -> Option<HashSet<String>> {
        let mut maps = Vec::new();
        fs::File::open(format!("/proc/{process}/maps")).ok()?.take(MAPS).read_to_end(&mut maps).ok()?;
        Some(String::from_utf8_lossy(&maps).lines().filter_map(handed_memory).map(Into::into).collect())
    };
    file(one).is_some_and(|its| file(other) == Some(its))
        && handed(one).zip(handed(other)).is_some_and(|(one, other)| !one.is_disjoint(&other))
}

/// The number of the memory in a line of `/proc/<pid>/maps`, if that is of this kind.
fn handed_memory(line: &str) -> Option<&str> {
    let mut words = line.split_ascii_whitespace().skip(1);
    let (rights, number, name) = (words.next()?, words.nth(2)?, words.next()?);
    (rights == "r--s" && name.starts_with("/memfd:")).then_some(number)
}

/// How wide the shadow is that an app draws around its window: left, top, right and below.
fn shadow(window: &X11Surface) -> [i32; 4] {
    let extents = window.frame_extents();
    // What a client writes there can be anything.
    [extents.left, extents.top, extents.right, extents.bottom].map(|side| side.clamp(0, i16::MAX.into()))
}

/// The place of a window without its shadow.
pub(super) fn without_shadow(window: &X11Surface, mut rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let [left, top, right, below] = shadow(window);
    rect.loc += (left, top).into();
    rect.size.w = (rect.size.w - left - right).max(1);
    rect.size.h = (rect.size.h - top - below).max(1);
    rect
}

/// What is dragged by Smithay itself, which is nothing here.
impl DndGrabHandler for State {}

impl XWaylandShellHandler for State {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.x11.shell
    }

    fn surface_associated(&mut self, _: XwmId, surface: WlSurface, window: X11Surface) {
        self.unmap_x11_window(&window);
        if self.x11_window(&window).is_none_or(|known| !known.is_icon) {
            self.open_x11_window(surface, &window);
        }
    }
}

impl XwmHandler for State {
    fn xwm_state(&mut self, _: XwmId) -> &mut X11Wm {
        #[expect(clippy::panic, reason = "State::in_x11 is around this, and there is nothing to give")]
        self.x11.manager().map(|manager| &mut manager.wm).unwrap_or_else(|| panic!("the window manager is gone"))
    }

    fn dispatch(&mut self, xwm: XwmId, work: impl FnOnce(&mut Self)) {
        if self.x11.manager().is_some_and(|manager| manager.wm.id() == xwm) {
            self.in_x11(work);
        }
        if self.x11_drags() {
            // It can have said what it has.
            self.refresh_pointer();
        }
    }

    fn new_window(&mut self, _: XwmId, window: X11Surface) {
        if let Some(manager) = self.x11.manager().filter(|manager| !manager.asks.is_its(window.window_id())) {
            let known = Window {
                surface: window.clone(),
                id: None,
                asked: false,
                told: None,
                own: None,
                plays_on: None,
                covers: false,
                bar: None,
                answers: false,
                silent: false,
                is_icon: false,
                wants_out: false,
                number: None,
                process: None,
            };
            manager.windows.insert(window.window_id(), known);
            // A mark set before Smithay subscribed to PropertyNotify is in the initial properties only.
            if frame_of(&window).is_some() || is_tray(&window) {
                self.x11_mark_known(&window);
            }
            self.ask_for_x11_process(window.window_id());
        }
    }

    fn allow_selection_access(&mut self, _: XwmId, _: SelectionTarget) -> bool {
        self.may_x11_paste()
    }

    fn send_selection(&mut self, _: XwmId, of: SelectionTarget, name: String, to: OwnedFd) {
        self.write_to_x11(of, name, to);
    }

    fn new_selection(&mut self, _: XwmId, of: SelectionTarget, types: Vec<String>) {
        self.x11_has_copied(of, types);
    }

    fn selection_taken(&mut self, _: XwmId, of: SelectionTarget) {
        self.x11_copies(of);
    }

    fn xdnd_requested(&mut self, _: XwmId, source: XwmDndSource) -> Option<XwmDndSource> {
        self.x11_drag_begins(source);
        None
    }

    fn cleared_selection(&mut self, _: XwmId, of: SelectionTarget) {
        self.x11_has_copied(of, Vec::new());
    }

    fn new_override_redirect_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.new_window(xwm, window);
    }

    fn map_window_request(&mut self, _: XwmId, window: X11Surface) {
        // X11 itself shows the icons again when the tray that had them is gone.
        if let Some(known) = self.x11_window(&window).filter(|known| known.is_icon) {
            known.wants_out = true;
            return;
        }
        self.map_x11_window(&window);
    }

    /// It is there with its surface.
    fn mapped_override_redirect_window(&mut self, _: XwmId, _: X11Surface) {}

    fn unmapped_window(&mut self, _: XwmId, window: X11Surface) {
        self.unmap_x11_window(&window);
        // The next time it opens is another one.
        if let Some(known) = self.x11_window(&window) {
            known.asked = false;
            known.wants_out = false;
        }
    }

    fn destroyed_window(&mut self, _: XwmId, window: X11Surface) {
        self.unmap_x11_window(&window);
        if let Some(manager) = self.x11.manager() {
            manager.windows.remove(&window.window_id());
        }
    }

    /// One that the desktop gives its place hears of that again, and one that has its own gets what it wants to the pixel.
    fn configure_request(
        &mut self,
        _: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        let side = |side: Option<u32>, now: i32| side.map_or(now, |side| side.clamp(1, i16::MAX as u32) as i32);
        let Rectangle { loc, size } = window.last_configure();
        let to = (x.unwrap_or(loc.x), y.unwrap_or(loc.y));
        let rect = Rectangle::new(to.into(), (side(w, size.w), side(h, size.h)).into());
        let Some(id) = self.laid_x11_window(&window) else {
            if let Some(known) = self.x11_window(&window) {
                // GTK 4 names the place it has with every size, which is a wish for none.
                known.asked |= to != (loc.x, loc.y);
            }
            note(Some(window.configure(rect)));
            return self.x11_window_opens_anew(&window);
        };
        let covered = self.x11.screens.covered_by(rect).filter(|_| window.is_decorated());
        let covers = self.x11_window(&window).is_some_and(|known| known.covers);
        let laid =
            self.desktop.layout().window(id).map(|window| (window.standing.takes_focus(), window.state.fullscreen));
        if covers && covered.is_none() {
            // It was fullscreen for its size alone.
            if let Some(known) = self.x11_window(&window) {
                known.covers = false;
            }
            self.x11_window_wants(&window, None, |state| state.fullscreen = false);
        } else if covered.is_some()
            && (covers && covered != self.window_output(id)
                || (x, y, w, h) != (None, None, None, None) && laid == Some((true, false)))
        {
            if let Some(known) = self.x11_window(&window) {
                known.covers = true;
            }
            return self.x11_window_wants(&window, covered, |state| state.fullscreen = true);
        }
        let layout = self.desktop.layout();
        if (x, y, w, h) != (None, None, None, None) && !layout.is_placed(id) && !self.is_in_hand(id) {
            let used = layout.window(id).is_some_and(|window| window.standing.takes_focus());
            let there = without_shadow(&window, rect);
            let (mut own, scale) = self.place_of_x11(&window, there, used);
            if !used {
                self.x11_window_puts_itself(id, &window, (own, there), scale);
            }
            // The place that it asks for is that of its title bar, and the one it was told is its own.
            let bar = self.told_bar(id);
            own.y -= if y.is_some() && to.1 != loc.y { 0. } else { bar };
            own.height += bar;
            let rect = self.place_for_x11(own, used);
            self.apply_for_an_app(Command::SetRect { window: id, rect });
        }
        // Only over the windows of apps in use.
        let used = self.desktop.layout().focus().is_some_and(|used| self.xdg.x11_window(used).is_some());
        if used && matches!(reorder, Some(Reorder::Top)) {
            self.apply_for_an_app(Command::Raise(id));
        }
    }

    fn configure_notify(&mut self, _: XwmId, window: X11Surface, rect: Rectangle<i32, Logical>, _: Option<u32>) {
        if window.is_override_redirect()
            && let Some(id) = self.x11_window(&window).and_then(|known| known.id)
        {
            if self.laid_x11_window(&window).is_none() {
                return self.x11_window_opens_anew(&window);
            }
            self.x11_window_moved(id, &window);
        } else if let Some(surface) = window.wl_surface().filter(|surface| self.is_icon(surface)) {
            let (to, _) = self.place_of_x11(&window, rect, false);
            self.picture_moved(&surface, Point::new(to.x, to.y));
        }
    }

    fn property_notify(&mut self, _: XwmId, window: X11Surface, property: WmWindowProperty) {
        if self.x11.manager().is_some_and(|manager| manager.asks.is_its(window.window_id())) {
            return self.x11_answers(&property);
        }
        if matches!(property, WmWindowProperty::StartupId) {
            // The tray says it once more after each click.
            if is_tray(&window) {
                self.x11_pointer_rests();
            }
            return self.x11_mark_known(&window);
        }
        let Some(id) = self.x11_window(&window).and_then(|known| known.id) else { return };
        match property {
            WmWindowProperty::Title | WmWindowProperty::Class => {
                let info = said_by(&window, Point::default(), false, false).info;
                self.xdg.set_x11_info(id, info);
                if self.desktop.layout().window(id).is_some() {
                    self.identify_window(id);
                }
                if let Some(surface) = self.xdg.surface(id).cloned() {
                    self.window_changed(&surface);
                }
            }
            WmWindowProperty::NormalHints => self.set_x11_limits(id, Manager::limits(&window)),
            WmWindowProperty::FrameExtents => {
                self.set_x11_limits(id, Manager::limits(&window));
                self.set_x11_bar(id, said_by(&window, Point::default(), false, false).barred);
                // What is around the shadow stays where it is in X11.
                if self.laid_x11_window(&window).is_none() {
                    self.x11_window_opens_anew(&window);
                } else if window.is_override_redirect() {
                    self.x11_window_moved(id, &window);
                }
            }
            WmWindowProperty::MotifHints => {
                self.set_x11_bar(id, said_by(&window, Point::default(), false, false).barred)
            }
            WmWindowProperty::TransientFor => {
                let parent = said_by(&window, Point::default(), false, false)
                    .parent
                    .and_then(|parent| self.xdg.of_x11_window(parent));
                self.apply_for_an_app(Command::SetParent { window: id, parent });
            }
            _ => {}
        }
    }

    fn ping_acked(&mut self, _: XwmId, window: X11Surface, _: u32) {
        self.x11_window_answers(window.window_id());
    }

    fn maximize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.maximized = true);
    }

    fn unmaximize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.maximized = false);
    }

    fn fullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        if let Some(known) = self.x11_window(&window) {
            known.covers = false;
        }
        self.x11_window_wants(&window, None, |state| state.fullscreen = true);
    }

    fn unfullscreen_request(&mut self, _: XwmId, window: X11Surface) {
        if let Some(known) = self.x11_window(&window) {
            known.covers = false;
        }
        self.x11_window_wants(&window, None, |state| state.fullscreen = false);
    }

    fn minimize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.minimized = true);
    }

    fn unminimize_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.minimized = false);
    }

    fn above_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.level = state.level.max(Level::Above));
    }

    fn unabove_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.level = Level::Normal);
    }

    fn stick_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.sticky = true);
    }

    fn unstick_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_wants(&window, None, |state| state.sticky = false);
    }

    fn modal_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_is_modal(&window, true);
    }

    fn unmodal_request(&mut self, _: XwmId, window: X11Surface) {
        self.x11_window_is_modal(&window, false);
    }

    fn demands_attention_request(&mut self, _: XwmId, window: X11Surface) {
        if let Some(id) = self.laid_x11_window(&window) {
            self.ask_for_attention(id);
        }
    }

    fn resize_request(&mut self, _: XwmId, window: X11Surface, _: u32, edge: ResizeEdge) {
        use ResizeEdge::{Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
        let sides = Edges {
            left: matches!(edge, Left | TopLeft | BottomLeft),
            right: matches!(edge, Right | TopRight | BottomRight),
            top: matches!(edge, Top | TopLeft | TopRight),
            bottom: matches!(edge, Bottom | BottomLeft | BottomRight),
        };
        self.x11_window_taken(&window, Some(sides));
    }

    fn move_request(&mut self, _: XwmId, window: X11Surface, _: u32) {
        self.x11_window_taken(&window, None);
    }

    /// An app brings a window of its own to the front while it is the one in use.
    fn active_window_request(&mut self, _: XwmId, window: X11Surface, _: u32, _: Option<X11Surface>) {
        let Some(id) = self.laid_x11_window(&window) else { return };
        let (used, own) = (self.desktop.layout().focus(), self.app_of_window(id));
        // A click on its icon in the bar says that the user wants it.
        let is_icons = self.is_what_icon_opens(&window);
        if !is_icons && self.is_waiting(id) {
            return;
        }
        if is_icons || used.is_none_or(|used| self.app_of_window(used) == own) {
            self.apply_for_an_app(Command::ActivateWindow(id));
        } else {
            self.ask_for_attention(id);
        }
    }

    fn randr_primary_output_change(&mut self, _: XwmId, primary: Option<String>) {
        if self.x11.manager().is_some_and(|manager| !manager.screen.has_primary(primary.as_deref())) {
            self.x11_screen_changed();
        }
    }

    fn disconnected(&mut self, _: XwmId) {
        self.lose_x11();
    }
}

impl State {
    fn x11_window_is_modal(&mut self, window: &X11Surface, modal: bool) {
        note(Some(window.set_modal(modal)));
        if let Some(id) = self.laid_x11_window(window) {
            self.apply_for_an_app(Command::SetModal { window: id, modal });
        }
    }

    /// A window that the desktop does not place has gone somewhere in X11.
    fn x11_window_puts_itself(
        &mut self,
        id: WindowId,
        window: &X11Surface,
        own: (Rect, Rectangle<i32, Logical>),
        scale: f64,
    ) {
        if let Some(known) = self.x11_window(window) {
            known.own = Some(own);
        }
        let size = own.1.size;
        self.set_x11_scale(id, scale, (size.w, size.h), (i32::MAX - 1, i32::MAX - 1));
    }

    /// The place on the desktop of a window that has moved itself.
    fn x11_window_moved(&mut self, id: WindowId, window: &X11Surface) {
        let rect = without_shadow(window, window.last_configure());
        let (to, scale) = self.place_of_x11(window, rect, false);
        self.x11_window_puts_itself(id, window, (to, rect), scale);
        let now = self.desktop.layout().window(id).map(|window| window.rect.size());
        if now == Some(to.size()) {
            self.xdg.set_x11_next(id, None);
            self.apply_for_an_app(Command::SetRect { window: id, rect: to });
        } else if let Some(surface) = self.xdg.set_x11_next(id, Some(to)) {
            self.commit_window(&surface);
        }
    }
}

#[cfg(feature = "test-control")]
impl State {
    pub(crate) fn break_x11(&mut self, how: X11Fault) {
        if how == X11Fault::NextRequest {
            self.x11.breaks = true;
            return;
        }
        let id = self.xdg.x11_windows().first().copied();
        let surface = id.and_then(|id| self.xdg.surface(id)).cloned();
        self.in_x11(|state| {
            if how == X11Fault::Hang {
                let answer = state.x11.manager().map(|manager| manager.wm.connection().get_input_focus()?.reply());
                note(answer.map(|answer: Result<_, ReplyError>| answer.map(drop)));
            } else if let Some(surface) = surface {
                #[expect(clippy::panic, reason = "it is planted")]
                with_states(&surface, |_| panic!("planted by a test"));
            }
        });
    }
}
