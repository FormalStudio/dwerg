//! Who draws the title bar: the app, unless it asks for one, by either of the two protocols for that.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_protocols_misc::server_decoration::server::{
            org_kde_kwin_server_decoration::{Mode as KdeMode, OrgKdeKwinServerDecoration},
            org_kde_kwin_server_decoration_manager::Mode as KdeDefault,
        },
        wayland_server::{DisplayHandle, WEnum, protocol::wl_surface::WlSurface},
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

/// What was asked for by KDE's protocol, which can be before the surface is a window.
#[derive(Default)]
struct Asked(AtomicBool);

fn note(surface: &WlSurface, wants: bool) {
    with_states(surface, |states| {
        states.data_map.insert_if_missing_threadsafe(Asked::default);
        if let Some(asked) = states.data_map.get::<Asked>() {
            asked.0.store(wants, Ordering::Relaxed);
        }
    });
}

/// Whether a surface asked for a title bar before it became a window.
pub(super) fn has_asked(surface: &WlSurface) -> bool {
    with_states(surface, |states| states.data_map.get::<Asked>().is_some_and(|asked| asked.0.load(Ordering::Relaxed)))
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.wants_bar(toplevel.wl_surface(), false);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        self.wants_bar(toplevel.wl_surface(), mode == Mode::ServerSide);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.wants_bar(toplevel.wl_surface(), false);
    }

    fn decoration_destroyed(&mut self, toplevel: ToplevelSurface) {
        self.wants_bar(toplevel.wl_surface(), false);
    }
}

impl KdeDecorationHandler for State {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.xdg.decorations.kde
    }

    fn request_mode(&mut self, surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration, mode: WEnum<KdeMode>) {
        let WEnum::Value(mode) = mode else { return };
        note(surface, mode == KdeMode::Server);
        decoration.mode(mode);
        self.wants_bar(surface, mode == KdeMode::Server);
    }

    fn release(&mut self, _: &OrgKdeKwinServerDecoration, surface: &WlSurface) {
        note(surface, false);
        self.wants_bar(surface, false);
    }
}
