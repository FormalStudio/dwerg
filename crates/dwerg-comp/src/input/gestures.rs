//! Pinches and holds on the touchpad. Those of three and four fingers are the desktop's when the settings give them
//! something to do, and all others the app's under the pointer. Swipes are in [`crate::desktop`].

use dwerg_layout::{Point, WindowId};
use dwerg_settings::{Action, keys::Gesture};
use smithay::{
    input::pointer::{
        GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
        GesturePinchUpdateEvent,
    },
    utils::SERIAL_COUNTER,
};

use crate::State;

/// How much closer together or farther apart the fingers are in the end for it to count.
const CLOSER: f64 = 0.8;
const APART: f64 = 1.25;
/// Fingers that come together to half their distance go one step of the overview.
const STEP: f64 = 0.5;

/// What the fingers of a pinch or a hold are in the middle of, when it is the desktop's.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Pinch {
    /// The overview is under them, which were at this distance last, from 1 at the start.
    Overview(f64),
    Player(WindowId),
    Runs(Action, f64),
    Holds(Action),
}

impl State {
    fn has_gestures(&self, fingers: u32) -> bool {
        (3..=4).contains(&fingers) && !self.is_modal()
    }

    /// This many fingers began to move apart, together or around each other.
    pub(super) fn pinch_begun(&mut self, fingers: u32) {
        // The end of the last one may never have come.
        self.pinch_ended(true);
        if fingers == 2
            && let Some(id) = self.player_at(self.pointer())
            && self.pinch_player(id)
        {
            self.input.pinch = Some(Pinch::Player(id));
            return;
        }
        let gestures = &self.settings.gestures;
        let gesture = if fingers == 3 { gestures.three_pinch } else { gestures.four_pinch };
        self.input.pinch = match gesture {
            _ if !self.has_gestures(fingers) => None,
            Gesture::Overview if !self.may_act(Action::Overview) => None,
            Gesture::Overview => self.overview_pinched().then_some(Pinch::Overview(1.)),
            Gesture::Run(action) => Some(Pinch::Runs(action, 1.)),
            // Nothing beside each other follows a pinch.
            Gesture::Workspaces | Gesture::Sideways | Gesture::None => None,
        };
        let Some(pointer) = self.seats.pointer_handle().filter(|_| self.input.pinch.is_none()) else { return };
        let serial = SERIAL_COUNTER.next_serial();
        pointer.gesture_pinch_begin(self, &GesturePinchBeginEvent { serial, time: self.input_time(), fingers });
    }

    /// They moved on: by this much as a whole, to this scale since the start, and by so many degrees clockwise.
    pub(super) fn pinch_moved(&mut self, by: Point, scale: f64, rotation: f64) {
        match &mut self.input.pinch {
            Some(Pinch::Player(id)) => {
                let id = *id;
                self.scale_player(id, scale);
            }
            Some(Pinch::Overview(last)) => {
                let closer = std::mem::replace(last, scale) - scale;
                self.overview_pinched_by(closer / STEP);
            }
            Some(Pinch::Runs(_, last)) => *last = scale,
            Some(Pinch::Holds(_)) => {}
            None => {
                let Some(pointer) = self.seats.pointer_handle() else { return };
                let (time, delta) = (self.input_time(), (by.x, by.y).into());
                pointer.gesture_pinch_update(self, &GesturePinchUpdateEvent { time, delta, scale, rotation });
            }
        }
    }

    /// They were lifted, or it is something else now.
    pub(crate) fn pinch_ended(&mut self, cancelled: bool) {
        match self.input.pinch.take() {
            Some(Pinch::Player(id)) => self.release_player(id, cancelled),
            Some(Pinch::Overview(_)) => _ = self.desktop_swipe_ended(cancelled),
            Some(Pinch::Runs(action, scale)) => {
                if !cancelled && !(CLOSER..=APART).contains(&scale) {
                    self.act_for_hands(action);
                }
            }
            Some(Pinch::Holds(_)) => {}
            None => {
                let Some(pointer) = self.seats.pointer_handle() else { return };
                let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
                pointer.gesture_pinch_end(self, &GesturePinchEndEvent { serial, time, cancelled });
            }
        }
    }

    /// This many fingers rest on the touchpad.
    pub(super) fn hold_begun(&mut self, fingers: u32) {
        let gestures = &self.settings.gestures;
        let gesture = if fingers == 3 { gestures.three_hold } else { gestures.four_hold };
        if let Gesture::Run(action) = gesture
            && self.has_gestures(fingers)
        {
            self.input.pinch = Some(Pinch::Holds(action));
            return;
        }
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let serial = SERIAL_COUNTER.next_serial();
        pointer.gesture_hold_begin(self, &GestureHoldBeginEvent { serial, time: self.input_time(), fingers });
    }

    /// They were lifted, or began to move, which cancels it.
    pub(super) fn hold_ended(&mut self, cancelled: bool) {
        if let Some(Pinch::Holds(action)) = self.input.pinch {
            self.input.pinch = None;
            if !cancelled {
                self.act_for_hands(action);
            }
            return;
        }
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        pointer.gesture_hold_end(self, &GestureHoldEndEvent { serial, time, cancelled });
    }
}
