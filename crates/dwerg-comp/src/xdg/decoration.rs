//! Who draws the title bar: the app, unless it asks for one, by either of the two protocols for that.

use std::cell::RefCell;

use dwerg_layout::WindowId;
use smithay::{
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_protocols_misc::server_decoration::server::{
            org_kde_kwin_server_decoration::{Mode as KdeMode, OrgKdeKwinServerDecoration},
            org_kde_kwin_server_decoration_manager::Mode as KdeDefault,
        },
        wayland_server::{DisplayHandle, Resource, WEnum, Weak, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::with_states,
        shell::{
            kde::decoration::{KdeDecorationHandler, KdeDecorationState},
            xdg::{
                ToplevelSurface,
                decoration::{XdgDecorationHandler, XdgDecorationState},
            },
        },
    },
};

use crate::State;

pub struct Decorations {
    kde: KdeDecorationState,
    _xdg: XdgDecorationState,
}

impl Decorations {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            kde: KdeDecorationState::new::<State>(display, KdeDefault::Client),
            _xdg: XdgDecorationState::new::<State>(display),
        }
    }
}

/// Keep the request separate from the mode we told the app. A new app ID or a settings change
/// can restore a request that was overridden. KDE can ask before there is a toplevel.
#[derive(Clone)]
enum Request {
    Xdg,
    Kde(Weak<OrgKdeKwinServerDecoration>),
}

#[derive(Default)]
struct Asked(RefCell<Option<Request>>);

fn note(surface: &WlSurface, request: Option<Request>) {
    with_states(surface, |states| {
        states.data_map.insert_if_missing(Asked::default);
        if let Some(asked) = states.data_map.get::<Asked>() {
            *asked.0.borrow_mut() = request;
        }
    });
}

fn request(surface: &WlSurface) -> Option<Request> {
    with_states(surface, |states| states.data_map.get::<Asked>()?.0.borrow().clone())
}

pub(super) fn has_asked(surface: &WlSurface) -> bool {
    match request(surface) {
        Some(Request::Kde(decoration)) => decoration.is_alive(),
        // A request of a previous toplevel does not belong to this one.
        Some(Request::Xdg) => {
            note(surface, None);
            false
        }
        None => false,
    }
}

impl State {
    fn draws_own_bar(&self, id: WindowId) -> bool {
        let app = self.xdg.info(id).app_id;
        !app.is_empty() && self.settings.apps.get(&app).and_then(|it| it.own_title_bar) == Some(true)
    }

    fn request_bar(&mut self, surface: &WlSurface, request: Option<Request>) {
        let server = request.is_some() && !self.xdg.window(surface).is_some_and(|id| self.draws_own_bar(id));
        self.answer_bar(surface, request.as_ref(), server);
        note(surface, request);
    }

    fn answer_bar(&mut self, surface: &WlSurface, request: Option<&Request>, server: bool) {
        if let Some(Request::Kde(decoration)) = request
            && let Ok(decoration) = decoration.upgrade()
        {
            decoration.mode(if server { KdeMode::Server } else { KdeMode::Client });
        }
        self.wants_bar(surface, server);
    }

    pub(super) fn reconsider_bar(&mut self, id: WindowId) {
        let Some(entry) = self.xdg.windows.get(&id) else { return };
        let Some(window) = entry.toplevel.xdg() else { return };
        let surface = window.wl_surface();
        let Some(request) = request(surface) else { return };
        let server = !self.draws_own_bar(id);
        if entry.wants_bar != server {
            self.answer_bar(&surface.clone(), Some(&request), server);
        }
    }

    pub(crate) fn reconsider_title_bars(&mut self) {
        for id in self.xdg.windows.keys().copied().collect::<Vec<_>>() {
            self.reconsider_bar(id);
        }
    }
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.request_bar(toplevel.wl_surface(), None);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        self.request_bar(toplevel.wl_surface(), (mode == Mode::ServerSide).then_some(Request::Xdg));
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.request_bar(toplevel.wl_surface(), None);
    }

    fn decoration_destroyed(&mut self, toplevel: ToplevelSurface) {
        self.request_bar(toplevel.wl_surface(), None);
    }
}

impl KdeDecorationHandler for State {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.xdg.decorations.kde
    }

    fn request_mode(&mut self, surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration, mode: WEnum<KdeMode>) {
        let WEnum::Value(mode) = mode else { return };
        if mode == KdeMode::Server {
            // Some clients insist on Server after every Client answer. Keep the
            // original request for restoration without starting a reply loop.
            if let Some(Request::Kde(previous)) = request(surface)
                && previous.upgrade().is_ok_and(|last| last == *decoration)
                && self.xdg.window(surface).is_some_and(|id| self.draws_own_bar(id))
            {
                return;
            }
            self.request_bar(surface, Some(Request::Kde(decoration.downgrade())));
        } else {
            decoration.mode(mode);
            self.request_bar(surface, None);
        }
    }

    fn release(&mut self, _: &OrgKdeKwinServerDecoration, surface: &WlSurface) {
        self.request_bar(surface, None);
    }
}
