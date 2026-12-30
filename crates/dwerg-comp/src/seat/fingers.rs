//! Fingers: on a screen, and three or more on a touchpad.

use dwerg_layout::{OutputId, Point, WindowId};
use smithay::{
    backend::input::TouchSlot,
    input::{
        pointer::{GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, PointerHandle},
        touch::{
            DownEvent, GrabStartData, MotionEvent, OrientationEvent, ShapeEvent, TouchGrab, TouchHandle,
            TouchInnerHandle, UpEvent,
        },
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, SERIAL_COUNTER, Serial},
};

use super::{Below, Holder};
use crate::{
    State,
    desktop::{Hand, Swiped},
};

/// A finger that is on a screen.
pub(super) struct Down {
    serial: Serial,
    player: Option<WindowId>,
    /// Where on the desktop it was put.
    at: Point,
    /// The surface that was there.
    pub on: Option<WlSurface>,
}

pub(super) struct Pinch {
    id: WindowId,
    fingers: [u32; 2],
    points: [Point; 2],
    start: f64,
}

fn span([a, b]: [Point; 2]) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

impl State {
    /// A finger was put on a screen, at a place on the desktop. The number is its own until it is lifted. Beside an open
    /// menu it closes that, as a press of the pointer does.
    pub(crate) fn touch_down(&mut self, finger: u32, at: Point) {
        self.look_below_pointer();
        self.wake_cursor(false);
        let Some(touch) = self.touch() else { return };
        self.long_press_ends();
        let alone = self.seats.fingers.is_empty() && self.seats.swallowed_fingers.is_empty();
        if self.seats.pinch.is_some() || !self.press(at, Hand::Finger(finger)) {
            self.seats.swallowed_fingers.insert(finger);
            if alone && self.presses_overview(Hand::Finger(finger)) {
                self.long_press_begins(finger, at);
            }
            return;
        }
        let frame = self.frame_below(at);
        let (location, focus) = self.hand_for(at, self.focus_at(at), None);
        let serial = SERIAL_COUNTER.next_serial();
        let on = focus.as_ref().map(|(surface, _)| surface.clone());
        if alone && on.is_none() && frame.is_none() {
            self.long_press_begins(finger, at);
        }
        let player = self.player_at(at);
        if let Some(id) = player
            && self.seats.fingers.len() == 1
            && let Some((&first, down)) = self.seats.fingers.first_key_value()
            && down.player == player
        {
            let points = [down.at, at];
            let start = span(points);
            if start > 1. && self.pinch_player(id) {
                self.lose_fingers();
                self.seats.swallowed_fingers.extend([first, finger]);
                self.seats.pinch = Some(Pinch { id, fingers: [first, finger], points, start });
                return;
            }
        }
        self.seats.fingers.insert(finger, Down { serial, at, on, player });
        let event = DownEvent { slot: slot(finger), location, serial, time: self.input_time() };
        self.note_touch(focus.as_ref().map(|(surface, _)| surface), serial);
        touch.down(self, focus, &event);
        touch.frame(self);
        match frame {
            Some(Below::Border(window, sides)) => {
                self.take_window(window, Some(sides), Holder::Finger(slot(finger)), at);
            }
            Some(Below::Bar(window, button)) => self.bar_pressed(window, button, Hand::Finger(finger), at),
            _ => {}
        }
    }

    /// A finger moved on a screen. The surface it was put on hears of it, wherever it is now.
    pub(crate) fn touch_moved(&mut self, finger: u32, to: Point) {
        self.long_press_moves(finger, to);
        if let Some(pinch) = &mut self.seats.pinch
            && let Some(index) = pinch.fingers.iter().position(|f| *f == finger)
        {
            pinch.points[index] = to;
            let (id, scale) = (pinch.id, span(pinch.points) / pinch.start);
            return self.scale_player(id, scale);
        }
        if self.seats.fingers.len() == 1
            && let Some(down) = self.seats.fingers.get(&finger)
            && let Some(id) = down.player
        {
            self.drag_player(id, Holder::Finger(slot(finger)), down.at, to);
        }
        let (carries, has_window) =
            (self.holds(Holder::Finger(slot(finger))), self.holds_window(Holder::Finger(slot(finger))));
        if carries {
            self.drag_moved(to);
        }
        if has_window {
            self.window_dragged(to);
        }
        if carries && self.x11_drags() {
            // The app looks for what is there when it hears of this.
            self.look_below_pointer();
        } else if carries || has_window {
            return;
        }
        if self.seats.swallowed_fingers.contains(&finger) {
            return self.overview_dragged(Hand::Finger(finger), to);
        }
        self.bar_moved(Hand::Finger(finger), to);
        let on = self.seats.fingers.get(&finger).and_then(|down| down.on.clone());
        let (location, _) = self.hand_for(to, None, on.as_ref());
        let event = MotionEvent { slot: slot(finger), location, time: self.input_time() };
        self.send_finger(on.as_ref(), event);
    }

    /// A finger was lifted from a screen.
    pub(crate) fn touch_up(&mut self, finger: u32) {
        self.look_below_pointer();
        self.hand_rests();
        self.long_press_ends();
        let Some(touch) = self.touch() else { return };
        let is_known = self.seats.fingers.remove(&finger).is_some();
        if let Some(pinch) = self.seats.pinch.take_if(|pinch| pinch.fingers.contains(&finger)) {
            self.release_player(pinch.id, false);
        }
        if self.seats.swallowed_fingers.remove(&finger) {
            return self.overview_released(Hand::Finger(finger));
        }
        if self.holds(Holder::Finger(slot(finger))) {
            self.drop_drag();
        }
        if self.holds_window(Holder::Finger(slot(finger))) {
            self.drop_window();
        }
        self.bar_released(Hand::Finger(finger), None);
        // One that was cancelled is none of those that the grab of the others counts.
        if !is_known {
            return;
        }
        let event = UpEvent { slot: slot(finger), serial: SERIAL_COUNTER.next_serial(), time: self.input_time() };
        touch.up(self, &event);
        touch.frame(self);
    }

    /// The fingers on a screen turned out to mean something else, a gesture of the desktop for example.
    pub(crate) fn touch_cancelled(&mut self) {
        self.hand_rests();
        self.empty_hands();
        self.seats.swallowed_fingers.clear();
        self.bar_press_cancelled();
        self.overview_press_cancelled(|hand| matches!(hand, Hand::Finger(_)));
        self.lose_fingers();
    }

    /// Displays are about to go, and what a finger or a pen draws there ends.
    pub(crate) fn end_strokes(&mut self, on: &[OutputId]) {
        let goes = |at: Point| self.output_at(at).is_some_and(|output| on.contains(&output));
        let (fingers, tool) = (self.seats.fingers.values().any(|down| goes(down.at)), goes(self.seats.pointer));
        if fingers {
            self.lose_fingers();
        }
        if tool && self.tool_draws() {
            self.tool_goes();
        }
    }

    /// No surface hears of the fingers that are down any more.
    pub(crate) fn lose_fingers(&mut self) {
        self.long_press_ends();
        if let Some(pinch) = self.seats.pinch.take() {
            self.release_player(pinch.id, true);
        }
        self.seats.fingers.clear();
        self.seats.behind.fingers.clear();
        if let Some(touch) = self.touch() {
            touch.cancel(self);
        }
    }

    /// The finger that was put down with a serial, where, and on what.
    pub(crate) fn finger_of(&self, serial: Serial) -> Option<(TouchSlot, Point, Option<&WlSurface>)> {
        let mut fingers = self.seats.fingers.iter();
        fingers.find(|(_, down)| down.serial == serial).map(|(finger, down)| (slot(*finger), down.at, down.on.as_ref()))
    }

    /// A finger that is down on such a surface, by its serial.
    pub(crate) fn finger_on(&self, is_it: impl Fn(&WlSurface) -> bool) -> Option<(Serial, WlSurface)> {
        self.seats.fingers.values().find_map(|down| Some((down.serial, down.on.clone().filter(&is_it)?)))
    }

    /// This many fingers, three or more, began to move together on the touchpad.
    pub(crate) fn swipe_begun(&mut self, fingers: u32, for_app: bool) {
        if for_app {
            self.desktop_swipe_ended(true);
        }
        if for_app || !self.desktop_swipe_begun(fingers) {
            self.tell_swipe(fingers);
        }
    }

    fn tell_swipe(&mut self, fingers: u32) {
        let Some(pointer) = self.hand() else { return };
        let event = GestureSwipeBeginEvent { serial: SERIAL_COUNTER.next_serial(), time: self.input_time(), fingers };
        pointer.gesture_swipe_begin(self, &event);
    }

    /// They moved on by this much, in logical pixels.
    pub(crate) fn swipe_moved(&mut self, by: Point) {
        // As two fingers scroll, and as GNOME has it. An app hears what the fingers did.
        let way = if self.settings.touchpad.natural_scroll { 1. } else { -1. };
        let by = match self.desktop_swipe_moved(Point::new(by.x * way, by.y * way)) {
            Swiped::Desktop => return,
            Swiped::App => by,
            Swiped::AppNow(fingers, so_far) => {
                self.tell_swipe(fingers);
                Point::new(so_far.x * way, so_far.y * way)
            }
        };
        let Some(pointer) = self.hand() else { return };
        let event = GestureSwipeUpdateEvent { time: self.input_time(), delta: (by.x, by.y).into() };
        pointer.gesture_swipe_update(self, &event);
    }

    /// They were lifted, or one more came down and it is no swipe any more.
    pub(crate) fn swipe_ended(&mut self, cancelled: bool) {
        if self.desktop_swipe_ended(cancelled) {
            return;
        }
        let Some(pointer) = self.hand() else { return };
        let event = GestureSwipeEndEvent { serial: SERIAL_COUNTER.next_serial(), time: self.input_time(), cancelled };
        pointer.gesture_swipe_end(self, &event);
    }

    fn touch(&self) -> Option<TouchHandle<Self>> {
        self.seats.touch_handle()
    }

    fn hand(&self) -> Option<PointerHandle<Self>> {
        self.seats.pointer_handle()
    }
}

/// The fingers that are down, each with the surface it was put on. Smithay's own grab gives all of them to the surface
/// of the first, and a palm that rests on the empty desktop would keep the others from every window.
pub(super) struct EachItsOwn {
    start: GrabStartData<State>,
    down: usize,
}

impl EachItsOwn {
    pub fn new(start: GrabStartData<State>) -> Self {
        Self { start, down: 1 }
    }
}

type Focus = Option<(WlSurface, smithay::utils::Point<f64, Logical>)>;

impl TouchGrab<State> for EachItsOwn {
    fn down(&mut self, state: &mut State, touch: &mut TouchInnerHandle<'_, State>, focus: Focus, event: &DownEvent) {
        touch.down(state, focus, event);
        self.down += 1;
    }

    fn up(&mut self, state: &mut State, touch: &mut TouchInnerHandle<'_, State>, event: &UpEvent) {
        touch.up(state, event);
        self.down -= 1;
        if self.down == 0 {
            touch.unset_grab(self, state);
        }
    }

    fn motion(
        &mut self,
        state: &mut State,
        touch: &mut TouchInnerHandle<'_, State>,
        focus: Focus,
        event: &MotionEvent,
    ) {
        touch.motion(state, focus, event);
    }

    fn frame(&mut self, state: &mut State, touch: &mut TouchInnerHandle<'_, State>) {
        touch.frame(state);
    }

    fn cancel(&mut self, state: &mut State, touch: &mut TouchInnerHandle<'_, State>) {
        touch.cancel(state);
        touch.unset_grab(self, state);
    }

    fn shape(&mut self, state: &mut State, touch: &mut TouchInnerHandle<'_, State>, event: &ShapeEvent) {
        touch.shape(state, event);
    }

    fn orientation(&mut self, state: &mut State, touch: &mut TouchInnerHandle<'_, State>, event: &OrientationEvent) {
        touch.orientation(state, event);
    }

    fn start_data(&self) -> &GrabStartData<State> {
        &self.start
    }

    fn unset(&mut self, _: &mut State) {}
}

pub(crate) fn slot(finger: u32) -> TouchSlot {
    Some(finger).into()
}
