//! Keyboard, pointer and who has them.
//!
//! Until WP 1C lands the pointer goes to what is under it, and the keyboard to a shell surface that took it, else to the
//! layout's focused window. There are no grabs of popups, no clipboard and no text input.

use dwerg_layout::{OutputId, Point};
use dwerg_scene::NodeId;
use smithay::{
    backend::input::{ButtonState, InputTime, KeyState},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::FilterResult,
        pointer::{ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::pointer_constraints::PointerConstraintsHandler,
};

use crate::State;

/// The one seat.
pub struct Seats {
    state: SeatState<State>,
    seat: Seat<State>,
    /// On the desktop.
    pointer: Point,
}

impl Seats {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        let mut state = SeatState::new();
        let mut seat = state.new_wl_seat(display, "seat0");
        if let Err(error) = seat.add_keyboard(Default::default(), 500, 30) {
            tracing::error!(%error, "there is no keyboard, since its layout does not compile");
        }
        seat.add_pointer();
        Self { state, seat, pointer: Point::default() }
    }
}

impl State {
    /// Where the pointer is on the desktop.
    pub fn pointer(&self) -> Point {
        self.seats.pointer
    }

    /// The output the pointer is on, else the first one.
    pub fn output_in_use(&self) -> Option<OutputId> {
        let on = |id: &OutputId| self.outputs.rect(*id).is_some_and(|rect| rect.contains(self.seats.pointer));
        let ids = self.outputs.ids();
        ids.iter().copied().find(on).or_else(|| ids.first().copied())
    }

    fn under_pointer(&self) -> Option<(NodeId, Point)> {
        let output = self.output_in_use()?;
        let origin = self.outputs.rect(output)?;
        let at = Point::new(self.seats.pointer.x - origin.x, self.seats.pointer.y - origin.y);
        self.scene.hit(output, self.now(), at, |_, _| true)
    }

    /// The pointer moved to a place on the desktop.
    pub fn pointer_moved(&mut self, to: Point) {
        let before = self.output_in_use();
        self.seats.pointer = to;
        if self.output_in_use() != before {
            self.output_in_use_changed();
        }
        self.refresh_pointer();
    }

    /// Looks again at what is under the pointer, after something moved below it.
    pub(crate) fn refresh_pointer(&mut self) {
        let Some(pointer) = self.seats.seat.get_pointer() else { return };
        let at = self.seats.pointer;
        // Smithay subtracts the second value from the pointer's place, which has to give the point in the surface.
        let focus = self.under_pointer().and_then(|(node, inside)| {
            Some((self.surfaces.at_node(node)?.clone(), (at.x - inside.x, at.y - inside.y).into()))
        });
        let event = MotionEvent {
            location: (at.x, at.y).into(),
            serial: SERIAL_COUNTER.next_serial(),
            time: self.input_time(),
        };
        pointer.motion(self, focus, &event);
        pointer.frame(self);
    }

    /// A button of the pointer went down or up, with its number from `linux/input-event-codes.h`.
    pub fn pointer_button(&mut self, button: u32, pressed: bool) {
        let Some(pointer) = self.seats.seat.get_pointer() else { return };
        if pressed {
            let root = self.under_pointer().and_then(|(node, _)| self.surfaces.root_at_node(node)).cloned();
            self.pressed_on(root.as_ref());
        }
        let event = ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time: self.input_time(),
            button,
            state: if pressed { ButtonState::Pressed } else { ButtonState::Released },
        };
        pointer.button(self, &event);
        pointer.frame(self);
    }

    /// A key went down or up, with its number from `linux/input-event-codes.h`.
    pub fn key(&mut self, key: u32, pressed: bool) {
        let Some(keyboard) = self.seats.seat.get_keyboard() else { return };
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        // XKB counts keys from 8.
        keyboard.input::<(), _>(self, (key + 8).into(), state, serial, time, |_, _, _| FilterResult::Forward);
    }

    /// Gives the keyboard to whom it belongs now.
    pub(crate) fn refresh_focus(&mut self) {
        let focus = self.shell_focus().or_else(|| self.xdg.surface(self.desktop.layout().focus()?).cloned());
        if let Some(keyboard) = self.seats.seat.get_keyboard()
            && keyboard.current_focus() != focus
        {
            keyboard.set_focus(self, focus.filter(Resource::is_alive), SERIAL_COUNTER.next_serial());
        }
    }

    fn input_time(&self) -> InputTime {
        InputTime::from_micros(self.now().since_start().as_micros() as u64)
    }
}

impl PointerConstraintsHandler for State {}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats.state
    }
}
