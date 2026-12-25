//! The menu of the desktop, which has the layouts of the workspace under the pointer.

use dwerg_layout::View;
use dwerg_protocol::server::dwerg_surface_v1::Reason;

use crate::State;

const RIGHT: u32 = 0x111;

impl State {
    /// A button that went down where nothing takes it opens the menu when it is the right one. False when it does not.
    pub(crate) fn desktop_pressed(&mut self, button: u32) -> bool {
        let at = self.pointer();
        if button != RIGHT || self.desktop.view() != View::Desktop || self.is_modal() || self.under(at).is_some() {
            return false;
        }
        let output = self.output_at(at);
        let Some(workspace) = output.and_then(|output| self.desktop.layout().active_workspace(output)) else {
            return false;
        };
        self.end_held(Reason::Desktop);
        self.want_desktop_menu(workspace, at);
        true
    }
}
