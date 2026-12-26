//! The menu of the desktop, which has the layouts of the workspace under the pointer or a finger.

use std::time::Duration;

use dwerg_layout::{Point, View, WorkspaceId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;

use crate::{
    State, TimerId,
    desktop::{DRAGS, Hand},
};

const RIGHT: u32 = 0x111;
/// How long a finger lies still until that is a long press, as in GNOME.
const LONG: Duration = Duration::from_millis(500);

/// A finger that lies still where nothing takes it.
#[derive(Debug)]
pub(crate) struct LongPress {
    finger: u32,
    from: Point,
    timer: TimerId,
}

impl State {
    /// A button that went down where nothing takes it opens the menu when it is the right one. False when it does not.
    pub(crate) fn menu_pressed(&mut self, hand: Hand, at: Point) -> bool {
        let on = if hand == Hand::Button(RIGHT) { self.menu_is_for(at) } else { None };
        on.inspect(|workspace| self.open_desktop_menu(*workspace, at, Reason::Pointer)).is_some()
    }

    /// The only finger on a screen went down where nothing takes it.
    pub(crate) fn long_press_begins(&mut self, finger: u32, from: Point) {
        // What is over the desktop now, the lock for one, can be gone before the time is over.
        if self.menu_is_for(from).is_none() {
            return;
        }
        let timer = self.after(LONG, move |state| {
            state.desktop.long_press = None;
            state.long_press_is_there(finger, from);
        });
        self.desktop.long_press = Some(LongPress { finger, from, timer });
    }

    pub(crate) fn long_press_moves(&mut self, finger: u32, to: Point) {
        let goes =
            |press: &LongPress| press.finger == finger && (to.x - press.from.x).hypot(to.y - press.from.y) >= DRAGS;
        if self.desktop.long_press.as_ref().is_some_and(goes) {
            self.long_press_ends();
        }
    }

    pub(crate) fn long_press_ends(&mut self) {
        if let Some(press) = self.desktop.long_press.take() {
            self.cancel(press.timer);
        }
    }

    fn long_press_is_there(&mut self, finger: u32, at: Point) {
        let carries = self.drags() || self.has_window() || self.has_preview();
        let Some(workspace) = self.menu_is_for(at).filter(|_| !carries) else { return };
        // It does nothing more in the overview when it is lifted.
        self.overview_press_cancelled(|hand| hand == Hand::Finger(finger));
        self.open_desktop_menu(workspace, at, Reason::Gesture);
    }

    /// The workspace that is seen at a point where nothing else is: in the overview any of them, whichever is in front.
    fn menu_is_for(&self, at: Point) -> Option<WorkspaceId> {
        if self.is_modal() || self.under(at).is_some() {
            return None;
        }
        match self.desktop.view() {
            View::Desktop => self.desktop.layout().active_workspace(self.output_at(at)?),
            _ => Some(self.workspace_at(at)?.1),
        }
    }

    fn open_desktop_menu(&mut self, workspace: WorkspaceId, at: Point, reason: Reason) {
        self.end_held(Reason::Desktop);
        self.want_desktop_menu(workspace, at, reason);
    }
}
