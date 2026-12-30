//! Windows: `xdg_toplevel` in the layout and the scene. Popups are in [`popup`](self::popup), title bars in `decoration`.
//!
//! The layout decides where a window is and what state it has, and the window hears it with a configure. A window that has
//! no state with a size of its own may take another size by itself, which the layout then hears.

mod bar;
mod decoration;
mod popup;
mod x11;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_layout::{Command, Edges, NewWindow, OutputId, Point, Rect, Size, Standing, WindowId, WindowState};
use dwerg_render::DeviceId;
use smithay::{
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
            shell::server::{
                xdg_surface,
                xdg_toplevel::{self, XdgToplevel},
            },
        },
        wayland_server::{
            DisplayHandle, Resource,
            protocol::{wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{SERIAL_COUNTER, Serial},
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, ShellClient, SurfaceCachedState, ToplevelState, ToplevelStateSet,
            ToplevelSurface, XdgShellHandler, XdgShellState, XdgShellSurfaceUserData, XdgToplevelSurfaceData,
            dialog::{ToplevelDialogHint, XdgDialogHandler, XdgDialogState},
        },
    },
};

use crate::{
    State, TimerId,
    shell_process::hang::xdg_shell,
    surface::{geometry, limits_of, of_x11},
    wm::{asked::Opens, rules::Video},
    x11::Said,
};

/// What a window is for its app.
enum Toplevel {
    Xdg(ToplevelSurface),
    X11(X11Window),
}

/// A window of X11, without a handle to it.
struct X11Window {
    surface: WlSurface,
    /// Its number in X11.
    number: u32,
    said: Said,
    turns: Option<x11::Turns>,
    given: Option<x11::Given>,
    /// Where it has gone and with which size, until its picture has that.
    next: Option<Rect>,
}

/// How large an X11 window can be, and how wide the shadow is that it draws around itself: left, top, right and below.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Limits {
    pub min: (i32, i32),
    pub max: (i32, i32),
    pub shadow: [i32; 4],
}

impl Toplevel {
    fn wl_surface(&self) -> &WlSurface {
        match self {
            Self::Xdg(toplevel) => toplevel.wl_surface(),
            Self::X11(window) => &window.surface,
        }
    }

    fn xdg(&self) -> Option<&ToplevelSurface> {
        if let Self::Xdg(toplevel) = self { Some(toplevel) } else { None }
    }

    fn x11(&self) -> Option<&X11Window> {
        if let Self::X11(window) = self { Some(window) } else { None }
    }
}

struct Entry {
    toplevel: Toplevel,
    /// It had a picture, so the layout knows it.
    mapped: bool,
    /// What it asked to be, and the output it asked for, before the layout knew it.
    wanted: (WindowState, Option<OutputId>),
    /// The size it was asked to take last, or has when it may choose its own.
    size: Size,
    /// Its app wants a title bar over it.
    wants_bar: bool,
    /// The height of the title bar over the size it was asked to take last, or 0.
    bar: f64,
    /// The picture it has is for one with a title bar.
    barred: bool,
    switch: Option<bar::Switch>,
    /// The configure that asked for that size, until the window has answered it.
    resize: Option<Serial>,
    /// It opened with the size of a state, so the size it wants without one is not known.
    sizeless: bool,
    /// It is a game's and as large as its output, so it counts as fullscreen and hears nothing of that.
    borderless: bool,
    /// It has had its first picture, and the user's rules have counted.
    ruled: bool,
    /// The sides that a rule gives it, unless its first configure said other ones.
    told: [Option<f64>; 2],
    /// What it has by its title, when that is a video's.
    video: Option<Video>,
    /// Configures so far.
    configures: u64,
    sight: Sight,
}

/// Whether somebody sees a window.
#[derive(Default)]
enum Sight {
    #[default]
    Seen,
    /// Not since a moment ago.
    Hidden(TimerId),
    /// Not for a while, and it knows.
    Suspended,
}

/// How long a window is out of sight until it hears that. GNOME's time.
const SUSPENDS: Duration = Duration::from_secs(3);

/// All windows.
pub struct Xdg {
    state: XdgShellState,
    windows: BTreeMap<WindowId, Entry>,
    last: u32,
    popups: Vec<popup::Popup>,
    leaving: Vec<popup::Leaving>,
    decorations: decoration::Decorations,
    _dialogs: XdgDialogState,
    #[cfg(feature = "test-control")]
    wishes: BTreeMap<String, Wish>,
    /// The windows that come and go at once, since they are where they want to be.
    still: BTreeSet<WindowId>,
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
    fn add(&mut self, toplevel: Toplevel, state: WindowState) -> Option<WindowId> {
        self.last += 1;
        let id = WindowId::new(self.last)?;
        let entry = Entry {
            toplevel,
            mapped: false,
            wanted: (state, None),
            size: Size::default(),
            wants_bar: false,
            bar: 0.,
            barred: false,
            switch: None,
            resize: None,
            sizeless: false,
            borderless: false,
            ruled: false,
            told: [None; 2],
            video: None,
            configures: 0,
            sight: Sight::default(),
        };
        self.windows.insert(id, entry);
        Some(id)
    }

    /// All windows, and whether each is seen, or was a moment ago. One that waits for its first picture counts, and one that
    /// its app has put away does not.
    pub(crate) fn in_use(&self) -> Vec<(WindowId, bool)> {
        let is_used = |entry: &Entry| match entry.mapped {
            true => !matches!(entry.sight, Sight::Suspended),
            false => !entry.ruled,
        };
        self.windows.iter().map(|(id, entry)| (*id, is_used(entry))).collect()
    }

    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            state: xdg_shell(display),
            windows: BTreeMap::new(),
            last: 0,
            popups: Vec::new(),
            leaving: Vec::new(),
            decorations: decoration::Decorations::new(display),
            _dialogs: XdgDialogState::new::<State>(display),
            #[cfg(feature = "test-control")]
            wishes: BTreeMap::new(),
            still: BTreeSet::new(),
        }
    }

    /// The numbers up to this one are those of windows before.
    pub(crate) fn count_from(&mut self, last: WindowId) {
        self.last = self.last.max(last.raw());
    }

    /// Whether a window has had its first commit.
    pub(crate) fn has_begun(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|entry| {
            entry.mapped || entry.toplevel.xdg().is_none_or(ToplevelSurface::is_initial_configure_sent)
        })
    }

    /// The surface of a window.
    pub fn surface(&self, window: WindowId) -> Option<&WlSurface> {
        self.windows.get(&window).map(|entry| entry.toplevel.wl_surface())
    }

    /// The window of a surface.
    pub fn window(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows.iter().find(|(_, entry)| entry.toplevel.wl_surface() == surface).map(|(id, _)| *id)
    }

    /// The window of a toplevel.
    pub(crate) fn of_toplevel(&self, toplevel: &XdgToplevel) -> Option<WindowId> {
        self.window(self.state.get_toplevel(toplevel)?.wl_surface())
    }

    /// What a window has as a video.
    pub(crate) fn video(&self, window: WindowId) -> Option<Video> {
        self.windows.get(&window)?.video
    }

    /// See [`Xdg::video`].
    pub(crate) fn set_video(&mut self, window: WindowId, video: Option<Video>) {
        self.windows.entry(window).and_modify(|entry| entry.video = video);
    }

    /// All windows that are videos.
    pub(crate) fn videos(&self) -> Vec<(WindowId, Video)> {
        self.windows.iter().filter_map(|(id, entry)| Some((*id, entry.video?))).collect()
    }

    /// Whether the user's rules have counted for a window.
    pub(crate) fn is_ruled(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|entry| entry.ruled)
    }

    /// Gives a new window the sides that a rule has for it. An app that was asked for one and took another has chosen.
    pub(crate) fn size_by_rule(&mut self, new: &mut NewWindow, sides: [Option<f64>; 2]) {
        let Some(entry) = self.windows.get_mut(&new.id) else { return };
        let is_new = |at: usize| sides[at].filter(|_| new.size == Size::default() || entry.told[at] != sides[at]);
        new.size = Size::new(is_new(0).unwrap_or(new.size.width), is_new(1).unwrap_or(new.size.height));
        new.sized = sides != [None; 2];
        entry.told = sides;
    }

    /// The object that its app answers with.
    pub(crate) fn client(&self, window: WindowId) -> Option<ShellClient> {
        self.windows.get(&window)?.toplevel.xdg().map(ToplevelSurface::client)
    }

    pub(crate) fn with_app_id<T>(&self, window: WindowId, read: impl FnOnce(&str) -> T) -> T {
        let Some(entry) = self.windows.get(&window) else { return read("") };
        match &entry.toplevel {
            Toplevel::X11(window) => read(&window.said.info.app_id),
            Toplevel::Xdg(toplevel) => with_states(toplevel.wl_surface(), |states| {
                let data = states.data_map.get::<XdgToplevelSurfaceData>().and_then(|data| data.lock().ok());
                read(data.as_ref().and_then(|data| data.app_id.as_deref()).unwrap_or_default())
            }),
        }
    }

    /// What a window says of itself.
    pub fn info(&self, window: WindowId) -> WindowInfo {
        let Some(entry) = self.windows.get(&window) else { return WindowInfo::default() };
        let surface = match &entry.toplevel {
            Toplevel::Xdg(toplevel) => toplevel.wl_surface(),
            Toplevel::X11(window) => return window.said.info.clone(),
        };
        with_states(surface, |states| {
            let data = states.data_map.get::<XdgToplevelSurfaceData>().and_then(|data| data.lock().ok());
            data.map(|data| WindowInfo {
                app_id: data.app_id.clone().unwrap_or_default(),
                title: data.title.clone().unwrap_or_default(),
            })
            .unwrap_or_default()
        })
    }

    /// Whether the size that a window wants without a state is not known.
    pub(crate) fn is_sizeless(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|entry| entry.sizeless)
    }

    /// Whether a window is a game that is as large as its output without having asked for that.
    pub(crate) fn is_borderless(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|entry| entry.borderless)
    }

    /// Whether a window was asked for a size and no picture of that is seen yet.
    pub(crate) fn owes_size(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|entry| entry.resize.is_some())
    }

    /// Whether the commit that a window is about to make is the answer to the last size it was asked for.
    pub(crate) fn answers(&self, window: WindowId) -> bool {
        let Some((entry, asked)) = self.windows.get(&window).and_then(|entry| Some((entry, entry.resize?))) else {
            return false;
        };
        if let Some(window) = entry.toplevel.x11() {
            return window.commits_size();
        }
        with_states(entry.toplevel.wl_surface(), |states| {
            let data = states.data_map.get::<XdgToplevelSurfaceData>().and_then(|data| data.lock().ok());
            data.and_then(|data| Some(data.last_acked.as_ref()?.serial.is_no_older_than(&asked))).unwrap_or(false)
        })
    }

    /// What a window had been told that it is when it drew what is seen of it.
    pub(crate) fn drawn_as<T: Default>(&self, window: WindowId, look: impl FnOnce(&ToplevelStateSet) -> T) -> T {
        let toplevel = self.windows.get(&window).and_then(|entry| entry.toplevel.xdg());
        let states = |state: Option<&ToplevelState>| state.map(|state| look(&state.states));
        toplevel.and_then(|toplevel| toplevel.with_committed_state(states)).unwrap_or_default()
    }

    /// Whether a window comes and goes at once.
    pub(crate) fn is_still(&self, window: WindowId) -> bool {
        self.still.contains(&window)
    }

    /// Asks a window to close.
    pub fn close(&self, window: WindowId) {
        if let Some(toplevel) = self.windows.get(&window).and_then(|entry| entry.toplevel.xdg()) {
            toplevel.send_close();
        }
    }
}

fn whole(size: Size) -> (i32, i32) {
    (size.width.round() as i32, size.height.round() as i32)
}

/// What a window hears beside its own state.
struct Told {
    /// The sides that touch something.
    tiled: Edges,
    active: bool,
    /// The user pulls a border of it.
    pulled: bool,
    size: Size,
    /// The height of the title bar in that.
    bar: f64,
}

impl Entry {
    /// Tells a window its state, its size and what there is room for, when something of that is news.
    fn configure(&mut self, state: &WindowState, told: Told, bounds: Size) {
        let Told { tiled, active, pulled, size, bar } = told;
        let flags = [
            (xdg_toplevel::State::Resizing, pulled),
            (xdg_toplevel::State::Activated, active),
            (xdg_toplevel::State::Maximized, state.maximized),
            (xdg_toplevel::State::Fullscreen, state.fullscreen && !self.borderless),
            (xdg_toplevel::State::TiledLeft, tiled.left),
            (xdg_toplevel::State::TiledRight, tiled.right),
            (xdg_toplevel::State::TiledTop, tiled.top),
            (xdg_toplevel::State::TiledBottom, tiled.bottom),
            (xdg_toplevel::State::Suspended, matches!(self.sight, Sight::Suspended)),
        ];
        let resized = whole(size) != whole(self.size) || bar != self.bar;
        self.bar = bar;
        let Toplevel::Xdg(toplevel) = &self.toplevel else {
            // Its points can be smaller than those of the desktop.
            let resized = resized || size != self.size;
            if resized {
                (self.size, self.resize) = (size, Some(SERIAL_COUNTER.next_serial()));
            }
            return;
        };
        toplevel.with_pending_state(|pending| {
            for (flag, on) in flags {
                if on {
                    pending.states.set(flag)
                } else {
                    pending.states.unset(flag)
                };
            }
            pending.bounds = Some(whole(bar::without(bounds, bar)).into());
        });
        if resized || toplevel.has_pending_changes() {
            self.send(resized.then_some(size));
        }
    }

    /// Sends what is pending, whether or not it is news. `size` when it asks for another one.
    fn send(&mut self, size: Option<Size>) {
        self.size = size.unwrap_or(self.size);
        let Toplevel::Xdg(toplevel) = &self.toplevel else { return };
        toplevel.with_pending_state(|pending| pending.size = Some(whole(self.inner(self.size)).into()));
        let serial = toplevel.send_configure();
        self.configures += 1;
        if size.is_some() {
            self.resize = Some(serial);
        }
    }

    /// Whether the picture that was committed last is the answer to the last size it was asked for.
    fn has_answered(&self) -> bool {
        let toplevel = match &self.toplevel {
            Toplevel::Xdg(toplevel) => toplevel,
            // Every other picture is one from before, also when nothing was asked: the app can have resized itself twice.
            Toplevel::X11(window) => return window.given.is_none() || window.has_size(),
        };
        let answered = toplevel.with_cached_state(|state| state.last_acked.as_ref().map(|acked| acked.serial));
        self.resize.is_none_or(|asked| answered.is_some_and(|answered| answered.is_no_older_than(&asked)))
    }
}

/// The smallest and the largest size a window takes. A side without a limit is 0 in the protocol.
fn limits(root: &WlSurface) -> (Size, Option<Size>) {
    let (min, max) = of_x11(root).map(limits_of).unwrap_or_else(|| {
        let SurfaceCachedState { min_size, max_size, .. } =
            with_states(root, |states| *states.cached_state.get::<SurfaceCachedState>().current());
        let side = |size: smithay::utils::Size<i32, _>| (f64::from(size.w), f64::from(size.h));
        (side(min_size), side(max_size))
    });
    let most = |side: f64| if side > 0. { side } else { f64::INFINITY };
    let max = (max.0 > 0. || max.1 > 0.).then(|| Size::new(most(max.0), most(max.1)));
    (Size::new(min.0, min.1), max)
}

impl State {
    /// Says what the next window of an app asks for.
    #[cfg(feature = "test-control")]
    pub fn wish(&mut self, app_id: String, wish: Wish) {
        self.xdg.wishes.insert(app_id, wish);
    }

    /// Moves the upper left corner of a window or a layer surface, known by its client and by the number of its surface there.
    #[cfg(feature = "test-control")]
    pub fn put_window(&mut self, client: &crate::access::Kind, surface: u32, at: Point) {
        let is_it = |root: &WlSurface| {
            root.id().protocol_id() == surface
                && root.client().is_some_and(|of| {
                    of.get_data::<crate::state::ClientState>().is_some_and(|data| data.kind == *client)
                })
        };
        let found = self.xdg.windows.iter().find(|(_, entry)| is_it(entry.toplevel.wl_surface()));
        let Some(window) = found.map(|(id, _)| *id) else { return self.put_layer(at, is_it) };
        if let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) {
            self.apply(Command::SetRect { window, rect: Rect::new(at.x, at.y, rect.width, rect.height) });
        }
    }

    /// Handles a commit in the tree of a window.
    pub(crate) fn commit_window(&mut self, root: &WlSurface) {
        let Some(id) = self.xdg.window(root) else { return };
        self.fit_x11_window(id);
        let (own, (min_size, max_size)) = (geometry(root), limits(root));
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        entry.note_bar();
        if max_size.is_some_and(|max| max.width < min_size.width || max.height < min_size.height) {
            let error = xdg_toplevel::Error::InvalidSize;
            if let Some(toplevel) = entry.toplevel.xdg() {
                toplevel.xdg_toplevel().post_error(error, "the smallest size is over the largest");
            }
            return;
        }
        let Some(own) = own else {
            if std::mem::take(&mut entry.mapped) {
                entry.wanted = Default::default();
                self.unmap_window(id, root);
            } else if entry.toplevel.xdg().is_some_and(|toplevel| !toplevel.is_initial_configure_sent()) {
                self.configure_unmapped(id);
            }
            return;
        };
        if !entry.mapped {
            entry.mapped = true;
            self.map_window(id, own.size());
            self.needs_changed();
        } else {
            let is_old = entry.toplevel.x11().is_some() && !entry.has_answered();
            if !is_old {
                self.fit_borderless(id, own.size());
            }
            let Some(geometry) = self.window_geometry(id) else { return };
            let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
            let answered = entry.has_answered();
            let chooses = !self.desktop.layout().is_placed(id) && self.pulled_size(id).is_none();
            if answered {
                self.size_seen(id, root, geometry.size());
            }
            let (now, picture) = (self.moment(), (!answered).then(|| geometry.size()));
            self.desktop.still_stretched(&mut self.scene, id, picture, now);
            let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
            if answered {
                entry.resize = None;
                entry.size = if chooses { geometry.size() } else { entry.size };
            }
            let bar = self.bar_height(id);
            let (min_size, max_size) = (bar::with(min_size, bar), max_size.map(|size| bar::with(size, bar)));
            let limits = self.desktop.layout().window(id).map(|window| (window.min_size, window.max_size));
            if limits != Some((min_size, max_size)) {
                self.apply(Command::SetLimits { window: id, min_size, max_size });
            }
            if answered && chooses {
                self.took_size(id, geometry.size());
            }
            self.fit_videos();
        }
        self.lay_window_tree(id, root);
    }

    /// Has the surfaces of a window lie under its title bar.
    fn lay_window_tree(&mut self, id: WindowId, root: &WlSurface) {
        if let Some(geometry) = self.window_geometry(id) {
            self.move_tree(root, Point::new(-geometry.x, -geometry.y));
        }
    }

    /// A window that may choose its size has done so. The first one after a state that it opened with lies where a new
    /// window would, which is around the same middle.
    fn took_size(&mut self, id: WindowId, size: Size) {
        let opens = self.xdg.windows.get_mut(&id).is_some_and(|entry| std::mem::take(&mut entry.sizeless));
        if opens && self.window_fits_hand(id, size) {
            return;
        }
        let layout = self.desktop.layout();
        let area = self.window_output(id).and_then(|output| layout.work_area(output)).filter(|_| opens);
        let Some((area, window)) = area.zip(layout.window(id)) else { return self.answered_late(id, size) };
        let rect = window.rect.centered(size);
        let rect = Rect { x: rect.x.round(), y: rect.y.round(), ..rect }.moved_into(area);
        self.apply(Command::SetRect { window: id, rect });
    }

    /// Whether a window of this size is a game that fills its output, as most do whose mode is called borderless.
    fn is_borderless(&self, id: WindowId, on: Option<OutputId>, size: Size) -> bool {
        let fills = on.and_then(|on| self.outputs.rect(on)).is_some_and(|rect| rect.size() == size);
        fills && self.xdg.surface(id).is_some_and(|root| self.is_game(root))
    }

    /// A window that has no state with a size of its own may be that of a borderless game now, or no longer.
    fn fit_borderless(&mut self, id: WindowId, size: Size) {
        let was = self.xdg.windows.get(&id).is_some_and(|entry| entry.borderless);
        let Some(state) = self.desktop.layout().window(id).map(|window| window.state) else { return };
        if !was && (state.fullscreen || self.desktop.layout().is_placed(id)) {
            return;
        }
        let is = self.is_borderless(id, self.window_output(id), size);
        if let Some(entry) = self.xdg.windows.get_mut(&id).filter(|_| was != is) {
            entry.borderless = is;
            self.apply(Command::SetState { window: id, state: WindowState { fullscreen: is, ..state } });
        }
    }

    /// `own` is the size without a title bar.
    fn map_window(&mut self, id: WindowId, own: Size) {
        let (own, owes) = self.opening_size(id, own);
        let bar = self.bar_height(id);
        let mut size = Size::new(own.width, own.height + bar);
        let Some(mut new) = self.new_window(id, size) else { return };
        let before = self.window_before(id, &new);
        self.is_offered_no_more(id);
        let borderless = !new.state.fullscreen && !new.state.maximized && self.is_borderless(id, new.output, own);
        if borderless {
            (size, new.size) = (own, own);
        }
        new.state.fullscreen |= borderless;
        let allowed = new.focus && new.standing.takes_focus();
        let token = self.token_of_opening(id);
        let opens = self.may_open_in_front(&new, token.as_ref());
        let is_called = token.is_some() && matches!(opens, Opens::InFront | Opens::Follow);
        // The layout gives it no focus on a workspace that nobody sees, and so it asks for attention.
        let opens = match new.workspace {
            _ if self.opens_in_hand(id) => Opens::InFront,
            Some(on) if opens == Opens::Follow && self.is_out_of_sight(on) => Opens::Follow,
            _ if opens == Opens::Follow => Opens::InFront,
            Some(on) if self.is_out_of_sight(on) => Opens::Behind,
            _ => opens,
        };
        // One of the last session has its turn among the others of that.
        new.focus &= opens == Opens::InFront || before.is_some();
        // A dialog is seen on its window, if that is.
        let is_seen = |parent| self.xdg.surface(parent).is_some_and(|root| !self.shown_on(root).is_empty());
        let asks = before.is_none() && allowed && opens == Opens::Behind && !new.parent.is_some_and(is_seen);
        // What its first configure said. One that is maximized for its own size has one to go back to, and so has one that
        // a rule gives a size.
        let told = NewWindow { size: Size::default(), ..new.clone() };
        let is_open =
            self.xdg.windows.get(&id).is_some_and(|entry| entry.told.contains(&None) && entry.toplevel.xdg().is_some());
        let sizeless = !borderless && before.is_none() && is_open && self.desktop.layout().first_size(&told).is_some();
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        (entry.size, entry.sizeless, entry.borderless) = (size, sizeless, borderless);
        entry.resize = owes.then(|| SERIAL_COUNTER.next_serial());
        entry.bar = if borderless { 0. } else { bar };
        entry.ruled = true;
        #[cfg(feature = "test-control")]
        if self.xdg.wishes.remove(&self.xdg.info(id).app_id).is_some() {
            self.xdg.still.insert(id);
        }
        // Its app has chosen where it is.
        if new.place.is_some() || self.xdg.x11_window(id).is_some() && !new.standing.takes_focus() {
            self.xdg.still.insert(id);
        }
        self.identify_window(id);
        if let Some(awaited) = before {
            // The app of an X11 window was not asked for a size yet, and is as soon as this one has its place.
            if self.xdg.x11_window(id).is_some()
                && let Some((_, own)) = self.as_before(awaited, &new)
            {
                new.size = own;
            }
            self.apply(Command::ReturnWindow { awaited, window: new });
            self.is_back(awaited);
        } else {
            self.apply(Command::AddWindow(new));
        }
        // Activate the requested window directly. Visiting its workspace first would
        // briefly give input and the selection to an unrelated window.
        if opens == Opens::Follow || before.is_some() && is_called {
            self.apply(Command::ActivateWindow(id));
        }
        self.window_opens(id);
        self.give_memory_back_soon();
        self.tow_opened(id);
        match opens {
            Opens::Later(by) if allowed && before.is_none() => self.waits_for_front(id, by),
            _ if asks => self.ask_for_attention(id),
            _ => {}
        }
    }

    /// What the layout is told of a window that opens.
    fn new_window(&mut self, id: WindowId, size: Size) -> Option<NewWindow> {
        let entry = self.xdg.windows.get(&id)?;
        // It is moved with what its app gives, so no state and no rule says where it opens.
        let in_hand = self.corner_in_hand(id);
        let (state, output) = if in_hand.is_some() { Default::default() } else { entry.wanted };
        let said = entry.toplevel.x11().map(|window| window.said.clone());
        let place = said.as_ref().and_then(|said| {
            let own = Rect::new(said.place?.x, said.place?.y, size.width, size.height);
            let rect = self.place_for_x11(own, said.standing.takes_focus());
            Some(Point::new(rect.x, rect.y))
        });
        let place = place.or(in_hand);
        let parent = match (&said, &entry.toplevel) {
            (Some(said), _) => said.parent.and_then(|parent| self.xdg.of_x11_window(parent)),
            (_, toplevel) => {
                toplevel.xdg().and_then(ToplevelSurface::parent).and_then(|parent| self.xdg.window(&parent))
            }
        };
        let standing = said.as_ref().map_or(Standing::Listed, |said| said.standing);
        // A dialog adds nothing to a list that has its window. Many a toolkit keeps all of them out by itself.
        let is_listed = |parent| self.desktop.layout().window(parent).is_some_and(|window| window.standing.is_listed());
        let standing = match standing {
            Standing::Unlisted if parent.is_some_and(is_listed) => Standing::Listed,
            standing => standing,
        };
        let (min_size, max_size) = limits(entry.toplevel.wl_surface());
        let bar = self.bar_for(entry, &state);
        let (min_size, max_size) = (bar::with(min_size, bar), max_size.map(|size| bar::with(size, bar)));
        let mut new = NewWindow {
            id,
            output: output.or_else(|| self.output_at(place?)).or_else(|| self.output_in_use()),
            workspace: None,
            place,
            parent,
            size,
            sized: false,
            min_size,
            max_size,
            state,
            focus: said.as_ref().is_none_or(|said| said.focus),
            standing,
            floats: None,
            modal: said.as_ref().map_or_else(|| entry.toplevel.xdg().is_some_and(is_modal), |said| said.modal),
        };
        if in_hand.is_none() {
            // A saved position selects the output. It does not opt a resizable main window out of tiling.
            let main = said.filter(|said| {
                said.main
                    && !state.fullscreen
                    && max_size.is_none_or(|max| max.width > min_size.width && max.height > min_size.height)
                    && !self.is_game(entry.toplevel.wl_surface())
            });
            let saved = main.as_ref().and_then(|_| new.place.take());
            self.rule_window(&mut new);
            self.place_by_name(&mut new);
            if let Some(main) = main {
                let tiled = self.desktop.layout().opens_tiled(&new);
                let requested = new.size;
                // A drag out of a tile restores this size, even if the client never gave a position.
                // Keep explicit floating placements and each dimension specified by a rule.
                if (tiled || main.hinted)
                    && let Some(area) = new.output.and_then(|output| self.desktop.layout().work_area(output))
                {
                    let [width, height] = self.xdg.windows[&id].told;
                    if width.is_none() {
                        new.size.width = new.size.width.min(area.width.max(min_size.width));
                    }
                    if height.is_none() {
                        new.size.height = new.size.height.min(area.height.max(min_size.height));
                    }
                }
                if !tiled && new.size == requested {
                    new.place = saved;
                }
            }
        }
        #[cfg(feature = "test-control")]
        if let Some(wish) = self.xdg.wishes.get(&self.xdg.info(id).app_id) {
            (new.place, new.focus) = (wish.place, wish.focus);
            new.standing = match (wish.listed, wish.focus) {
                (true, _) => Standing::Listed,
                (_, true) => Standing::Unlisted,
                _ => Standing::Drawn,
            };
            new.state.level = wish.level;
        }
        Some(new)
    }

    /// Lays the surfaces of a window into its node, which is a new one. What hung from the old one went with it.
    pub(crate) fn show_window(&mut self, id: WindowId) {
        let (Some(root), Some(inside)) = (self.xdg.surface(id).cloned(), self.window_inside(id)) else { return };
        self.dismiss_popups_of(&root);
        self.drop_tree(&root);
        let Some(content) = self.frame_of(id, inside) else { return };
        self.show_tree(&root, content);
        self.lay_window_tree(id, &root);
        self.frame_window(id);
    }

    /// A `wl_surface` is gone. When it goes before the window or the popup on it, that ends its client, and the rest of the
    /// client's objects follow. An error of the surface itself cannot be sent any more, and that of the object between the
    /// two says the same.
    pub(crate) fn window_surface_lost(&self, root: &WlSurface) {
        let window = self.xdg.window(root).and_then(|id| self.xdg.windows.get(&id));
        let role = match self.xdg.popup_of(root) {
            Some(popup) => popup.xdg_popup().data::<XdgShellSurfaceUserData>(),
            None => window.and_then(|entry| entry.toplevel.xdg()?.xdg_toplevel().data::<XdgShellSurfaceUserData>()),
        };
        if let Some(role) = role {
            role.xdg_surface().post_error(xdg_surface::Error::DefunctRoleObject, "its wl_surface was destroyed first");
        }
    }

    /// The first pixel of a window is seen, or none any more.
    pub(crate) fn window_in_sight(&mut self, root: &WlSurface, seen: bool) {
        let Some(id) = self.xdg.window(root) else { return };
        let sight =
            if seen { Sight::Seen } else { Sight::Hidden(self.after(SUSPENDS, move |state| state.suspend(id))) };
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        match std::mem::replace(&mut entry.sight, sight) {
            Sight::Seen => {}
            Sight::Hidden(timer) => self.cancel(timer),
            Sight::Suspended => self.window_placed(id),
        }
        self.needs_changed();
    }

    fn suspend(&mut self, id: WindowId) {
        if let Some(entry) = self.xdg.windows.get_mut(&id) {
            entry.sight = Sight::Suspended;
            self.window_placed(id);
            self.needs_changed();
        }
    }

    fn unmap_window(&mut self, id: WindowId, root: &WlSurface) {
        self.window_goes(id, root);
        let now = self.now();
        if self.fifo.note_shown(root, true, now) {
            self.window_in_sight(root, true);
        }
        self.let_go_of(id);
        self.tool_window_unmapped(root);
        self.dismiss_popups_of(root);
        self.leave_window(id);
        self.window_closes(id, root);
        self.drop_tree(root);
        crate::surface::finish_frames(root, now.since_start());
        self.forget_frame(id);
        self.needs_changed();
        self.apply(Command::RemoveWindow(id));
        self.private.forget(id);
    }

    /// The first configure of a window, or another one for what it asked for before its first picture.
    fn configure_unmapped(&mut self, id: WindowId) {
        let Some(mut new) = self.new_window(id, Size::default()) else { return };
        let before = self.window_before(id, &new).and_then(|awaited| self.as_before(awaited, &new));
        self.tell_restored(id, before.is_some());
        let size = if let Some((window, _)) = before {
            (new.state, new.output) = (window.state, self.output_with(window.workspace));
            Some(window.rect.size())
        } else {
            self.desktop.layout().first_size(&new)
        };
        let bounds = self.bounds(new.output, new.state.fullscreen);
        let bar = self.xdg.windows.get(&id).map_or(0., |entry| self.bar_for(entry, &new.state));
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        if size.is_some() {
            entry.told = [None; 2];
        }
        let size = size.unwrap_or(new.size);
        let root = entry.toplevel.wl_surface().clone();
        entry.configure(&new.state, Told { tiled: Edges::default(), active: false, pulled: false, size, bar }, bounds);
        self.scale_for(&root);
    }

    /// The same for one that has heard of a first configure, when that is not right any more.
    pub(crate) fn configure_again(&mut self, id: WindowId) {
        let entry = self.xdg.windows.get(&id);
        if entry.and_then(|entry| entry.toplevel.xdg()).is_some_and(ToplevelSurface::is_initial_configure_sent) {
            self.configure_unmapped(id);
        }
    }

    /// What a window can cover on an output, on the desktop.
    fn room(&self, output: OutputId, fullscreen: bool) -> Option<Rect> {
        if fullscreen { self.outputs.rect(output) } else { self.desktop.layout().work_area(output) }
    }

    /// The size of that, or 0 by 0 when it is not known, as the protocol has it.
    fn bounds(&self, output: Option<OutputId>, fullscreen: bool) -> Size {
        output.and_then(|output| self.room(output, fullscreen)).map(Rect::size).unwrap_or_default()
    }

    /// The output a window belongs to.
    pub(crate) fn window_output(&self, id: WindowId) -> Option<OutputId> {
        self.output_with(self.desktop.layout().window(id)?.workspace)
    }

    /// The GPU of that output, or the one that is always open.
    pub(crate) fn window_gpu(&self, id: WindowId) -> DeviceId {
        let info = self.window_output(id).and_then(|output| self.outputs.info(output));
        let open = self.backend.devices();
        info.map(|info| info.device)
            .filter(|device| open.contains(device))
            .or(open.first().copied())
            .unwrap_or(DeviceId(0))
    }

    /// Tells a window what the layout made of it. Called for each window that changed, while the changes are gone through,
    /// so it does nothing to the layout itself.
    pub(crate) fn window_placed(&mut self, id: WindowId) {
        let output = self.window_output(id);
        let layout = self.desktop.layout();
        let Some(window) = layout.window(id).cloned() else { return };
        let active = layout.focus() == Some(id);
        let (bounds, tiled) = (self.bounds(output, window.state.fullscreen), layout.tiled(id));
        let Some(entry) = self.xdg.windows.get(&id).filter(|entry| entry.mapped) else { return };
        let (root, bar) = (entry.toplevel.wl_surface().clone(), self.bar_for(entry, &window.state));
        let moved = self.is_tree_elsewhere(&root);
        let left = if moved { self.tree_enters(&root) } else { None };
        let placed = self.desktop.layout().is_placed(id);
        let pulled = self.pulled_size(id);
        if let Some(entry) = self.xdg.windows.get_mut(&id) {
            let size = pulled.unwrap_or(window.rect.size());
            let size = if entry.sizeless && !placed { Size::default() } else { size };
            entry.configure(&window.state, Told { tiled, active, pulled: pulled.is_some(), size, bar }, bounds);
            if let Some(number) = entry.toplevel.x11().map(|window| window.number) {
                let Size { width, height } = entry.inner(size);
                let rect = Rect { y: window.rect.y + bar, width, height, ..window.rect };
                self.x11_window_placed(number, rect, bar, window.state, active);
            }
        }
        if moved {
            self.tree_leaves(&root, left.as_ref());
            self.popups_on_output(&root);
        }
        self.tree_shrinks(&root, self.desktop.beyond(id));
        self.place_popups_again(&root);
        self.frame_window(id);
    }

    /// Tells every window what the layout made of it: which one is active, and where they are.
    pub(crate) fn windows_placed(&mut self) {
        let mapped = self.xdg.windows.iter().filter(|(_, entry)| entry.mapped).map(|(id, _)| *id);
        for id in mapped.collect::<Vec<_>>() {
            self.window_placed(id);
        }
    }

    /// A window asks to be something else. It gets a configure in any case, as the protocol says.
    pub(crate) fn window_wants(&mut self, id: WindowId, output: Option<OutputId>, to: impl Fn(&mut WindowState)) {
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        let before = entry.configures;
        if entry.mapped {
            let Some(mut state) = self.desktop.layout().window(id).map(|window| window.state) else { return };
            let before = state;
            // Fullscreen is not what it asked for so far, and it stays so when it asks for neither that nor another size.
            let borderless = std::mem::take(&mut entry.borderless);
            state.fullscreen &= !borderless;
            to(&mut state);
            entry.borderless = borderless && !state.fullscreen && !state.maximized;
            state.fullscreen |= entry.borderless;
            if state != before {
                self.window_leaves_hand(id);
            }
            let layout = self.desktop.layout();
            let workspace =
                output.filter(|_| output != self.window_output(id)).and_then(|o| layout.active_workspace(o));
            if let Some(workspace) = workspace {
                self.apply(Command::MoveToWorkspace { window: id, workspace });
            }
            self.apply(Command::SetState { window: id, state });
            self.window_placed(id);
        } else {
            to(&mut entry.wanted.0);
            entry.wanted.1 = output.or(entry.wanted.1);
            if entry.toplevel.xdg().is_none_or(|toplevel| !toplevel.is_initial_configure_sent()) {
                return;
            }
            self.configure_unmapped(id);
        }
        if let Some(entry) = self.xdg.windows.get_mut(&id).filter(|entry| entry.configures == before) {
            entry.send(None);
        }
    }
}

impl State {
    /// The same for an xdg window, which may not be one yet.
    fn toplevel_wants(&mut self, toplevel: &ToplevelSurface, output: Option<OutputId>, to: impl Fn(&mut WindowState)) {
        if let Some(id) = self.xdg.window(toplevel.wl_surface()) {
            self.window_wants(id, output, to);
        }
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg.state
    }

    fn new_client(&mut self, client: ShellClient) {
        self.client_can_answer(client);
    }

    fn client_pong(&mut self, client: ShellClient) {
        self.client_answers(&client);
        self.app_answers(&client);
    }

    fn new_toplevel(&mut self, toplevel: ToplevelSurface) {
        let asked = decoration::has_asked(toplevel.wl_surface());
        let id = self.xdg.add(Toplevel::Xdg(toplevel), WindowState::default());
        self.needs_changed();
        if let Some(entry) = id.and_then(|id| self.xdg.windows.get_mut(&id)) {
            entry.wants_bar = asked;
            if let Toplevel::Xdg(toplevel) = &entry.toplevel
                && asked
            {
                toplevel.with_pending_state(|state| state.decoration_mode = Some(Mode::ServerSide));
            }
        }
    }

    fn toplevel_destroyed(&mut self, toplevel: ToplevelSurface) {
        let Some(id) = self.xdg.window(toplevel.wl_surface()) else { return };
        self.stop_asking(id);
        self.bar_switched(id);
        self.tow_lost(id);
        self.is_not_back(id);
        self.is_offered_no_more(id);
        // While what it is called is still known.
        self.window_goes(id, toplevel.wl_surface());
        self.window_is_gone(id, toplevel.wl_surface());
        if self.xdg.windows.remove(&id).is_some_and(|entry| entry.mapped) {
            self.unmap_window(id, toplevel.wl_surface());
        }
    }

    fn app_id_changed(&mut self, toplevel: ToplevelSurface) {
        if let Some(window) = self.xdg.window(toplevel.wl_surface()) {
            self.reconsider_bar(window);
            if self.desktop.layout().window(window).is_some() {
                self.identify_window(window);
            }
        }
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
        self.toplevel_wants(&toplevel, None, |state| state.maximized = true);
    }

    fn unmaximize_request(&mut self, toplevel: ToplevelSurface) {
        self.toplevel_wants(&toplevel, None, |state| state.maximized = false);
    }

    fn fullscreen_request(&mut self, toplevel: ToplevelSurface, output: Option<WlOutput>) {
        let output = output.and_then(|output| self.outputs.from_resource(&output));
        self.toplevel_wants(&toplevel, output, |state| state.fullscreen = true);
    }

    fn unfullscreen_request(&mut self, toplevel: ToplevelSurface) {
        self.toplevel_wants(&toplevel, None, |state| state.fullscreen = false);
    }

    fn move_request(&mut self, toplevel: ToplevelSurface, _: WlSeat, serial: Serial) {
        self.window_taken(toplevel.wl_surface(), serial, None);
    }

    fn resize_request(&mut self, toplevel: ToplevelSurface, _: WlSeat, serial: Serial, edge: xdg_toplevel::ResizeEdge) {
        use xdg_toplevel::ResizeEdge::{Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight};
        let sides = Edges {
            left: matches!(edge, Left | TopLeft | BottomLeft),
            right: matches!(edge, Right | TopRight | BottomRight),
            top: matches!(edge, Top | TopLeft | TopRight),
            bottom: matches!(edge, Bottom | BottomLeft | BottomRight),
        };
        self.window_taken(toplevel.wl_surface(), serial, Some(sides));
    }

    fn show_window_menu(
        &mut self,
        toplevel: ToplevelSurface,
        _: WlSeat,
        serial: Serial,
        at: smithay::utils::Point<i32, smithay::utils::Logical>,
    ) {
        // An app that is not in use can not have it open, nor one that the user did not ask for it, nor over something that
        // the user has opened.
        let window = self.xdg.window(toplevel.wl_surface()).filter(|id| self.desktop.layout().focus() == Some(*id));
        let Some((id, client)) = window.zip(toplevel.wl_surface().client()) else { return };
        if self.has_popup_of_user() || !self.take_press_for_menu(&client.id(), serial) {
            return;
        }
        if let Some(window) = self.desktop.layout().window(id) {
            let (x, y) = (f64::from(at.x).max(0.), f64::from(at.y).max(0.));
            let (x, y) = (x.min(window.rect.width), (y + self.bar_height(id)).min(window.rect.height));
            let at = Point::new(window.rect.x + x, window.rect.y + y);
            self.open_window_menu(window.id, Some(at));
        }
    }

    fn minimize_request(&mut self, toplevel: ToplevelSurface) {
        self.toplevel_wants(&toplevel, None, |state| state.minimized = true);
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

/// Whether a window says that it has to be answered before its parent can be used again.
fn is_modal(toplevel: &ToplevelSurface) -> bool {
    with_states(toplevel.wl_surface(), |states| {
        let data = states.data_map.get::<XdgToplevelSurfaceData>().and_then(|data| data.lock().ok());
        data.is_some_and(|data| data.dialog_hint == ToplevelDialogHint::Modal)
    })
}

impl XdgDialogHandler for State {
    fn dialog_hint_changed(&mut self, toplevel: ToplevelSurface, hint: ToplevelDialogHint) {
        if let Some(window) = self.xdg.window(toplevel.wl_surface()) {
            self.apply_for_an_app(Command::SetModal { window, modal: hint == ToplevelDialogHint::Modal });
        }
    }
}
