//! Who draws the title bar. Until WP 2N draws one the answer is always the client, by both protocols that ask.

use smithay::{
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_protocols_misc::server_decoration::server::{
            org_kde_kwin_server_decoration::{Mode as KdeMode, OrgKdeKwinServerDecoration},
            org_kde_kwin_server_decoration_manager::Mode as KdeDefault,
        },
        wayland_server::{DisplayHandle, WEnum, protocol::wl_surface::WlSurface},
    },
    wayland::shell::{
        kde::decoration::{KdeDecorationHandler, KdeDecorationState},
        xdg::{
            ToplevelSurface,
            decoration::{XdgDecorationHandler, XdgDecorationState},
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

impl State {
    fn decorates_itself(&mut self, toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(Mode::ClientSide));
        // Before the first configure the answer goes with that one.
        if toplevel.is_initial_configure_sent()
            && let Some(id) = self.xdg.window(toplevel.wl_surface())
            && let Some(entry) = self.xdg.windows.get_mut(&id)
        {
            entry.send(None);
        }
    }
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.decorates_itself(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _: Mode) {
        self.decorates_itself(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.decorates_itself(&toplevel);
    }

    fn decoration_destroyed(&mut self, _: ToplevelSurface) {}
}

impl KdeDecorationHandler for State {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.xdg.decorations.kde
    }

    fn request_mode(&mut self, _: &WlSurface, decoration: &OrgKdeKwinServerDecoration, _: WEnum<KdeMode>) {
        decoration.mode(KdeMode::Client);
    }
}
