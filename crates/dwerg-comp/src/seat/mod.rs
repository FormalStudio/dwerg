//! Keyboard, pointer, touch and who has them.
//!
//! The pointer goes to what is under it and stays with what it was pressed on. The keyboard goes to a shell surface that
//! takes it, else to a layer surface that does, else to the layout's focused window, and from each to a menu that hangs from
//! it. A popup that types into the focused window gets keys without that, and so do its menus. A press beside an open menu or
//! popup closes it and goes no further.

mod behind;
mod cursor;
mod fingers;
mod holder;
mod keymaps;
mod layout_text;
mod silent;
pub(crate) mod tablet;
mod text_input;
mod theme;
mod typed;

use std::collections::{BTreeMap, BTreeSet};

use dwerg_layout::{Edges, OutputId, Point, View, WindowId};
use dwerg_settings::Button;
use smithay::{
    backend::input::{ButtonState, InputTime, KeyState},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::{KeyboardHandle, KeyboardSource, LedState},
        pointer::{AxisFrame, ButtonEvent, CursorImageStatus, MotionEvent, PointerHandle},
        touch::{GrabStartData, TouchGrab, TouchHandle},
    },
    reexports::wayland_server::{DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::{SERIAL_COUNTER, Serial},
    wayland::{cursor_shape::CursorShapeManagerState, pointer_gestures::PointerGesturesState},
};

use crate::{
    State,
    access::Access,
    desktop::Hand,
    input::hotkeys::{Down, is_shells},
    lock,
    surface::{root_of, takes_input},
    wm::shape,
};
pub use keymaps::layout_process;
use typed::Hears;

pub(crate) use fingers::slot;
pub(crate) use holder::Holder;

/// `KEY_ESC` of `linux/input-event-codes.h`.
const ESCAPE: u32 = 1;
/// XKB counts keys from 8.
pub(crate) const XKB_KEYS: u32 = 8;

/// What a hand has below it.
pub(crate) enum Below {
    /// A surface that takes input, and the point in it.
    Surface(WlSurface, Point),
    /// The border of a window, which pulls these sides.
    Border(WindowId, Edges),
    /// The title bar of a window, and the button there.
    Bar(WindowId, Option<Button>),
}

/// Presses, keys and fingers that all went to one client.
pub(crate) struct Pressed {
    /// Those that heard of it. None when it was the empty desktop, and several for a hotkey that they all have.
    pub clients: Vec<ClientId>,
    pub first: Serial,
    pub last: Serial,
    /// No menu of a window has opened for it yet.
    opens_menu: bool,
}

/// The one seat.
pub struct Seats {
    state: SeatState<State>,
    seat: Seat<State>,
    /// On the desktop.
    pointer: Point,
    /// Where it was when the button went down that a surface has it by.
    pressed_at: Point,
    player: Option<WindowId>,
    /// The surface that was under the pointer last and the point in it, or that there was none, so that a frame in which
    /// nothing moved below it is not a movement. None when the pointer itself moved.
    sent: Option<Option<(WlSurface, Point)>>,
    /// Something may have moved below the pointer.
    moved_below: bool,
    /// Buttons whose press a surface may have heard of.
    pressed_buttons: BTreeSet<u32>,
    /// Buttons and fingers whose press closed something, or began a drag, and whose release nobody hears of either.
    swallowed_buttons: BTreeSet<u32>,
    swallowed_fingers: BTreeSet<u32>,
    /// The fingers that are down.
    fingers: BTreeMap<u32, fingers::Down>,
    pinch: Option<fingers::Pinch>,
    /// Keys whose press the focused surface did not hear of.
    taken_keys: BTreeSet<u32>,
    /// Non-modifiers pressed on the shell or lock, until release or a change of focus.
    shell_keys: BTreeSet<u32>,
    game_super: Option<(u32, Serial, InputTime)>,
    /// The client that got the last press, until the keyboard goes to somebody else.
    used: Option<ClientId>,
    /// The last of all presses, with those before it.
    pressed: Option<Pressed>,
    /// What would have the keyboard without a menu.
    below_menus: Option<WlSurface>,
    cursor: cursor::Cursor,
    /// The border that the pointer is on, and shows.
    border: Option<Edges>,
    behind: behind::Behind,
    tablets: tablet::Tablets,
    typed: typed::Typed,
    _text_input: text_input::Manager,
    _gestures: PointerGesturesState,
    _shapes: CursorShapeManagerState,
}

impl Seats {
    /// Whether a button or a finger is down.
    pub(crate) fn are_down(&self) -> bool {
        let buttons = !self.pressed_buttons.is_empty() || !self.swallowed_buttons.is_empty();
        buttons || self.tablets.are_pressed() || !self.fingers.is_empty() || !self.swallowed_fingers.is_empty()
    }

    pub(crate) fn new(display: &DisplayHandle, shows_pointer: bool, access: &Access) -> Self {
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
            pressed_at: Point::default(),
            player: None,
            sent: None,
            moved_below: false,
            pressed_buttons: BTreeSet::new(),
            swallowed_buttons: BTreeSet::new(),
            swallowed_fingers: BTreeSet::new(),
            fingers: BTreeMap::new(),
            pinch: None,
            taken_keys: BTreeSet::new(),
            shell_keys: BTreeSet::new(),
            game_super: None,
            used: None,
            pressed: None,
            below_menus: None,
            cursor: cursor::Cursor::new(shows_pointer),
            border: None,
            behind: behind::Behind::default(),
            typed: typed::Typed::new(display, access),
            tablets: tablet::Tablets::new(display),
            _gestures: PointerGesturesState::new::<State>(display),
            _shapes: CursorShapeManagerState::new::<State>(display),
        }
    }
}

impl Seats {
    pub(crate) fn seat(&self) -> &Seat<State> {
        &self.seat
    }

    pub(crate) fn pointer_handle(&self) -> Option<PointerHandle<State>> {
        self.seat.get_pointer()
    }

    pub(crate) fn touch_handle(&self) -> Option<TouchHandle<State>> {
        self.seat.get_touch()
    }

    pub(crate) fn keyboard_handle(&self) -> Option<KeyboardHandle<State>> {
        self.seat.get_keyboard()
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

    pub(crate) fn output_at(&self, at: Point) -> Option<OutputId> {
        let on = |id: &OutputId| self.outputs.rect(*id).is_some_and(|rect| rect.contains(at));
        let ids = self.outputs.ids();
        ids.iter().copied().find(on).or_else(|| ids.first().copied())
    }

    pub(crate) fn is_on_output(&self, at: Point) -> bool {
        self.outputs.ids().into_iter().any(|id| self.outputs.rect(id).is_some_and(|rect| rect.contains(at)))
    }

    /// The surface that takes input at a point of the desktop, and the point in it.
    pub(crate) fn under(&self, at: Point) -> Option<(WlSurface, Point)> {
        match self.found_at(at)? {
            Below::Surface(surface, point) => Some((surface, point)),
            Below::Border(..) | Below::Bar(..) => None,
        }
    }

    /// What takes input at a point of the desktop.
    pub(crate) fn found_at(&self, at: Point) -> Option<Below> {
        let output = self.output_at(at)?;
        let origin = self.outputs.rect(output)?;
        let surfaces = self.surfaces.by_node();
        let takes = |node, point| {
            let Some((root, shown)) = surfaces.get(&node) else {
                return self.framed_at(node, point).is_some_and(|below| match below {
                    Below::Border(window, _) | Below::Bar(window, _) => !self.is_towed(window),
                    Below::Surface(..) => true,
                });
            };
            let base = self.xdg.base(root);
            // One that is minimized is still seen on its way.
            let is_there =
                self.xdg.window(&base).is_none_or(|id| self.desktop.layout().is_shown(id) && !self.is_towed(id));
            takes_input(&shown.surface, shown.at(point))
                && is_there
                && self.modal_lets(&base)
                && !self.shell_ignores_pointer(&base)
                && !self.is_cursor(root)
                && !self.is_icon(root)
        };
        let (now, at) = (self.now(), Point::new(at.x - origin.x, at.y - origin.y));
        // What is drawn is what takes input.
        let frame = match self.locked_nodes(output) {
            Some(nodes) => self.scene.sample_from(output, now, &nodes, lock::PLAIN),
            None => self.scene.sample(output, now),
        };
        let (node, point) = self.scene.hit_in(&frame?, at, takes)?;
        let Some((root, shown)) = surfaces.get(&node) else {
            return self.framed_at(node, point);
        };
        let point = match self.unfolded_corner(root) {
            Some(corner) => Point::new(at.x - corner.x - shown.corner().x, at.y - corner.y - shown.corner().y),
            None => shown.at(point),
        };
        Some(Below::Surface(shown.surface.clone(), point))
    }

    /// The border or the title bar of a window at a point, for a hand that nothing else has.
    pub(crate) fn frame_below(&self, at: Point) -> Option<Below> {
        let found = match self.found_at(at)? {
            Below::Surface(surface, point) => {
                let id = self.xdg.steam_bar(&surface, point)?;
                let window = self.desktop.layout().window(id)?;
                if window.state.fullscreen || self.desktop.view() != View::Desktop {
                    return None;
                }
                Below::Bar(id, None)
            }
            frame => frame,
        };
        let menu = self.typists_menu().is_some() || self.menu().is_some() || self.shell_popup().is_some();
        (!menu && self.pointer_holder().is_none()).then_some(found)
    }

    /// The same, for input that an open menu or popup keeps to its own client.
    fn focus_at(&self, at: Point) -> Option<(WlSurface, Point)> {
        self.under(at).filter(|(surface, _)| self.menus_let(surface))
    }

    /// Whether an open menu or popup leaves input to a surface.
    pub(crate) fn menus_let(&self, surface: &WlSurface) -> bool {
        let holder = self.typists_menu().or_else(|| self.menu()).or_else(|| self.shell_popup());
        let same = |holder: &WlSurface| surface.id().same_client_as(&holder.id());
        let is_let = self.is_locked() || holder.is_none_or(same) || self.shell_typist().is_some_and(same);
        is_let || self.is_method_popup(&root_of(surface)) || self.is_input_panel(&root_of(surface))
    }

    /// The pointer moved to a place on the desktop.
    pub(crate) fn pointer_moved(&mut self, to: Point) {
        let from = self.pointer();
        self.set_pointer(to);
        if self.pointer_holds() {
            self.drag_moved(to);
        }
        if let Some(id) = self.seats.player {
            self.drag_player(id, Holder::Button(0x110), self.seats.pressed_at, to);
        }
        if self.pointer_has_window() {
            self.window_dragged_by_pointer(from, to);
        }
        self.pointer_drags(to);
        self.pointer_came();
        self.focus_follows(from, to);
    }

    /// The desktop puts the pointer somewhere, and what that holds stays where it is.
    pub(crate) fn pointer_put(&mut self, to: Point) {
        self.set_pointer(to);
        self.pointer_came();
    }

    fn pointer_came(&mut self) {
        self.seats.sent = None;
        // At once: an app that draws a line needs every one of these.
        self.refresh_pointer();
        self.look_below_pointer();
        self.wake_cursor(true);
    }

    /// Has the pointer at a place, and says whether it was at another one.
    pub(crate) fn set_pointer(&mut self, to: Point) -> bool {
        let before = self.output_in_use();
        let moves = std::mem::replace(&mut self.seats.pointer, to) != to;
        if self.output_in_use() != before {
            self.output_in_use_changed();
        }
        moves
    }

    /// Looks for what is below the pointer again as if it had just come.
    pub(crate) fn forget_below_pointer(&mut self) {
        self.seats.sent = None;
        self.seats.moved_below = true;
    }

    /// Whether this hand has something that it can take through the overview. A window stays on the desktop.
    fn carries(&self, holder: Holder) -> bool {
        self.holds(holder) && !self.holds_window(holder)
    }

    /// Whether a key, a button or a finger is down beside this key. The one that carries something has no part in it.
    pub(crate) fn holds_beside(&self, key: u32) -> bool {
        let seats = &self.seats;
        let keys = seats.keyboard_handle().map(|keyboard| keyboard.pressed_keys()).unwrap_or_default();
        let buttons = seats.pressed_buttons.iter().chain(&seats.swallowed_buttons);
        let fingers = seats.fingers.keys().chain(&seats.swallowed_fingers);
        keys.iter().any(|other| other.raw() != key + XKB_KEYS)
            || buttons.copied().any(|button| !self.carries(Holder::Button(button)))
            || fingers.copied().any(|finger| !self.carries(Holder::Finger(slot(finger))))
            || seats.tablets.are_pressed() && (!self.pointer_holds() || self.pointer_has_window())
    }

    /// Whether a button is down that nothing is carried with.
    pub(crate) fn has_button_down(&self) -> bool {
        let seats = &self.seats;
        let is_down = !(seats.pressed_buttons.is_empty() && seats.swallowed_buttons.is_empty());
        is_down && (!self.pointer_holds() || self.pointer_has_window())
    }

    /// Whether any button, finger or pen is down.
    pub(crate) fn has_hand_down(&self) -> bool {
        let seats = &self.seats;
        let hands = [&seats.pressed_buttons, &seats.swallowed_buttons, &seats.swallowed_fingers];
        hands.iter().any(|down| !down.is_empty()) || !seats.fingers.is_empty() || seats.tablets.are_pressed()
    }

    /// Whether a button, a finger or a pen is down that went down on this surface.
    pub(crate) fn is_pressed_on(&self, root: &WlSurface) -> bool {
        let is_there = |on: Option<&WlSurface>| on.is_some_and(|on| root_of(on) == *root);
        let pointer = self.seats.pointer_handle().and_then(|pointer| pointer.current_focus());
        !self.seats.pressed_buttons.is_empty() && is_there(pointer.as_ref())
            || self.seats.fingers.values().any(|down| is_there(down.on.as_ref()))
            || is_there(self.seats.tablets.drawn_on())
    }

    /// Something under the pointer may be somewhere else. What it is on now is looked for once in each turn of the event
    /// loop, since that goes through all of the scene, and every commit of every client asks for it.
    pub(crate) fn refresh_pointer(&mut self) {
        self.seats.moved_below = true;
        // What it was on is gone from the picture. By the end of the turn its surface can be gone as well, and then it is
        // too late to tell it that the pointer left.
        let on = self.seats.sent.as_ref().and_then(Option::as_ref);
        if on.is_some_and(|(surface, _)| !self.surfaces.has_tree(&root_of(surface))) {
            self.look_below_pointer();
        }
    }

    /// Looks for what is under the pointer when that may have changed. At the end of a turn, and before anything that goes
    /// to what is under it.
    pub(crate) fn look_below_pointer(&mut self) {
        self.lay_committed();
        if !std::mem::take(&mut self.seats.moved_below) {
            return;
        }
        // An X11 app looks for what is there when it hears of the pointer.
        let x11_drags = self.x11_drags();
        if x11_drags {
            self.look_below_drag();
        }
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let held = self.held_pointer();
        let at = self.seats.pointer;
        // No surface hears of the pointer while something is carried.
        let carries = self.drags() || self.has_window() || self.has_preview();
        let under = held.or_else(|| self.focus_at(at).filter(|_| !carries));
        let (border, button) = match if under.is_none() && !carries { self.frame_below(at) } else { None } {
            Some(Below::Border(_, sides)) => (Some(sides), None),
            Some(Below::Bar(window, button)) => (None, button.map(|button| (window, button))),
            _ => (None, None),
        };
        self.over_button(button);
        if std::mem::replace(&mut self.seats.border, border).is_some() && border.is_none() && !carries {
            self.set_cursor(CursorImageStatus::default_named());
        }
        self.hover(under.as_ref().and_then(|(surface, point)| self.preview_of(surface, *point)));
        let seen = under.filter(|(surface, _)| !self.is_preview(surface));
        let tool = self.below_tool(at, seen.as_ref());
        let under = seen.clone().filter(|_| tool.is_none());
        if self.seats.sent.as_ref() != Some(&seen) {
            self.seats.sent = Some(seen);
            self.place_tool(at, tool);
            // A pointer that is locked goes nowhere, whatever becomes of the surface below it.
            let stays = !self.borrows_pointer()
                && self.pointer_is_locked()
                && under.as_ref().map(|(surface, _)| surface) == pointer.current_focus().as_ref();
            if !stays {
                self.send_motion(&pointer, at, under.clone());
            }
        }
        if let Some(sides) = border {
            self.set_cursor(CursorImageStatus::Named(shape(sides)));
        }
        self.look_at_hold(under.as_ref().map(|(surface, inside)| (surface, *inside)));
        if !x11_drags {
            // After the pointer has left the surface that it was taken from.
            self.look_below_drag();
        }
        self.look_at_x11_pointer();
    }

    fn send_motion(&mut self, pointer: &PointerHandle<Self>, at: Point, under: Option<(WlSurface, Point)>) {
        if self.borrows_pointer() {
            return self.panel_motion(under);
        }
        let grabbed = pointer.grab_start_data().and_then(|start| start.focus).map(|(surface, _)| surface);
        let (location, focus) = self.hand_for(at, under, grabbed.as_ref());
        let event = MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time: self.input_time() };
        self.send_place(pointer, focus, event);
    }

    /// The window whose preview in the overview a surface is, or the label of that.
    pub(crate) fn preview_of(&self, surface: &WlSurface, point: Point) -> Option<WindowId> {
        if self.desktop.view() == View::Desktop {
            return None;
        }
        let (root, point) = self.surfaces.in_root(surface, point)?;
        let window = self.xdg.window(&root).or_else(|| self.labelled(&root, point))?;
        if self.over_search(window) {
            return None;
        }
        Some(self.desktop.layout().whole_of(window))
    }

    /// A press at a point of the desktop, before anybody hears of it. False when it closed something and is over with that.
    fn press(&mut self, at: Point, hand: Hand) -> bool {
        if self.is_locked() {
            self.seats.used = None;
            self.lock_used();
            self.lock_pressed(self.output_at(at));
            return true;
        }
        // What holds the pointer gets the press, whatever is drawn there.
        let held = if matches!(hand, Hand::Button(_)) && !self.game_panel.active() {
            self.pointer_holder().cloned()
        } else {
            None
        };
        let found = self.found_at(at);
        // Choosing from what an input method shows leaves the field and everything around it as it is.
        if held.is_none()
            && matches!(&found, Some(Below::Surface(on, _)) if self.is_method_popup(&root_of(on)) || self.is_input_panel(&root_of(on)))
        {
            return true;
        }
        // Touching an already focused entry does not re-enable GPUI's text input.
        if matches!(hand, Hand::Finger(_))
            && matches!(&found, Some(Below::Surface(on, _)) if is_shells(on) && Some(on) == self.keyboard_focus().as_ref())
            && self.text_field().is_some()
        {
            self.tell_field(true);
        }
        let tab = match &found {
            Some(Below::Bar(id, None)) if held.is_none() => Some(*id),
            _ => None,
        };
        let (under, border) = match (held, found) {
            (Some(held), _) => (Some(held), None),
            (None, Some(Below::Surface(surface, _))) => (Some(surface), None),
            (None, Some(Below::Border(window, _) | Below::Bar(window, _))) => (None, self.xdg.surface(window).cloned()),
            (None, None) => (None, None),
        };
        let root = under.as_ref().map(|surface| self.xdg.base(&root_of(surface))).or(border);
        let client = root.as_ref().and_then(Resource::client).map(|client| client.id());
        self.pressed_beside_x11(root.as_ref());
        // A press beside a menu leaves what the menu hangs from. The popup that types is an exception, so that one press is
        // enough to be back in the app.
        let typists = self.typists_menu().is_some();
        let mut closed = self.is_beside_menus(under.as_ref()) && self.dismiss_menus(typists);
        if typists || !closed {
            closed |= self.shell_pressed(root.as_ref());
        }
        if closed {
            if let Some(pressed) = &mut self.seats.pressed {
                pressed.opens_menu = false;
            }
            self.refresh_focus();
            self.refresh_pointer();
            self.redraw_all();
            return false;
        }
        if self.overview_pressed(root.as_ref(), at, hand) {
            return false;
        }
        if tab.is_some_and(|id| self.restore_player(id)) {
            return false;
        }
        self.pressed_on(root.as_ref());
        self.layer_pressed(root.as_ref());
        self.seats.used = client;
        if root.as_ref() != self.shell_typist() {
            self.hears_else();
        }
        true
    }

    /// A button of the pointer went down or up, with its number from `linux/input-event-codes.h`.
    pub(crate) fn pointer_button(&mut self, button: u32, pressed: bool) {
        self.seats.player = None;
        let (down, serial) = (Down::Button(button), SERIAL_COUNTER.next_serial());
        if if pressed { self.sets_off_hotkey(down, serial) } else { self.ends_hotkey(down, serial) } {
            return;
        }
        self.look_below_pointer();
        if !pressed {
            self.hand_rests();
        }
        let Some(pointer) = self.seats.pointer_handle() else { return };
        if !pressed && self.holds(Holder::Button(button)) {
            self.seats.swallowed_buttons.remove(&button);
            let hears = self.x11_drags();
            self.drop_drag();
            if !hears {
                return;
            }
        } else if !pressed && self.holds_window(Holder::Button(button)) {
            self.seats.swallowed_buttons.remove(&button);
            return self.drop_window();
        } else if pressed && self.holds_window(Holder::Keys) {
            self.seats.swallowed_buttons.insert(button);
            return self.drop_window();
        } else if pressed && (self.drags() || self.has_window()) {
            self.seats.swallowed_buttons.insert(button);
            return;
        }
        // What was pressed on before keeps the pointer until all buttons are up.
        let begins = pressed && !pointer.is_grabbed();
        if begins && !self.press(self.seats.pointer, Hand::Button(button)) {
            self.seats.swallowed_buttons.insert(button);
            return;
        }
        if begins
            && !self.game_panel.active()
            && let Some(root) = pointer.current_focus()
        {
            self.frames.game_press(&root, self.now());
        }
        if begins && (self.window_grabbed(button) || self.menu_pressed(Hand::Button(button), self.seats.pointer)) {
            self.seats.swallowed_buttons.insert(button);
            return;
        }
        if !pressed && self.seats.swallowed_buttons.remove(&button) {
            self.bar_released(Hand::Button(button), Some(self.seats.pointer));
            self.overview_released(Hand::Button(button));
            return;
        }
        if pressed {
            self.seats.pressed_buttons.insert(button);
        } else {
            self.seats.pressed_buttons.remove(&button);
        }
        if begins && button == 0x110 {
            self.seats.player = self.player_at(self.pointer());
        }
        self.send_button(&pointer, button, pressed);
        if !pressed {
            self.seats.sent = None;
            self.refresh_pointer();
        }
    }

    fn send_button(&mut self, pointer: &PointerHandle<Self>, button: u32, pressed: bool) {
        let event = ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time: self.input_time(),
            button,
            state: if pressed { ButtonState::Pressed } else { ButtonState::Released },
        };
        if pressed && !pointer.is_grabbed() {
            self.seats.pressed_at = self.pointer();
        }
        if self.borrows_pointer() {
            return self.panel_button(&event);
        }
        pointer.button(self, &event);
        pointer.frame(self);
        if pressed {
            self.note_touch(pointer.current_focus().as_ref(), event.serial);
        }
    }

    /// A button or a finger went down.
    fn note_touch(&mut self, on: Option<&WlSurface>, serial: Serial) {
        self.typing_ends();
        self.note_press(on, serial);
        self.app_acted_on(on, false);
    }

    fn note_press(&mut self, on: Option<&WlSurface>, last: Serial) {
        self.preview.press = on.cloned().map(|surface| (surface, last));
        self.app_used(on);
        if let Some(window) = on.and_then(|on| self.xdg.window(&self.base_of(on))) {
            self.app_was_used(window);
        }
        self.note_use(on.and_then(Resource::client).map(|client| client.id()).into_iter().collect(), last);
    }

    /// The clients heard of the press with this serial.
    pub(crate) fn note_use(&mut self, clients: Vec<ClientId>, last: Serial) {
        let before = self.seats.pressed.as_ref().filter(|before| before.clients == clients);
        let first = before.map_or(last, |before| before.first);
        self.clients_were_used(&clients);
        self.seats.pressed = Some(Pressed { clients, first, last, opens_menu: true });
    }

    /// What the user did last. Not a press that closed something of the desktop's, and not a key that a popup borrowed.
    pub(crate) fn pressed(&self) -> Option<&Pressed> {
        self.seats.pressed.as_ref()
    }

    /// Whether a client was pressed on last, and the serial it gives is of that.
    pub(crate) fn was_pressed_on(&self, client: &ClientId, serial: Serial) -> bool {
        let pressed = self.pressed().filter(|pressed| pressed.clients.contains(client));
        pressed.is_some_and(|pressed| serial.is_no_older_than(&pressed.first))
    }

    /// Whether a client can have the menu of its window for the press of this serial, or a popup of the shell that types into
    /// it. That is the last press, and good for one of them.
    pub(crate) fn take_press_for_menu(&mut self, client: &ClientId, serial: Serial) -> bool {
        let pressed = self.seats.pressed.as_mut().filter(|pressed| pressed.clients.contains(client));
        let fits =
            |pressed: &mut Pressed| serial.is_no_older_than(&pressed.last) && std::mem::take(&mut pressed.opens_menu);
        pressed.is_some_and(fits)
    }

    /// A button came up that no finger let go of. What the desktop would do for a click or a drop is not done.
    pub(crate) fn button_lost(&mut self, button: u32) {
        if self.holds(Holder::Button(button)) || self.holds_window(Holder::Button(button)) {
            self.empty_hands();
        }
        self.overview_press_cancelled(|hand| hand == Hand::Button(button));
        self.bar_press_cancelled();
        self.pointer_button(button, false);
    }

    /// The buttons that are down have nothing to do with a surface any more, and nobody hears when they are let go. For
    /// when the pointer is on none.
    pub(crate) fn swallow_buttons(&mut self) {
        self.seats.player = None;
        let Some(pointer) = self.seats.pointer_handle() else { return };
        for button in std::mem::take(&mut self.seats.pressed_buttons) {
            self.send_button(&pointer, button, false);
            self.seats.swallowed_buttons.insert(button);
        }
    }

    /// A wheel turned, or two fingers moved.
    pub(crate) fn pointer_axis(&mut self, frame: AxisFrame) {
        if self.borrows_pointer() {
            return;
        }
        self.drag_scrolls(frame.axis);
        let Some(pointer) = self.seats.pointer_handle() else { return };
        self.send_scroll(&pointer, frame);
    }

    /// A key went down or up, with its number from `linux/input-event-codes.h`. Says whether its press did something of the
    /// desktop's own.
    pub(crate) fn key(&mut self, key: u32, pressed: bool) -> bool {
        let Some(keyboard) = self.seats.keyboard_handle() else { return false };
        let code = (key + XKB_KEYS).into();
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        if !pressed {
            self.seats.shell_keys.remove(&key);
            self.key_was_let_go(key);
            self.ends_hotkey(Down::Key(key), serial);
        } else if self.is_locked() {
            self.lock_used();
        }
        let deferred = self.seats.game_super.take_if(|(held, ..)| pressed || *held == key);
        let ended = pressed
            && (self.key_woke(key)
                || self.is_for_what_went()
                || self.key_goes_through(key)
                || key == ESCAPE && (self.escapes() || self.escapes_x11_menu())
                || self.key_moves_window(key)
                || self.key_is_bound(key)
                || self.sets_off_hotkey(Down::Key(key), serial)
                || key == ESCAPE && self.leave_overview());
        if let Some((held, down, at)) = deferred
            && !ended
            && !self.borrows_keys()
            && self.seats.taken_keys.remove(&held)
        {
            keyboard.input_forward_bypassing_grab(self, (held + XKB_KEYS).into(), KeyState::Pressed, down, at, true);
        }
        // A release goes where the press went.
        let taken = if pressed { ended || self.borrows_keys() } else { self.seats.taken_keys.remove(&key) };
        if !taken {
            if pressed {
                self.hears_else();
                self.note_press(keyboard.current_focus().as_ref(), serial);
                self.preview_key(key);
            }
            let hears = self.who_hears(key, pressed);
            if hears == Hears::App {
                self.reads_by_seat();
                if pressed && let Some(root) = keyboard.current_focus() {
                    self.frames.game_press(&root, self.now());
                }
            }
            let typed = keyboard.input_intercept(KeyboardSource::MAIN, self, code, state, |_, modifiers, key| {
                (key.modified_sym(), *modifiers)
            });
            let Some((typed, changed)) = typed else { return false };
            if hears != Hears::App {
                self.seats.typed.holds |= changed;
            }
            if pressed
                && !typed.0.is_modifier_key()
                && (self.is_locked()
                    || self.x11_menu_has_keys()
                    || keyboard.current_focus().as_ref().is_some_and(is_shells))
            {
                self.seats.shell_keys.insert(key);
            }
            match hears {
                Hears::Method => {
                    self.keep_key(key, pressed, typed);
                    keyboard.input_forward(self, code, state, serial, time, changed);
                }
                Hears::App => keyboard.input_forward_bypassing_grab(self, code, state, serial, time, changed),
                Hears::Nobody => self.reads_by_seat(),
            }
            if pressed {
                self.key_typed(typed.0, typed.1);
            }
            self.look_at_layout();
            self.look_at_num_lock();
            self.look_at_held();
            return false;
        }
        if pressed {
            self.typing_ends();
            self.seats.taken_keys.insert(key);
        }
        let typed = keyboard.input_intercept(KeyboardSource::MAIN, self, code, state, |_, modifiers, key| {
            (key.modified_sym(), *modifiers)
        });
        // The app does not hear of the key, and has to know what is held with the next one that it does hear of. While a
        // popup has borrowed the keys that waits until it gives them back.
        if typed.is_some_and(|(_, changed)| changed) && !self.borrows_keys() && self.seats.game_super.is_none() {
            keyboard.advertise_modifier_state(self);
        }
        self.look_at_layout();
        self.look_at_num_lock();
        self.look_at_held();
        if let Some(((sym, modifiers), _)) = typed.filter(|_| !ended) {
            self.borrowed_key(code, sym, modifiers, pressed);
        }
        ended
    }

    /// Escape takes away what is held. An X11 app that drags has to end that as well, and hears of the key.
    fn escapes(&mut self) -> bool {
        let hears = self.x11_drags();
        self.empty_hands() && !hears
    }

    // Only the following key can tell whether Super belongs to the panel or the game.
    pub(crate) fn defer_game_super(&mut self, key: u32) {
        self.seats.game_super = Some((key, SERIAL_COUNTER.next_serial(), self.input_time()));
    }

    pub(crate) fn release_game_keys(&mut self) {
        self.seats.game_super = None;
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        for code in keyboard.pressed_keys() {
            self.release_key(&keyboard, code.raw().saturating_sub(XKB_KEYS));
        }
    }

    // Smithay includes forwarded presses in wl_keyboard.enter until it forwards their releases.
    fn release_key(&mut self, keyboard: &KeyboardHandle<Self>, key: u32) {
        if self.seats.taken_keys.insert(key) {
            self.seats.typed.to_app.remove(&key);
            keyboard.input_forward_bypassing_grab(
                self,
                (key + XKB_KEYS).into(),
                KeyState::Released,
                SERIAL_COUNTER.next_serial(),
                self.input_time(),
                false,
            );
        }
    }

    /// The surface that has the keyboard.
    pub(crate) fn keyboard_focus(&self) -> Option<WlSurface> {
        self.seats.keyboard_handle()?.current_focus()
    }

    /// The client that got the last press, unless the keyboard went to somebody else since.
    pub(crate) fn last_used(&self) -> Option<&ClientId> {
        self.seats.used.as_ref()
    }

    /// Gives the keyboard to whom it belongs now.
    pub(crate) fn refresh_focus(&mut self) {
        self.look_at_place_of_held();
        self.leave_covered_layer();
        self.layout_follows_window();
        let window = || self.xdg.surface(self.desktop.layout().focus()?).cloned();
        let locked = self.is_locked();
        let below = self.shell_focus();
        let has_shell = below.is_some();
        let below = if locked { below } else { below.or_else(|| self.layer_focus()).or_else(window) };
        if self.seats.below_menus != below {
            self.seats.below_menus.clone_from(&below);
            self.seats.used = None;
            self.dismiss_menus(false);
        }
        let old = if locked || has_shell { None } else { self.x11_menu_focus(below.as_ref()) };
        let below = old.or(below);
        let menu = self.menu().filter(|_| !locked).cloned();
        // The switcher needs the seat focus for AT-SPI, even though the compositor handles its keys.
        let focus = if self.is_switching() {
            self.held_open()
                .and_then(|name| self.switcher_surface(name))
                .filter(|surface| self.switcher_node().is_some_and(|node| self.shell_node(surface) == Some(node)))
                .cloned()
        } else {
            menu.or(below)
        };
        let focus = focus.filter(Resource::is_alive);
        if let Some(keyboard) = self.seats.keyboard_handle()
            && keyboard.current_focus() != focus
        {
            self.seats.game_super = None;
            for key in std::mem::take(&mut self.seats.shell_keys) {
                // An input method keeps its own keys unless they were replayed after it stopped answering.
                if self.seats.typed.to_app.contains(&key) {
                    self.release_key(&keyboard, key);
                }
            }
            self.leaves_typed();
            keyboard.set_focus(self, focus.clone(), SERIAL_COUNTER.next_serial());
            self.field_changed();
        }
        self.x11_focus(focus.as_ref());
        self.game_focus_changed();
        self.refresh_pointer();
    }

    pub(crate) fn input_time(&self) -> InputTime {
        InputTime::from_micros(self.hand_time().since_start().as_micros() as u64)
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seats.state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        self.offer_selections(seat, focused);
    }

    fn led_state_changed(&mut self, _: &Seat<Self>, state: LedState) {
        self.show_leds(state);
    }

    fn cursor_image(&mut self, _: &Seat<Self>, image: CursorImageStatus) {
        if let CursorImageStatus::Surface(surface) = &image
            && self.is_locked()
            && !self.is_locks(surface)
        {
            return;
        }
        if let CursorImageStatus::Surface(surface) = &image {
            // Xwayland has one for as long as it runs.
            self.scale_of_x11(surface);
        }
        self.set_cursor(image);
    }

    fn touch_down_grab(&mut self, start: GrabStartData<Self>) -> impl TouchGrab<Self> {
        fingers::EachItsOwn::new(start)
    }
}
