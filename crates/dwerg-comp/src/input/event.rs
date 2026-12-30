//! The one way in for everything that hands do, from whatever device or backend. What counts for all of it alike is asked
//! here: whether Super is still pressed for itself, whether a held key goes on, and whether a hand waits for the next frame.

use dwerg_layout::Point;
use dwerg_protocol::server::dwerg_surface_v1::Reason;

use super::scroll::Scroll;
use crate::State;
pub use crate::seat::tablet::{ToolDid, ToolEvent};

/// Something that the user's hands did. Points are places on the desktop, in logical pixels.
#[derive(Clone, Debug)]
#[allow(missing_docs, reason = "each is what it is called, and the methods that take them say the rest")]
pub enum HandEvent {
    /// A key, by its number from `linux/input-event-codes.h`.
    Key {
        key: u32,
        pressed: bool,
    },
    /// A key that was down is not any more, without a hand: another session has the seat.
    KeyLost {
        key: u32,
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
    /// As [`Self::KeyLost`].
    ButtonLost {
        button: u32,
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
    /// A pen or another tool of a drawing tablet.
    Tool(ToolEvent),
    /// This many fingers on the touchpad, and whether the desktop does nothing with them.
    SwipeBegun {
        fingers: u32,
        for_app: bool,
    },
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
        fingers: u32,
        cancelled: bool,
    },
}

impl State {
    /// The user's hands did something.
    pub fn hands_did(&mut self, event: HandEvent) {
        if self.is_left_of_capture(&event) || self.goes_to_capture(&event) {
            return;
        }
        use HandEvent as E;
        match &event {
            E::Key { .. } | E::Button { .. } => self.pressed_by_touch(None),
            E::TouchDown { at, .. } => self.pressed_by_touch(Some(*at)),
            _ => {}
        }
        match event {
            E::Key { key, pressed } => self.key_by_hand(key, pressed),
            E::KeyLost { key } if self.assisted_key_lost(key) => {}
            E::Button { pressed: false, .. } => {
                self.hands_do(event);
                self.used_stuck();
            }
            E::TouchDown { finger, at } => self.hands_do(E::TouchDown { finger, at: self.below_finger(at) }),
            E::TouchMoved { finger, to } => self.hands_do(E::TouchMoved { finger, to: self.below_finger(to) }),
            event => self.hands_do(event),
        }
    }

    /// Hands do something in the desktop, those of an app that may control it as well.
    pub(crate) fn hands_do(&mut self, event: HandEvent) {
        use HandEvent as E;
        if !matches!(event, E::Key { .. } | E::KeyLost { .. })
            && let Some(timer) = self.input.glide.take()
        {
            self.cancel(timer);
        }
        if let E::PointerBy { by, .. } = &event
            && self.pushing_saver_corner(*by)
        {
            return;
        }
        let wakes = self.lands_unseen(&event);
        // The kernel and libinput let go of things as well.
        if !matches!(event, E::KeyLost { .. } | E::ButtonLost { .. } | E::TouchCancelled) {
            self.touched();
        }
        let Some(event) = self.without_wake(event, wakes) else { return };
        let watched = match event {
            E::Key { key, pressed } => !wakes && self.key_is_watched(key, pressed),
            E::KeyLost { key } => self.key_is_watched(key, false),
            _ => false,
        };
        if watched {
            return;
        }
        // These are added up for an app that is behind, and what comes after them waits for none of that.
        if !matches!(
            &event,
            E::PointerTo(_)
                | E::PointerBy { .. }
                | E::Scroll(_)
                | E::TouchMoved { .. }
                | E::Tool(ToolEvent { did: ToolDid::Moved, .. })
        ) {
            self.catch_up();
        }
        // Without a wildcard: whoever adds a kind says here what it means for Super.
        match &event {
            E::Key { key, pressed: true } => {
                self.key_goes_down(*key);
                if wakes {
                    self.super_used();
                }
            }
            // Letting go of Super is what ends the tap. A hand that rests on the mouse moves it without meaning to.
            E::Key { pressed: false, .. } | E::PointerTo(_) | E::PointerBy { .. } => {}
            // So does one with a pen in it, and only what that touches is meant.
            E::Tool(ToolEvent { did: ToolDid::Near(_) | ToolDid::Moved | ToolDid::Gone, .. }) => {}
            // So does a finger that rests on the touchpad.
            E::HoldBegun(..=1) | E::HoldEnded { fingers: ..=1, .. } => {}
            E::KeyLost { .. }
            | E::Button { .. }
            | E::ButtonLost { .. }
            | E::Scroll(_)
            | E::TouchDown { .. }
            | E::TouchMoved { .. }
            | E::TouchUp { .. }
            | E::TouchCancelled
            | E::Tool(ToolEvent { did: ToolDid::Tip(_) | ToolDid::Button { .. }, .. })
            | E::SwipeBegun { .. }
            | E::SwipeMoved(_)
            | E::SwipeEnded { .. }
            | E::PinchBegun(_)
            | E::PinchMoved { .. }
            | E::PinchEnded { .. }
            | E::HoldBegun(_)
            | E::HoldEnded { .. } => self.super_used(),
        }
        let now = self.now();
        let waited = self.input.waiting.waits(now);
        // Before the event does anything, so that no frame it asks for is begun early. Whether a key is the desktop's is only
        // known afterwards.
        if !matches!(event, E::Key { pressed: true, .. }) {
            self.input.waiting.note(&event, false, now);
        }
        if matches!(event, E::PointerTo(_) | E::PointerBy { .. } | E::Button { pressed: true, .. } | E::Scroll(_)) {
            self.pointer_is_aimed();
        }
        match event {
            E::Key { key, pressed } => {
                if pressed {
                    self.key_is_aimed(key);
                }
                let ours = self.key(key, pressed);
                if pressed {
                    self.key_was_aimed();
                    self.input.waiting.note(&event, ours, now);
                }
                self.aim_again();
            }
            E::KeyLost { key } => {
                self.end_held(Reason::Desktop);
                self.key(key, false);
            }
            E::PointerTo(to) => self.pointer_goes_to(to),
            E::PointerBy { by, raw } => self.pointer_moved_by(by, raw),
            E::Button { button, pressed } => self.pointer_button(button, pressed),
            E::ButtonLost { button } => self.button_lost(button),
            E::Scroll(scroll) => self.scroll(scroll),
            E::TouchDown { finger, at } => self.touch_down(finger, at),
            E::TouchMoved { finger, to } => self.touch_moved(finger, to),
            E::TouchUp { finger } => self.touch_up(finger),
            E::TouchCancelled => self.touch_cancelled(),
            E::Tool(event) => self.tool_did(event),
            E::SwipeBegun { fingers, for_app } => self.swipe_begun(fingers, for_app),
            E::SwipeMoved(by) => self.swipe_moved(by),
            E::SwipeEnded { cancelled } => self.swipe_ended(cancelled),
            E::PinchBegun(fingers) => self.pinch_begun(fingers),
            E::PinchMoved { by, scale, rotation } => self.pinch_moved(by, scale, rotation),
            E::PinchEnded { cancelled } => self.pinch_ended(cancelled),
            E::HoldBegun(fingers) => self.hold_begun(fingers),
            E::HoldEnded { cancelled, .. } => self.hold_ended(cancelled),
        }
        self.press_ends();
        self.look_at_click();
        if !waited && self.input.waiting.waits(now) {
            // One that is planned may be early.
            self.replan();
        }
    }
}
