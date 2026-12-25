//! Keys that mean a tile, or the display beside the last one.

use dwerg_layout::{self as layout, Ask, Command, Step};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_settings::keys::Side;

use crate::State;

fn toward(side: Side) -> layout::Side {
    match side {
        Side::Left => layout::Side::Left,
        Side::Right => layout::Side::Right,
        Side::Up => layout::Side::Top,
        Side::Down => layout::Side::Bottom,
    }
}

impl State {
    /// The focus goes to the tile on that side, and from the last one to the next display.
    pub(crate) fn focus_toward(&mut self, side: Side) {
        let layout = self.desktop.layout();
        if let Some(window) = layout.focus().and_then(|window| layout.toward(window, toward(side))) {
            return self.apply(Command::ActivateWindow(window));
        }
        let next = self.output_for(Reason::Key).and_then(|output| self.output_beside(output, side));
        if let Some(there) = next.and_then(|next| self.desktop.layout().active_workspace(next)) {
            self.apply(Command::ActivateWorkspace(there));
        }
    }

    /// The window in use goes one tile that way, and from the last one to the next display.
    pub(crate) fn move_toward(&mut self, side: Side) {
        let Some(window) = self.desktop.layout().focus() else { return };
        match self.desktop.layout().step(window, toward(side)) {
            Step::To(_) | Step::Out => self.apply(Command::Ask { window, ask: Ask::Move(toward(side)) }),
            Step::End => self.send_to_output(window, side),
            Step::Refused => {}
        }
    }

    pub(crate) fn ask_for_column(&mut self, side: Side) {
        self.ask_layout(Ask::Column(toward(side)));
    }

    /// Asks the layout for something for the window in use.
    pub(crate) fn ask_layout(&mut self, ask: Ask) {
        if let Some(window) = self.desktop.layout().focus() {
            self.apply(Command::Ask { window, ask });
        }
    }

    /// The window in use leaves the tiles, or comes back to them.
    pub(crate) fn toggle_floating(&mut self) {
        let layout = self.desktop.layout();
        let window = layout.focus().and_then(|window| layout.window(window));
        if let Some(window) = window.filter(|window| !layout.is_free(window.workspace)).map(|window| window.id) {
            let floats = !layout.floats(window);
            self.apply(Command::SetFloating { window, floats });
        }
    }
}
