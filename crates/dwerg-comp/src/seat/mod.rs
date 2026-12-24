//! Keyboard, pointer, touch and who has them.
//!
//! The pointer goes to what is under it and stays with what it was pressed on. The keyboard goes to a shell surface that
//! takes it, else to the layout's focused window, and from either to a menu that hangs from it. A press beside an open
//! menu or popup closes it and goes no further.

mod fingers;
mod text_input;

use std::collections::BTreeSet;

use dwerg_layout::{OutputId, Point};
use smithay::{
    backend::input::{ButtonState, InputTime, KeyState},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::FilterResult,
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::{DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::{pointer_constraints::PointerConstraintsHandler, pointer_gestures::PointerGesturesState},
};

use crate::{State, surface::takes_input};

/// The one seat.
pub struct Seats {
    state: SeatState<State>,
    seat: Seat<State>,
    /// On the desktop.
    pointer: Point,
    /// The surface the pointer was sent to last and the point in it, so that a frame in which nothing moved below it is
    /// not a movement.
    sent: Option<(WlSurface, Point)>,
    /// Buttons and fingers whose press closed something, and whose release nobody hears of either.
    swallowed_buttons: BTreeSet<u32>,
    swallowed_fingers: BTreeSet<u32>,
    /// The client that got the last press.
    used: Option<ClientId>,
    /// What would have the keyboard without a menu.
    below_menus: Option<WlSurface>,
    _text_input: text_input::Manager,
    _gestures: PointerGesturesState,
}

impl Seats {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        let mut state = SeatState::new();
        let mut seat = state.new_wl_seat(display, "seat0");
        if let Err(error) = seat.add_keyboard(Default::default(), 500, 30) {
            tracing::error!(%error, "there is no keyboard, since its layout does not compile");
        }
        seat.add_pointer();
        seat.add_touch();
        Self {
            state,
            _text_input: text_input::Manager::new(display, &seat),
            seat,
            pointer: Point::default(),
            sent: None,
            swallowed_buttons: BTreeSet::new(),
            swallowed_fingers: BTreeSet::new(),
            used: None,
            below_menus: None,
            _gestures: PointerGesturesState::new::<State>(display),
        }
    }
}

impl State {
    /// Where the pointer is on the desktop.
    pub fn pointer(&self) -> Point {
        self.seats.pointer
    }

    /// The output the pointer is on, else the first one.
    pub fn output_in_use(&self) -> Option<OutputId> {
        self.output_at(self.seats.pointer)
    }

    fn output_at(&self, at: Point) -> Option<OutputId> {
        let on = |id: &OutputId| self.outputs.rect(*id).is_some_and(|rect| rect.contains(at));
        let ids = self.outputs.ids();
        ids.iter().copied().find(on).or_else(|| ids.first().copied())
    }

    /// The surface that takes input at a point of the desktop, and the point in it.
    fn under(&self, at: Point) -> Option<(WlSurface, Point)> {
        let output = self.output_at(at)?;
        let origin = self.outputs.rect(output)?;
        let modal = self.shell_modal();
        let takes = |node, point| {
            let Some((surface, point)) = self.surfaces.at_node(node, point) else { return false };
            let base = self.surfaces.root_at_node(node).map(|root| self.xdg.base(root));
            takes_input(surface, point)
                && modal.is_none_or(|modal| base.as_ref() == Some(modal))
                && base.is_some_and(|base| !self.shell_ignores_pointer(&base))
        };
        let (node, point) = self.scene.hit(output, self.now(), Point::new(at.x - origin.x, at.y - origin.y), takes)?;
        let (surface, point) = self.surfaces.at_node(node, point)?;
        Some((surface.clone(), point))
    }

    /// The same, for input that an open menu or popup keeps to its own client.
    fn focus_at(&self, at: Point) -> Option<(WlSurface, Point)> {
        let holder = self.xdg.grab().or_else(|| self.shell_popup());
        self.under(at).filter(|(surface, _)| holder.is_none_or(|holder| surface.id().same_client_as(&holder.id())))
    }

    /// The pointer moved to a place on the desktop.
    pub fn pointer_moved(&mut self, to: Point) {
        let before = self.output_in_use();
        self.seats.pointer = to;
        if self.output_in_use() != before {
            self.output_in_use_changed();
        }
        self.seats.sent = None;
        self.refresh_pointer();
    }

    /// Looks again at what is under the pointer, after something moved below it.
    pub(crate) fn refresh_pointer(&mut self) {
        let Some(pointer) = self.seats.seat.get_pointer() else { return };
        let at = self.seats.pointer;
        let under = self.focus_at(at);
        if under.is_some() && under == self.seats.sent || under.is_none() && pointer.current_focus().is_none() {
            return;
        }
        self.seats.sent.clone_from(&under);
        // Smithay subtracts the second value from the pointer's place, which has to give the point in the surface.
        let focus = under.map(|(surface, inside)| (surface, (at.x - inside.x, at.y - inside.y).into()));
        let event = MotionEvent {
            location: (at.x, at.y).into(),
            serial: SERIAL_COUNTER.next_serial(),
            time: self.input_time(),
        };
        pointer.motion(self, focus, &event);
        pointer.frame(self);
    }

    /// A press at a point of the desktop, before anybody hears of it. False when it closed something and is over with that.
    fn press(&mut self, at: Point) -> bool {
        let under = self.under(at).map(|(surface, _)| surface);
        let client = under.as_ref().and_then(Resource::client).map(|client| client.id());
        let root = under.as_ref().map(|surface| self.xdg.base(&crate::surface::root_of(surface)));
        let beside_menu = self
            .xdg
            .grab()
            .is_some_and(|menu| under.as_ref().is_none_or(|surface| !surface.id().same_client_as(&menu.id())));
        let closed = beside_menu && self.dismiss_grabs() || self.shell_pressed(root.as_ref());
        if closed {
            self.refresh_focus();
            self.refresh_pointer();
            self.redraw_all();
            return false;
        }
        self.pressed_on(root.as_ref());
        self.seats.used = client;
        true
    }

    /// A button of the pointer went down or up, with its number from `linux/input-event-codes.h`.
    pub fn pointer_button(&mut self, button: u32, pressed: bool) {
        let Some(pointer) = self.seats.seat.get_pointer() else { return };
        // What was pressed on before keeps the pointer until all buttons are up.
        let begins = pressed && !pointer.is_grabbed();
        if begins && !self.press(self.seats.pointer) {
            self.seats.swallowed_buttons.insert(button);
            return;
        }
        if !pressed && self.seats.swallowed_buttons.remove(&button) {
            return;
        }
        let event = ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time: self.input_time(),
            button,
            state: if pressed { ButtonState::Pressed } else { ButtonState::Released },
        };
        pointer.button(self, &event);
        pointer.frame(self);
        if !pressed {
            self.seats.sent = None;
            self.refresh_pointer();
        }
    }

    /// A wheel turned, or two fingers moved.
    pub fn pointer_axis(&mut self, frame: AxisFrame) {
        let Some(pointer) = self.seats.seat.get_pointer() else { return };
        pointer.axis(self, frame);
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

    /// The surface that has the keyboard.
    pub(crate) fn keyboard_focus(&self) -> Option<WlSurface> {
        self.seats.seat.get_keyboard()?.current_focus()
    }

    /// The client that got the last press.
    pub(crate) fn last_used(&self) -> Option<&ClientId> {
        self.seats.used.as_ref()
    }

    /// Gives the keyboard to whom it belongs now.
    pub(crate) fn refresh_focus(&mut self) {
        let below = self.shell_focus().or_else(|| self.xdg.surface(self.desktop.layout().focus()?).cloned());
        if self.seats.below_menus != below {
            self.seats.below_menus.clone_from(&below);
            self.dismiss_grabs();
        }
        let focus = self.xdg.grab().cloned().or(below).filter(Resource::is_alive);
        if let Some(keyboard) = self.seats.seat.get_keyboard()
            && keyboard.current_focus() != focus
        {
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
        self.refresh_pointer();
    }

    pub(crate) fn input_time(&self) -> InputTime {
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
