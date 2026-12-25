//! Whether a hand waits for what the screen shows. While one does, no frame is begun earlier than it has to be.

use std::{collections::BTreeSet, time::Duration};

use dwerg_anim::Time;

use super::{HandEvent, ToolDid};
use crate::seat::tablet::TIP;

/// How long after the last thing a hand did nobody can feel how old a frame is.
const WAITS: Duration = Duration::from_millis(500);

/// Something that a hand holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Key(u32),
    Button(u32),
    Finger(u32),
    /// The tip or a button of a pen.
    Tool(u32),
    Swipe,
    Pinch,
    Hold,
}

/// What hands hold, and when they last did something.
#[derive(Debug, Default)]
pub(crate) struct Waiting {
    held: BTreeSet<Held>,
    last: Option<Time>,
}

impl Waiting {
    /// Notes what a hand did. `ours` is a key that was for the desktop and not for a client: its hand is done with the press,
    /// and what that begins runs by the clock.
    pub(super) fn note(&mut self, event: &HandEvent, ours: bool, now: Time) {
        use HandEvent as E;
        let (held, down) = match *event {
            E::Key { pressed: true, .. } if ours => return,
            E::Key { key, pressed } => (Held::Key(key), pressed),
            E::KeyLost { key } => (Held::Key(key), false),
            E::Button { button, pressed } => (Held::Button(button), pressed),
            E::ButtonLost { button } => (Held::Button(button), false),
            E::TouchDown { finger, .. } => (Held::Finger(finger), true),
            E::TouchUp { finger } => (Held::Finger(finger), false),
            E::TouchCancelled => return self.held.retain(|held| !matches!(held, Held::Finger(_))),
            E::Tool(ref tool) => match tool.did {
                ToolDid::Tip(down) => (Held::Tool(TIP), down),
                ToolDid::Button { button, pressed } => (Held::Tool(button), pressed),
                ToolDid::Gone => return self.held.retain(|held| !matches!(held, Held::Tool(_))),
                ToolDid::Near(_) | ToolDid::Moved => return self.last = Some(now),
            },
            E::SwipeBegun { .. } => (Held::Swipe, true),
            E::SwipeEnded { .. } => (Held::Swipe, false),
            E::PinchBegun(_) => (Held::Pinch, true),
            E::PinchEnded { .. } => (Held::Pinch, false),
            E::HoldBegun(_) => (Held::Hold, true),
            E::HoldEnded { .. } => (Held::Hold, false),
            E::PointerTo(_)
            | E::PointerBy { .. }
            | E::Scroll(_)
            | E::TouchMoved { .. }
            | E::SwipeMoved(_)
            | E::PinchMoved { .. } => return self.last = Some(now),
        };
        // One that was ours, or that went down before this session had the seat, is let go of and nobody waits.
        if if down { self.held.insert(held) } else { self.held.remove(&held) } {
            self.last = Some(now);
        }
    }

    /// How long ago a hand did the last thing that one can still wait for.
    pub(crate) fn since(&self, now: Time) -> Option<u32> {
        let since = now.since_start().checked_sub(self.last?.since_start())?;
        (since <= WAITS).then_some(since.as_micros() as u32)
    }

    /// Whether a hand waits now.
    pub(crate) fn waits(&self, now: Time) -> bool {
        !self.held.is_empty() || self.last.is_some_and(|last| now <= last + WAITS)
    }
}

#[cfg(test)]
mod tests {
    use smithay::backend::input::{TabletToolCapabilities, TabletToolDescriptor, TabletToolType};

    use super::*;
    use crate::input::ToolEvent;

    fn at(milliseconds: u64) -> Time {
        Time::from_start(Duration::from_millis(milliseconds))
    }

    fn tool(did: ToolDid) -> HandEvent {
        let tool = TabletToolDescriptor {
            tool_type: TabletToolType::Pen,
            hardware_serial: 0,
            hardware_id_wacom: 0,
            capabilities: TabletToolCapabilities::empty(),
        };
        HandEvent::Tool(ToolEvent { tool, at: Default::default(), axes: Default::default(), did })
    }

    #[test]
    fn a_hand_waits_as_long_as_it_holds_something_and_half_a_second_more() {
        let rows = [
            (HandEvent::Key { key: 17, pressed: true }, HandEvent::Key { key: 17, pressed: false }),
            (HandEvent::Key { key: 17, pressed: true }, HandEvent::KeyLost { key: 17 }),
            (HandEvent::Button { button: 272, pressed: true }, HandEvent::Button { button: 272, pressed: false }),
            (HandEvent::Button { button: 272, pressed: true }, HandEvent::ButtonLost { button: 272 }),
            (HandEvent::TouchDown { finger: 1, at: Default::default() }, HandEvent::TouchUp { finger: 1 }),
            (tool(ToolDid::Tip(true)), tool(ToolDid::Tip(false))),
            (
                tool(ToolDid::Button { button: 0x14b, pressed: true }),
                tool(ToolDid::Button { button: 0x14b, pressed: false }),
            ),
            (HandEvent::SwipeBegun { fingers: 3, for_app: false }, HandEvent::SwipeEnded { cancelled: false }),
            (HandEvent::PinchBegun(2), HandEvent::PinchEnded { cancelled: false }),
            (HandEvent::HoldBegun(1), HandEvent::HoldEnded { fingers: 1, cancelled: true }),
        ];
        for (begins, ends) in rows {
            let mut waiting = Waiting::default();
            waiting.note(&begins, false, at(0));
            assert!(waiting.waits(at(60_000)), "{begins:?}");
            waiting.note(&ends, false, at(60_000));
            assert!(waiting.waits(at(60_500)), "{ends:?}");
            assert!(!waiting.waits(at(60_501)), "{ends:?}");
        }
    }

    #[test]
    fn a_key_of_the_desktops_own_makes_nobody_wait() {
        let mut waiting = Waiting::default();
        waiting.note(&HandEvent::Key { key: 125, pressed: true }, true, at(0));
        waiting.note(&HandEvent::Key { key: 125, pressed: false }, true, at(100));
        assert!(!waiting.waits(at(100)));
    }

    #[test]
    fn what_moves_is_waited_for_and_holds_nothing() {
        let mut waiting = Waiting::default();
        waiting.note(&HandEvent::PointerTo(Default::default()), false, at(0));
        assert!(waiting.waits(at(500)) && !waiting.waits(at(501)));
        waiting.note(&HandEvent::TouchDown { finger: 1, at: Default::default() }, false, at(600));
        waiting.note(&HandEvent::TouchCancelled, false, at(700));
        waiting.note(&tool(ToolDid::Tip(true)), false, at(600));
        waiting.note(&tool(ToolDid::Gone), false, at(700));
        assert!(!waiting.waits(at(1101)));
    }
}
