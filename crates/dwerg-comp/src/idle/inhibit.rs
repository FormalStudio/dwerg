//! `idle-inhibit`: a surface keeps the displays on while it is seen.

use smithay::{reexports::wayland_server::protocol::wl_surface::WlSurface, wayland::idle_inhibit::IdleInhibitHandler};

use crate::State;

impl IdleInhibitHandler for State {
    fn inhibit(&mut self, surface: WlSurface) {
        self.hold_surface(surface, true);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.hold_surface(surface, false);
    }
}
