//! Windows of X11 as the layout and the scene have them. What they say of themselves comes from the
//! [`x11`](crate::x11) module, and this one has no handle into that.

use dwerg_layout::{Command, Point, Rect, Size, WindowId};
use smithay::{
    backend::renderer::{buffer_dimensions, utils::with_renderer_surface_state},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Transform,
    wayland::compositor::{BufferAssignment, SurfaceAttributes, with_states},
};

use super::{Limits, Toplevel, WindowInfo, X11Window, Xdg};
use crate::{
    State,
    surface::{OfX11, geometry, of_x11, set_of_x11, size_in_x11},
    x11::Said,
};

/// How a window is drawn once it has another size, after it went to a place in X11 with points of another size.
#[derive(Clone, Copy, Debug)]
pub(super) struct Turns {
    /// The size it had there.
    from: (i32, i32),
    scale: f64,
    /// A picture that is larger than this is one for the place before.
    within: (i32, i32),
}

impl Turns {
    fn is_for(&self, size: (i32, i32)) -> bool {
        // Some games have a row or a column more than the display.
        size != self.from && size.0 <= self.within.0 + 1 && size.1 <= self.within.1 + 1
    }
}

/// The size that a window was given in X11, and how much more it may have. A picture of the size before can be as near as one
/// pixel, but some games have a row or a column more than the display.
#[derive(Clone, Copy, Debug)]
pub(super) struct Given {
    size: (i32, i32),
    more: i32,
}

impl Given {
    fn is(&self, size: (i32, i32)) -> bool {
        let more = 0..=self.more;
        more.contains(&(size.0 - self.size.0)) && more.contains(&(size.1 - self.size.1))
    }
}

impl X11Window {
    /// Whether the commit that is about to be made has a picture of the size it was given, without its shadow.
    pub(super) fn commits_size(&self) -> bool {
        let Some((OfX11 { limits, .. }, given)) = of_x11(&self.surface).zip(self.given) else { return false };
        let [left, top, right, below] = limits.shadow;
        with_states(&self.surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let attributes = attributes.pending();
            let Some(BufferAssignment::NewBuffer(buffer)) = &attributes.buffer else { return false };
            let is = buffer_dimensions(buffer).map(|is| is.to_logical(attributes.buffer_scale, Transform::Normal));
            is.is_some_and(|is| given.is((is.w - left - right, is.h - top - below)))
        })
    }

    /// Whether it has a picture of the size it was given.
    pub(super) fn has_size(&self) -> bool {
        let Some((OfX11 { limits, .. }, given)) = of_x11(&self.surface).zip(self.given) else { return false };
        let [left, top, right, below] = limits.shadow;
        // Xwayland stretches that of a game that has set a smaller mode, and the game's window is as small.
        let is = with_renderer_surface_state(&self.surface, |state| state.buffer_size()).flatten();
        is.is_some_and(|is| given.is(((is.w - left - right).max(1), (is.h - top - below).max(1))))
    }
}

impl Xdg {
    pub(crate) fn add_x11_window(
        &mut self,
        surface: WlSurface,
        number: u32,
        said: Said,
        of: OfX11,
    ) -> Option<WindowId> {
        set_of_x11(&surface, of);
        let (state, barred) = (said.state, said.barred);
        let id =
            self.add(Toplevel::X11(X11Window { surface, number, said, turns: None, given: None, next: None }), state)?;
        self.windows.entry(id).and_modify(|entry| entry.wants_bar = barred);
        Some(id)
    }

    /// The Steam desktop client's main window. Dialogs, games and the Big Picture UI have their own input.
    pub(crate) fn steam_main(&self, id: WindowId) -> bool {
        let Some(entry) = self.windows.get(&id) else { return false };
        let Some(window) = entry.toplevel.x11() else { return false };
        let said = &window.said;
        said.main && !entry.wants_bar && said.info.app_id == "steam" && said.info.title == "Steam"
    }

    /// The ARM client sends no _NET_WM_MOVERESIZE on the empty part of its top row.
    /// Its minimum height is 600 UI units, even when its UI scale differs from the output's.
    pub(crate) fn steam_bar(&self, surface: &WlSurface, at: Point) -> Option<WindowId> {
        let id = self.window(surface)?;
        if !self.steam_main(id) {
            return None;
        }
        let of = of_x11(surface)?;
        let scale = f64::from(of.limits.min.1) / 600.;
        let (width, _) = size_in_x11(surface, of)?;
        // Leave the menus on the left, the account and buttons on the right, and the top resize edge.
        let middle = 314. * scale..f64::from(width) - 430. * scale;
        (middle.contains(&at.x) && (4. * scale..32. * scale).contains(&at.y)).then_some(id)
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

    /// Where a window is to open, and how many points of X11 are one of the desktop's there.
    pub(crate) fn set_x11_place(&mut self, window: WindowId, place: Option<Point>, scale: f64) {
        let Some(window) = self.x11_mut(window) else { return };
        window.said.place = place;
        if let Some(of) = of_x11(&window.surface) {
            set_of_x11(&window.surface, OfX11 { scale, ..of });
        }
    }

    /// Whether a window without a picture is to be fullscreen by what is known so far.
    pub(crate) fn opens_fullscreen(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|entry| entry.wanted.0.fullscreen)
    }

    /// Where a window has gone that still has a picture of another size, which stays where it is until the next one comes. Gives
    /// its surface if that came before.
    pub(crate) fn set_x11_next(&mut self, window: WindowId, next: Option<Rect>) -> Option<WlSurface> {
        let window = self.x11_mut(window)?;
        window.next = next;
        window.has_size().then(|| window.surface.clone())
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
        let Some(surface) = self.xdg.surface(id).cloned() else { return };
        // Without another shadow it has another size.
        if let Some(size) = self.x11_size(id)
            && let Some(given) = self.xdg.x11_mut(id).and_then(|window| window.given.as_mut())
        {
            given.size = size;
        }
        if let Some(of) = of_x11(&surface) {
            set_of_x11(&surface, OfX11 { limits, ..of });
            self.x11_window_looks_new(&surface);
        }
    }

    /// A window went to a place in X11 with so many points for each of the desktop's, and was given a size there that is at most
    /// `within`. It is drawn by that from its next picture on, or at once if there is none to come.
    pub(crate) fn set_x11_scale(&mut self, id: WindowId, scale: f64, given: (i32, i32), within: (i32, i32)) {
        let Some(window) = self.xdg.x11_mut(id) else { return };
        let surface = window.surface.clone();
        let Some(of) = of_x11(&surface) else { return };
        window.turns = None;
        window.given = Some(Given { size: given, more: i32::from(within == given) });
        if of.scale == scale {
            return;
        }
        match size_in_x11(&surface, of).filter(|size| *size != given) {
            Some(from) => window.turns = Some(Turns { from, scale, within }),
            None => {
                set_of_x11(&surface, OfX11 { scale, ..of });
                self.x11_window_looks_new(&surface);
            }
        }
    }

    /// The size that a window opens with. One of X11 can have resized itself since its first picture, and then the picture of
    /// that size is still to come.
    pub(super) fn opening_size(&mut self, id: WindowId, picture: Size) -> (Size, bool) {
        let Some(size) = self.x11_size(id) else { return (picture, false) };
        let Some(window) = self.xdg.x11_mut(id) else { return (picture, false) };
        window.given = Some(Given { size, more: 0 });
        let Some(of) = of_x11(&window.surface).filter(|_| !window.has_size()) else { return (picture, false) };
        (Size::new(f64::from(size.0) / of.scale, f64::from(size.1) / of.scale), true)
    }

    /// It has another size on the desktop with the same picture.
    fn x11_window_looks_new(&mut self, surface: &WlSurface) {
        self.commit_window(surface);
        self.update_tree(surface);
        self.refresh_pointer();
        self.redraw_all();
    }

    /// A commit of an X11 window: it is drawn by the points of the place that it is for, and goes where it said when this is the
    /// picture for that.
    pub(super) fn fit_x11_window(&mut self, id: WindowId) {
        let Some(X11Window { surface, turns, next, .. }) = self.xdg.x11_mut(id) else { return };
        let Some(of) = of_x11(surface) else { return };
        let size = size_in_x11(surface, of);
        if let Some(turned) = turns.take_if(|turns| size.is_some_and(|size| turns.is_for(size))) {
            set_of_x11(surface, OfX11 { scale: turned.scale, ..of });
        }
        let size = geometry(surface).map(Rect::size);
        if let Some(rect) = next.take_if(|next| Some(next.size()) == size) {
            self.apply_for_an_app(Command::SetRect { window: id, rect });
        }
    }

    /// A window of X11 is gone, or its picture is.
    pub(crate) fn remove_x11_window(&mut self, id: WindowId) {
        self.stop_asking(id);
        self.bar_switched(id);
        self.is_not_back(id);
        if let Some(surface) = self.xdg.surface(id).cloned() {
            self.window_goes(id, &surface);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_is_a_pixel_off_is_the_one_before_and_that_of_a_game_is_not() {
        let is = |more, size| Given { size: (640, 480), more }.is(size);
        assert_eq!([(640, 480), (641, 480), (639, 480)].map(|size| is(0, size)), [true, false, false]);
        assert_eq!(
            [(640, 480), (641, 481), (639, 480), (642, 480)].map(|size| is(1, size)),
            [true, true, false, false]
        );
    }
}
