//! What wakes a black display is meant for nobody: whoever pressed it could not see where it would go. At the lock it counts,
//! since a password is typed into the dark.

use std::collections::BTreeSet;

use dwerg_scene::Value;

use crate::{
    State,
    input::{HandEvent, ToolDid, ToolEvent},
};

/// What went down on a black display and is not up yet.
#[derive(Default)]
pub(super) struct WokenBy {
    /// Until the keyboard takes it, which knows by itself where a release belongs.
    key: Option<u32>,
    buttons: BTreeSet<u32>,
    fingers: BTreeSet<u32>,
    /// The tip of a pen, and its buttons.
    tip: bool,
    tool_buttons: BTreeSet<u32>,
}

impl State {
    /// Whether a display is off, or all black, with the session behind it that is not locked.
    pub(crate) fn hides_session(&self) -> bool {
        let now = self.now();
        let is_black = |node| match self.scene.node(node).map(|node| &node.opacity) {
            Some(Value::Own(opacity)) => opacity.is_settled(now),
            _ => false,
        };
        let idle = &self.idle;
        let mut savers = idle.savers.iter().filter(|(.., black)| *black >= 1.);
        !self.is_locked()
            && (!idle.dark.is_empty() || idle.all_dark.is_some() || savers.any(|(_, node, _)| is_black(*node)))
    }

    /// Takes what woke a display, or belongs to it, out of what the hands did. A key is only noted, and a pen still moves.
    pub(crate) fn without_wake(&mut self, mut event: HandEvent, wakes: bool) -> Option<HandEvent> {
        use HandEvent as E;
        let by = &mut self.idle.woken_by;
        let goes = |down: &mut BTreeSet<u32>, which: u32, pressed: bool| match pressed {
            true => {
                !(wakes && {
                    down.insert(which);
                    true
                })
            }
            false => !down.remove(&which),
        };
        let stays = match &mut event {
            E::Key { key, pressed: true } => {
                by.key = wakes.then_some(*key);
                true
            }
            E::Button { button, pressed } => goes(&mut by.buttons, *button, *pressed),
            E::ButtonLost { button } => goes(&mut by.buttons, *button, false),
            E::TouchDown { finger, .. } => goes(&mut by.fingers, *finger, true),
            E::TouchMoved { finger, .. } => !by.fingers.contains(finger),
            E::TouchUp { finger } => goes(&mut by.fingers, *finger, false),
            E::TouchCancelled => {
                by.fingers.clear();
                true
            }
            E::Tool(ToolEvent { did, .. }) => {
                let hears = match did {
                    ToolDid::Tip(true) => {
                        by.tip = wakes;
                        !wakes
                    }
                    ToolDid::Tip(false) => !std::mem::take(&mut by.tip),
                    ToolDid::Button { button, pressed } => goes(&mut by.tool_buttons, *button, *pressed),
                    ToolDid::Near(_) | ToolDid::Gone => {
                        by.tip = false;
                        by.tool_buttons.clear();
                        true
                    }
                    ToolDid::Moved => true,
                };
                if !hears {
                    *did = ToolDid::Moved;
                }
                true
            }
            _ => true,
        };
        stays.then_some(event)
    }

    /// Whether this press woke a display. Said once.
    pub(crate) fn key_woke(&mut self, key: u32) -> bool {
        self.idle.woken_by.key.take_if(|woke| *woke == key).is_some()
    }
}
