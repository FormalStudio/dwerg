//! What is dragged out of X11 apps and into them, by XDND.
//!
//! An X11 app drags by itself: it looks for the window below the pointer and tells that what it has. So it goes on hearing of
//! the hand. Wherever that is over no X11 window, the app finds one of Smithay's there, by which it hears what the target
//! says and the compositor what it has.

use std::sync::Arc;

use dwerg_layout::Point;
use smithay::{
    input::dnd::{DndFocus, Source},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
    xwayland::{
        X11Surface,
        xwm::{WmWindowType, XwmDndSource, XwmOfferData},
    },
};

use crate::{State, surface::root_of};

/// Whether a window is the picture of what its app drags.
pub(super) fn is_picture(window: &X11Surface) -> bool {
    window.window_type() == Some(WmWindowType::Dnd)
}

impl State {
    /// An X11 app drags something. Without a hand on a window of X11 that is its own affair.
    pub(super) fn x11_drag_begins(&mut self, source: XwmDndSource) {
        let Some((serial, origin)) = self.press_on(|client| self.x11.is_server(client)) else { return };
        self.start_app_drag(Box::new(source), None, origin, None, serial);
        // Its picture can be there already, as a window that the app moves.
        let windows = self.x11.manager().map(|manager| manager.windows().filter(|window| is_picture(window)).cloned());
        for window in windows.map_or(Vec::new(), Iterator::collect) {
            if let Some(surface) = window.wl_surface().filter(|_| self.wants_x11_picture()) {
                self.unmap_x11_window(&window);
                self.hang_x11_picture(&window, surface);
            }
        }
    }

    /// Hangs the picture of a drag into the hand, where the app has put it by that.
    pub(super) fn hang_x11_picture(&mut self, window: &X11Surface, surface: WlSurface) {
        self.scale_of_x11(&surface);
        let (place, _) = self.place_of_x11(window, window.last_configure(), false);
        self.hang_picture(surface, Point::new(place.x, place.y));
    }

    /// Whether a drag comes from an X11 app.
    pub(crate) fn is_of_x11(&self, source: &dyn Source) -> bool {
        self.x11.server.as_ref().and_then(|server| server.manager.as_ref()).is_some_and(|manager| {
            let id = manager.wm.id();
            source.is_client_local(&id)
        })
    }

    /// The number in X11 of the window that a surface is of.
    pub(crate) fn x11_number(&self, surface: &WlSurface) -> Option<u32> {
        self.xdg.x11_window(self.xdg.window(&root_of(surface))?)
    }

    fn on_x11_window<T>(&mut self, number: u32, work: impl FnOnce(&X11Surface, &mut Self) -> T) -> Option<T> {
        let done = self.in_x11(|state| {
            let window = state.x11.manager()?.window(number)?.clone();
            Some(work(&window, state))
        });
        done.flatten()
    }

    /// Something is over an X11 window. None when that takes nothing from any app, and when it hears of it from another X11
    /// app.
    pub(crate) fn x11_drag_enters<S: Source>(
        &mut self,
        number: u32,
        source: Arc<S>,
        at: Point,
    ) -> Option<XwmOfferData<S>> {
        let (display, seat, serial) = (self.display.clone(), self.seats.seat().clone(), SERIAL_COUNTER.next_serial());
        let enter = |window: &X11Surface, state: &mut Self| {
            DndFocus::enter(window, state, &display, source, &seat, (at.x, at.y).into(), &serial)
        };
        self.on_x11_window(number, enter).flatten()
    }

    pub(crate) fn x11_drag_moves<S: Source>(&mut self, number: u32, offer: Option<&mut XwmOfferData<S>>, at: Point) {
        let (seat, time) = (self.seats.seat().clone(), self.input_time());
        self.on_x11_window(number, |window, state| {
            DndFocus::motion(window, state, offer, &seat, (at.x, at.y).into(), time);
        });
    }

    pub(crate) fn x11_drag_leaves<S: Source>(&mut self, number: u32, offer: Option<&mut XwmOfferData<S>>) {
        let seat = self.seats.seat().clone();
        self.on_x11_window(number, |window, state| DndFocus::leave(window, state, offer, &seat));
    }

    pub(crate) fn x11_drag_drops<S: Source>(&mut self, number: u32, offer: Option<&mut XwmOfferData<S>>) {
        let seat = self.seats.seat().clone();
        self.on_x11_window(number, |window, state| DndFocus::drop(window, state, offer, &seat));
    }
}
