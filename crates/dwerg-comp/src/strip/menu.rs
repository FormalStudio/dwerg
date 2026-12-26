//! The menu of the desktop, which has the layouts of the workspace under the pointer.

use dwerg_layout::{Point, WorkspaceId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;

use crate::{State, desktop::Hand};

const RIGHT: u32 = 0x111;

impl State {
    /// A button that went down where nothing takes it opens the menu when it is the right one. False when it does not.
    pub(crate) fn desktop_pressed(&mut self, button: u32) -> bool {
        let at = self.pointer();
        if button != RIGHT || self.is_modal() || self.under(at).is_some() {
            return false;
        }
        let output = self.output_at(at);
        let Some(workspace) = output.and_then(|output| self.desktop.layout().active_workspace(output)) else {
            return false;
        };
        self.open_desktop_menu(workspace, at);
        true
    }

    /// The same on a workspace in the overview, whichever is in front.
    pub(crate) fn workspace_pressed(&mut self, hand: Hand, at: Point) -> bool {
        let on = if hand == Hand::Button(RIGHT) { self.workspace_at(at) } else { None };
        on.inspect(|(_, workspace)| self.open_desktop_menu(*workspace, at)).is_some()
    }

    fn open_desktop_menu(&mut self, workspace: WorkspaceId, at: Point) {
        self.end_held(Reason::Desktop);
        self.want_desktop_menu(workspace, at);
    }
}
