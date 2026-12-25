//! Keys that mean a tile, or the display beside the last one.

use dwerg_layout::{Ask, Command, OutputId, Rect, Side, Step, WindowId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;

use crate::State;

/// The nearest of some displays that lies on a side of another one and shares a part of it.
fn beside(from: Rect, others: impl Iterator<Item = (OutputId, Rect)>, side: Side) -> Option<OutputId> {
    let far = |to: Rect| match side {
        Side::Left => from.x - to.x - to.width,
        Side::Right => to.x - from.x - from.width,
        Side::Top => from.y - to.y - to.height,
        Side::Bottom => to.y - from.y - from.height,
    };
    let shares = |to: Rect| match side {
        Side::Left | Side::Right => (from.y + from.height).min(to.y + to.height) - from.y.max(to.y),
        Side::Top | Side::Bottom => (from.x + from.width).min(to.x + to.width) - from.x.max(to.x),
    };
    let there = others.filter(|(_, to)| far(*to) > -1. && shares(*to) > 0.);
    let first = there.min_by(|(_, a), (_, b)| far(*a).total_cmp(&far(*b)).then(shares(*b).total_cmp(&shares(*a))));
    first.map(|(id, _)| id)
}

impl State {
    /// The focus goes to the tile on that side, and from the last one to the next display.
    pub(crate) fn focus_toward(&mut self, side: Side) {
        let layout = self.desktop.layout();
        if let Some(window) = layout.focus().and_then(|window| layout.toward(window, side)) {
            return self.apply(Command::ActivateWindow(window));
        }
        let next = self.output_for(Reason::Key).and_then(|output| self.display_beside(output, side));
        if let Some(there) = next.and_then(|next| self.desktop.layout().active_workspace(next)) {
            self.apply(Command::ActivateWorkspace(there));
        }
    }

    /// The window in use goes one tile that way, and from the last one to the next display.
    pub(crate) fn move_toward(&mut self, side: Side) {
        let Some(window) = self.desktop.layout().focus() else { return };
        match self.desktop.layout().step(window, side) {
            Step::To(_) | Step::Out => self.apply(Command::Ask { window, ask: Ask::Move(side) }),
            Step::End => self.take_to_display(window, side),
            Step::Refused => {}
        }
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

    /// Takes a window to the display on that side, where it stays in use.
    pub(crate) fn take_to_display(&mut self, window: WindowId, side: Side) {
        let next = self.window_output(window).and_then(|output| self.display_beside(output, side));
        if let Some(workspace) = next.and_then(|next| self.desktop.layout().active_workspace(next)) {
            self.apply(Command::MoveToWorkspace { window, workspace });
            self.apply(Command::ActivateWindow(window));
        }
    }

    fn display_beside(&self, output: OutputId, side: Side) -> Option<OutputId> {
        let layout = self.desktop.layout();
        let others = layout.outputs().filter(|other| other.id != output).map(|other| (other.id, other.rect));
        beside(layout.output(output)?.rect, others, side)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn the_display_on_a_side_shares_a_part_of_it() {
        let id = |raw| OutputId::new(raw).unwrap();
        // A laptop below the right half of a wide display, and a third one at its right.
        let all = [
            (id(1), Rect::new(0., 0., 3840., 2160.)),
            (id(2), Rect::new(1920., 2160., 1512., 982.)),
            (id(3), Rect::new(3840., 0., 1080., 1920.)),
        ];
        let from = |at: usize, side| beside(all[at].1, all.into_iter().filter(|(id, _)| *id != all[at].0), side);
        assert_eq!(
            [Side::Left, Side::Right, Side::Top, Side::Bottom].map(|side| from(0, side)),
            [None, Some(id(3)), None, Some(id(2))]
        );
        assert_eq!((from(1, Side::Top), from(1, Side::Right)), (Some(id(1)), None));
        assert_eq!(from(2, Side::Left), Some(id(1)));
    }
}
