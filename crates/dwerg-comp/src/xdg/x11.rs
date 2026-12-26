//! Windows of X11 as the layout and the scene have them. What they say of themselves comes from the
//! [`x11`](crate::x11) module, and this one has no handle into that.

use dwerg_layout::{Command, Rect, WindowId};
use smithay::{
    backend::renderer::buffer_dimensions,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Rectangle, Transform},
    wayland::{
        compositor::{BufferAssignment, SurfaceAttributes, with_states},
        shell::xdg::SurfaceCachedState,
    },
};

use super::{Limits, Toplevel, WindowInfo, X11Window, Xdg};
use crate::{
    State,
    surface::{geometry, surface_size},
    x11::Said,
};

impl X11Window {
    /// Whether the commit that is about to be made has a picture of this size without its shadow.
    pub(super) fn commits_size(&self, size: (i32, i32)) -> bool {
        let [left, top, right, below] = self.limits.shadow;
        with_states(&self.surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let attributes = attributes.pending();
            let Some(BufferAssignment::NewBuffer(buffer)) = &attributes.buffer else { return false };
            let is = buffer_dimensions(buffer).map(|is| is.to_logical(attributes.buffer_scale, Transform::Normal));
            is.is_some_and(|is| (is.w - left - right, is.h - top - below) == size)
        })
    }
}

impl Xdg {
    pub(crate) fn add_x11_window(
        &mut self,
        surface: WlSurface,
        number: u32,
        said: Said,
        limits: Limits,
    ) -> Option<WindowId> {
        let (state, barred) = (said.state, said.barred);
        let id = self.add(Toplevel::X11(X11Window { surface, number, said, limits, next: None }), state)?;
        self.windows.entry(id).and_modify(|entry| entry.wants_bar = barred);
        Some(id)
    }

    /// The number in X11 of a window that is one of X11.
    pub(crate) fn x11_window(&self, window: WindowId) -> Option<u32> {
        self.windows.get(&window)?.toplevel.x11().map(|window| window.number)
    }

    pub(crate) fn of_x11_window(&self, number: u32) -> Option<WindowId> {
        let is_it = |window: &X11Window| window.number == number;
        self.windows.iter().find(|(_, entry)| entry.toplevel.x11().is_some_and(is_it)).map(|(id, _)| *id)
    }

    pub(crate) fn x11_windows(&self) -> Vec<WindowId> {
        self.windows.iter().filter(|(_, entry)| entry.toplevel.x11().is_some()).map(|(id, _)| *id).collect()
    }

    /// Whether a window is one of X11 that is no window as others: a menu, a tooltip, a splash screen.
    pub(crate) fn is_bare(&self, window: WindowId) -> bool {
        let window = self.windows.get(&window).and_then(|entry| entry.toplevel.x11());
        window.is_some_and(|window| !window.said.framed)
    }

    fn x11_mut(&mut self, window: WindowId) -> Option<&mut X11Window> {
        match &mut self.windows.get_mut(&window)?.toplevel {
            Toplevel::X11(window) => Some(window),
            Toplevel::Xdg(_) => None,
        }
    }

    pub(crate) fn set_x11_info(&mut self, window: WindowId, info: WindowInfo) {
        if let Some(window) = self.x11_mut(window) {
            window.said.info = info;
        }
    }

    /// Where a window has gone that still has a picture of another size.
    pub(crate) fn set_x11_next(&mut self, window: WindowId, next: Option<Rect>) {
        if let Some(window) = self.x11_mut(window) {
            window.next = next;
        }
    }
}

impl State {
    /// An X11 window has other hints about its title bar.
    pub(crate) fn set_x11_bar(&mut self, id: WindowId, barred: bool) {
        if self.xdg.windows.get(&id).is_some_and(|entry| entry.wants_bar != barred)
            && let Some(surface) = self.xdg.surface(id).cloned()
        {
            self.wants_bar(&surface, barred);
        }
    }

    pub(crate) fn set_x11_limits(&mut self, id: WindowId, limits: Limits) {
        let Some(window) = self.xdg.x11_mut(id) else { return };
        window.limits = limits;
        let surface = window.surface.clone();
        self.commit_window(&surface);
    }

    /// A commit of an X11 window: gives the surface what an xdg window says there by itself, and has the window go where it
    /// said when this is the picture for that.
    pub(super) fn fit_x11_window(&mut self, id: WindowId) {
        let Some(X11Window { surface, limits: Limits { min, max, shadow }, next, .. }) = self.xdg.x11_mut(id) else {
            return;
        };
        let [left, top, right, below] = *shadow;
        let inner = surface_size(surface).filter(|_| *shadow != [0; 4]).map(|size| {
            let (width, height) = (size.width as i32 - left - right, size.height as i32 - top - below);
            Rectangle::new((left, top).into(), (width.max(1), height.max(1)).into())
        });
        with_states(surface, |states| {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let set = |state: &mut SurfaceCachedState| {
                (state.min_size, state.max_size, state.geometry) = ((*min).into(), (*max).into(), inner);
            };
            set(cached.pending());
            set(cached.current());
        });
        let size = geometry(surface).map(Rect::size);
        if let Some(rect) = next.take_if(|next| Some(next.size()) == size) {
            self.apply_for_an_app(Command::SetRect { window: id, rect });
        }
    }

    /// A window of X11 is gone, or its picture is.
    pub(crate) fn remove_x11_window(&mut self, id: WindowId) {
        self.stop_asking(id);
        self.bar_switched(id);
        let Some(entry) = self.xdg.windows.remove(&id) else { return };
        if entry.mapped {
            self.unmap_window(id, entry.toplevel.wl_surface());
        }
        self.xdg.still.remove(&id);
    }

    /// The surface of a window is gone, which for one of X11 can be before anything else of it.
    pub(crate) fn x11_surface_lost(&mut self, surface: &WlSurface) {
        if let Some(id) = self.xdg.window(surface).filter(|id| self.xdg.x11_window(*id).is_some()) {
            self.remove_x11_window(id);
        }
    }
}
