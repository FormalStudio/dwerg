//! What wakes a black display is meant for nobody: whoever pressed it could not see where it would go. At the lock
//! a password can be typed into the dark, but Space wakes the display without starting the password.

use std::collections::BTreeSet;

use dwerg_layout::OutputId;
use dwerg_scene::Value;

use crate::{
    State,
    input::{HandEvent, ToolDid, ToolEvent},
    surface::root_of,
};

/// KEY_SPACE from linux/input-event-codes.h.
const SPACE: u32 = 57;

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
    /// Whether a press lands where nobody sees it: on a display that is off, or all black, with the lock exception above.
    /// A key lands on what has the keyboard, which can be a dialog on another display than the focused window.
    pub(crate) fn lands_unseen(&self, event: &HandEvent) -> bool {
        use HandEvent as E;
        if self.is_locked() && !matches!(event, E::Key { key: SPACE, pressed: true }) {
            return false;
        }
        let hidden = |output| self.is_dark(output) || self.is_black(output);
        let output = match event {
            E::Key { .. } => match self.keyboard_focus() {
                None => self.output_with_keys(),
                Some(surface) => match self.output_of(&root_of(&surface)) {
                    None => {
                        return self.desktop.layout().outputs().any(|output| hidden(output.id));
                    }
                    known => known,
                },
            },
            E::Button { .. } => self.output_at(self.pointer()),
            E::TouchDown { at, .. } => self.output_at(*at),
            E::Tool(tool) => self.output_at(tool.at),
            _ => return false,
        };
        self.are_all_dark() || output.is_some_and(hidden)
    }

    /// Whether the screensaver is all there is on an output.
    pub(super) fn is_black(&self, output: OutputId) -> bool {
        let now = self.now();
        let settled = |node| match self.scene.node(node).map(|node| &node.opacity) {
            Some(Value::Own(opacity)) => opacity.is_settled(now),
            _ => false,
        };
        self.idle.savers.iter().any(|(on, node, black)| *on == output && *black >= 1. && settled(*node))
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
        let resumed = self.first_after_sleep();
        self.idle.woken_by.key.take_if(|woke| *woke == key).is_some() || resumed && key == SPACE
    }
}
