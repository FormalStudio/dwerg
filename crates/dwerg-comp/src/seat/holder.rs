//! The button, the finger or the keys that hold something on the screen. A pen does it as the pointer's button that it is
//! to an app that knows no tablets.

use dwerg_layout::Point;
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use smithay::{
    backend::input::TouchSlot,
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{SERIAL_COUNTER, Serial},
};

use crate::State;

/// What holds something on the screen: a thing of the shell's, a window or its border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    Button(u32),
    Finger(TouchSlot),
    /// The arrow keys, and the pointer without a button.
    Keys,
}

impl State {
    /// The button, the finger or the part of a pen that went down with a serial, where that was, and where it is now. None
    /// when it did not go down on a surface of the client that `asks`.
    pub(crate) fn holder_of(&self, serial: Serial, asks: &WlSurface) -> Option<(Holder, Point, Point)> {
        let own = |on: Option<&WlSurface>| on.is_some_and(|on| on.id().same_client_as(&asks.id()));
        let pointer = self.seats.pointer_handle().filter(|pointer| pointer.has_grab(serial));
        if let Some(start) = pointer.and_then(|pointer| pointer.grab_start_data()) {
            if !own(start.focus.as_ref().map(|(surface, _)| surface)) {
                return None;
            }
            return Some((
                Holder::Button(start.button),
                Point::new(start.location.x, start.location.y),
                self.pointer(),
            ));
        }
        if let Some((button, at, on)) = self.tool_of(serial) {
            return own(on).then(|| (Holder::Button(button), at, self.pointer()));
        }
        self.finger_of(serial).filter(|(_, _, on)| own(*on)).map(|(finger, at, _)| (Holder::Finger(finger), at, at))
    }

    /// The surfaces hear no more of a hand that holds something from now on. What that is has to be known before.
    pub(crate) fn take_hand(&mut self, holder: Holder) {
        match (holder, self.seats.pointer_handle()) {
            (Holder::Button(_) | Holder::Keys, Some(pointer)) => {
                pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), self.input_time());
            }
            (Holder::Button(_) | Holder::Keys, None) => {}
            (Holder::Finger(_), _) => self.lose_fingers(),
        }
        if !matches!(holder, Holder::Finger(_)) {
            self.take_tool();
        }
        self.refresh_pointer();
        self.look_below_pointer();
        if !matches!(holder, Holder::Finger(_)) {
            self.swallow_buttons();
        }
    }

    /// Whatever is held goes back, a window as well, and a switch ends where it began. False when there is nothing.
    pub(crate) fn empty_hands(&mut self) -> bool {
        self.cancel_drag() | self.set_preview_down(false) | self.return_window() | self.end_held(Reason::Desktop)
    }
}
