//! Fingers: on a screen, and three or more on a touchpad.

use dwerg_layout::Point;
use smithay::{
    backend::input::TouchSlot,
    input::{
        pointer::{GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, PointerHandle},
        touch::{DownEvent, MotionEvent, TouchHandle, UpEvent},
    },
    utils::SERIAL_COUNTER,
};

use crate::{State, shell::Holder};

impl State {
    /// A finger was put on a screen, at a place on the desktop. The number is its own until it is lifted. Beside an open
    /// menu it closes that, as a press of the pointer does.
    pub fn touch_down(&mut self, finger: u32, at: Point) {
        let Some(touch) = self.touch() else { return };
        // What the first finger was put on has the others as well.
        if !touch.is_grabbed() && !self.press(at) {
            self.seats.swallowed_fingers.insert(finger);
            return;
        }
        // Smithay subtracts the second value from the finger's place, which has to give the point in the surface.
        let focus = self.focus_at(at).map(|(surface, inside)| (surface, (at.x - inside.x, at.y - inside.y).into()));
        let event = DownEvent {
            slot: slot(finger),
            location: (at.x, at.y).into(),
            serial: SERIAL_COUNTER.next_serial(),
            time: self.input_time(),
        };
        touch.down(self, focus, &event);
        touch.frame(self);
    }

    /// A finger moved on a screen. The surface it was put on hears of it, wherever it is now.
    pub fn touch_moved(&mut self, finger: u32, to: Point) {
        if self.holds(Holder::Finger(slot(finger))) {
            return self.drag_moved(to);
        }
        let Some(touch) = self.touch() else { return };
        let event = MotionEvent { slot: slot(finger), location: (to.x, to.y).into(), time: self.input_time() };
        touch.motion(self, None, &event);
        touch.frame(self);
    }

    /// A finger was lifted from a screen.
    pub fn touch_up(&mut self, finger: u32) {
        let Some(touch) = self.touch() else { return };
        if self.seats.swallowed_fingers.remove(&finger) {
            return;
        }
        if self.holds(Holder::Finger(slot(finger))) {
            self.drop_drag();
        }
        let event = UpEvent { slot: slot(finger), serial: SERIAL_COUNTER.next_serial(), time: self.input_time() };
        touch.up(self, &event);
        touch.frame(self);
    }

    /// The fingers on a screen turned out to mean something else, a gesture of the desktop for example.
    pub fn touch_cancelled(&mut self) {
        self.cancel_drag();
        self.seats.swallowed_fingers.clear();
        if let Some(touch) = self.touch() {
            touch.cancel(self);
        }
    }

    /// This many fingers, three or more, began to move together on the touchpad.
    pub fn swipe_begun(&mut self, fingers: u32) {
        let Some(pointer) = self.hand() else { return };
        let event = GestureSwipeBeginEvent { serial: SERIAL_COUNTER.next_serial(), time: self.input_time(), fingers };
        pointer.gesture_swipe_begin(self, &event);
    }

    /// They moved on by this much, in logical pixels.
    pub fn swipe_moved(&mut self, by: Point) {
        let Some(pointer) = self.hand() else { return };
        let event = GestureSwipeUpdateEvent { time: self.input_time(), delta: (by.x, by.y).into() };
        pointer.gesture_swipe_update(self, &event);
    }

    /// They were lifted, or one more came down and it is no swipe any more.
    pub fn swipe_ended(&mut self, cancelled: bool) {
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

fn slot(finger: u32) -> TouchSlot {
    Some(finger).into()
}
