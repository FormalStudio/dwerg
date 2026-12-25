//! The one way in for everything that hands do, from whatever device or backend. What counts for all of it alike is asked
//! here: whether Super is still pressed for itself, and whether a held key goes on.

use dwerg_layout::Point;

use super::scroll::Scroll;
use crate::State;

/// Something that the user's hands did. Points are places on the desktop, in logical pixels.
#[derive(Clone, Debug)]
#[allow(missing_docs, reason = "each is what it is called, and the methods that take them say the rest")]
pub enum HandEvent {
    /// A key, by its number from `linux/input-event-codes.h`.
    Key {
        key: u32,
        pressed: bool,
    },
    /// The pointer is at a place.
    PointerTo(Point),
    /// The pointer goes this far, and the mouse itself went as far as `raw`.
    PointerBy {
        by: Point,
        raw: Point,
    },
    /// A button of the pointer, by its number from `linux/input-event-codes.h`.
    Button {
        button: u32,
        pressed: bool,
    },
    Scroll(Scroll),
    TouchDown {
        finger: u32,
        at: Point,
    },
    TouchMoved {
        finger: u32,
        to: Point,
    },
    TouchUp {
        finger: u32,
    },
    TouchCancelled,
    /// This many fingers on the touchpad.
    SwipeBegun(u32),
    SwipeMoved(Point),
    SwipeEnded {
        cancelled: bool,
    },
    PinchBegun(u32),
    /// By this much as a whole, to this scale since the start, and by so many degrees clockwise.
    PinchMoved {
        by: Point,
        scale: f64,
        rotation: f64,
    },
    PinchEnded {
        cancelled: bool,
    },
    HoldBegun(u32),
    HoldEnded {
        cancelled: bool,
    },
}

impl State {
    /// The user's hands did something.
    pub fn hands_did(&mut self, event: HandEvent) {
        use HandEvent as E;
        // Without a wildcard: whoever adds a kind says here what it means for Super.
        match event {
            E::Key { key, pressed: true } => self.key_goes_down(key),
            // Letting go of Super is what ends the tap. A hand that rests on the mouse moves it without meaning to.
            E::Key { pressed: false, .. } | E::PointerTo(_) | E::PointerBy { .. } => {}
            E::Button { .. }
            | E::Scroll(_)
            | E::TouchDown { .. }
            | E::TouchMoved { .. }
            | E::TouchUp { .. }
            | E::TouchCancelled
            | E::SwipeBegun(_)
            | E::SwipeMoved(_)
            | E::SwipeEnded { .. }
            | E::PinchBegun(_)
            | E::PinchMoved { .. }
            | E::PinchEnded { .. }
            | E::HoldBegun(_)
            | E::HoldEnded { .. } => self.super_used(),
        }
        match event {
            E::Key { key, pressed } => self.key(key, pressed),
            E::PointerTo(to) => self.pointer_moved(to),
            E::PointerBy { by, raw } => self.pointer_moved_by(by, raw),
            E::Button { button, pressed } => self.pointer_button(button, pressed),
            E::Scroll(scroll) => self.scroll(scroll),
            E::TouchDown { finger, at } => self.touch_down(finger, at),
            E::TouchMoved { finger, to } => self.touch_moved(finger, to),
            E::TouchUp { finger } => self.touch_up(finger),
            E::TouchCancelled => self.touch_cancelled(),
            E::SwipeBegun(fingers) => self.swipe_begun(fingers),
            E::SwipeMoved(by) => self.swipe_moved(by),
            E::SwipeEnded { cancelled } => self.swipe_ended(cancelled),
            E::PinchBegun(fingers) => self.pinch_begun(fingers),
            E::PinchMoved { by, scale, rotation } => self.pinch_moved(by, scale, rotation),
            E::PinchEnded { cancelled } => self.pinch_ended(cancelled),
            E::HoldBegun(fingers) => self.hold_begun(fingers),
            E::HoldEnded { cancelled } => self.hold_ended(cancelled),
        }
    }
}
