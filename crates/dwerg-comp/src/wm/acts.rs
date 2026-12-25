//! What keys and the window menu do with a window, and which of it they can do now.

use dwerg_layout::{Command, OutputId, Point, Rect, View, Window, WindowId, WorkspaceId};
use dwerg_protocol::server::{dwerg_desktop_v1::WindowAction, dwerg_surface_v1::Reason};
use dwerg_settings::keys::Side;

use crate::State;

/// The way of a side: to the right and down.
pub(super) fn way(side: Side) -> (f64, f64) {
    match side {
        Side::Left => (-1., 0.),
        Side::Right => (1., 0.),
        Side::Up => (0., -1.),
        Side::Down => (0., 1.),
    }
}

/// The nearest of these that is on one side of a rectangle and shares a part of that side with it. Of two that are as near
/// it is the one that shares more.
fn beside<T: Copy>(of: Rect, side: Side, others: impl Iterator<Item = (T, Rect)>) -> Option<T> {
    let far = |other: Rect| match side {
        Side::Left => of.x - (other.x + other.width),
        Side::Right => other.x - (of.x + of.width),
        Side::Up => of.y - (other.y + other.height),
        Side::Down => other.y - (of.y + of.height),
    };
    let shares = |other: Rect| match side {
        Side::Left | Side::Right => (of.y + of.height).min(other.y + other.height) - of.y.max(other.y),
        Side::Up | Side::Down => (of.x + of.width).min(other.x + other.width) - of.x.max(other.x),
    };
    // With a scale that is no whole number two displays can overlap by a part of a pixel.
    let there = others.filter(|(_, other)| far(*other) > -1. && shares(*other) > 0.);
    let first = |a: Rect, b: Rect| far(a).total_cmp(&far(b)).then(shares(b).total_cmp(&shares(a)));
    there.min_by(|(_, a), (_, b)| first(*a, *b)).map(|(what, _)| what)
}

const SIDES: [(WindowAction, Side); 4] = [
    (WindowAction::OutputLeft, Side::Left),
    (WindowAction::OutputRight, Side::Right),
    (WindowAction::OutputUp, Side::Up),
    (WindowAction::OutputDown, Side::Down),
];

impl State {
    /// What can be done with a window now, besides what always can.
    pub(crate) fn can(&self, id: WindowId) -> WindowAction {
        let mut can = WindowAction::empty();
        let layout = self.desktop.layout();
        let Some(window) = layout.window(id) else { return can };
        let (state, fixed) = (window.state, window.max_size == Some(window.min_size));
        let is_loose = |window: &Window| {
            let is_free = layout.is_free(window.workspace) || layout.floats(window.id);
            !window.state.fullscreen && !window.state.maximized && is_free
        };
        can.set(WindowAction::Maximize, !state.fullscreen && !state.maximized && !fixed);
        can.set(WindowAction::Restore, !state.fullscreen && state.maximized);
        // An attached dialog moves with its window, and has a size of its own.
        can.set(WindowAction::Move, layout.window(layout.whole_of(id)).is_some_and(is_loose));
        can.set(WindowAction::Resize, is_loose(window) && !fixed);
        can.set(WindowAction::WorkspacePrevious, self.workspace_of(id, -1).is_some());
        can.set(WindowAction::WorkspaceNext, self.workspace_of(id, 1).is_some());
        let beside = |side| self.output_beside(self.window_output(id)?, side);
        SIDES.into_iter().for_each(|(action, side)| can.set(action, beside(side).is_some()));
        can
    }

    /// Does it to a window, if it can be done.
    pub(crate) fn act_on(&mut self, id: WindowId, action: WindowAction) {
        if !self.can(id).contains(action) {
            return;
        }
        match action {
            WindowAction::Maximize => self.change_state(id, |state| state.maximized = true),
            WindowAction::Restore => self.change_state(id, |state| state.maximized = false),
            WindowAction::Move => self.take_by_keys(id, false),
            WindowAction::Resize => self.take_by_keys(id, true),
            WindowAction::WorkspacePrevious | WindowAction::WorkspaceNext => {
                let by = if action == WindowAction::WorkspaceNext { 1 } else { -1 };
                if let Some(workspace) = self.workspace_of(id, by) {
                    self.apply(Command::MoveToWorkspace { window: id, workspace });
                }
            }
            _ => {
                let side = SIDES.iter().find(|(of, _)| *of == action).map(|(_, side)| *side);
                if let Some(side) = side {
                    self.send_to_output(id, side);
                }
            }
        }
    }

    /// Goes with a window to the workspace that the output on this side of its own shows.
    pub(crate) fn send_to_output(&mut self, id: WindowId, side: Side) {
        let there = self.window_output(id).and_then(|own| self.output_beside(own, side));
        if let Some(workspace) = there.and_then(|output| self.desktop.layout().active_workspace(output)) {
            self.apply(Command::MoveToWorkspace { window: id, workspace });
            self.apply(Command::ActivateWindow(id));
        }
    }

    /// The next output on a side. One that is held shows nothing, and is passed over.
    pub(crate) fn output_beside(&self, own: OutputId, side: Side) -> Option<OutputId> {
        let others = self.desktop.layout().outputs().map(|output| (output.id, output.rect));
        beside(self.outputs.rect(own)?, side, others.filter(|(id, _)| *id != own && !self.outputs.is_held(*id)))
    }

    /// The workspace this many after that of a window, on its output.
    fn workspace_of(&self, id: WindowId, by: isize) -> Option<WorkspaceId> {
        let layout = self.desktop.layout();
        let window = layout.window(id).filter(|window| !window.state.sticky)?;
        let all: Vec<_> = layout.workspaces(self.window_output(id)?).map(|workspace| workspace.id).collect();
        let at = all.iter().position(|id| *id == window.workspace)?;
        all.get(at.checked_add_signed(by)?).copied()
    }

    /// Has the shell open the menu of a window at a point of the desktop, or at its corner.
    pub(crate) fn open_window_menu(&mut self, id: WindowId, at: Option<Point>) {
        let layout = self.desktop.layout();
        let Some(window) = layout.window(id).filter(|window| window.listed) else { return };
        if self.desktop.view() != View::Desktop || self.is_modal() {
            return;
        }
        let reason = if at.is_some() { Reason::Pointer } else { Reason::Key };
        let at = at.unwrap_or(Point::new(window.rect.x, window.rect.y));
        self.end_held(Reason::Desktop);
        self.want_menu(id, self.can(id), at, reason);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_display_beside_another_is_the_nearest_that_shares_its_side() {
        let of = Rect::new(0., 0., 1920., 1080.);
        let all = [
            ('r', Rect::new(1920., 200., 1280., 720.)),
            ('R', Rect::new(3200., 0., 1920., 1080.)),
            ('d', Rect::new(300., 1080., 1512., 982.)),
            // Only its corner touches.
            ('c', Rect::new(-1000., 1080., 1000., 800.)),
        ];
        let on = |side| beside(of, side, all.into_iter());
        assert_eq!([Side::Left, Side::Right, Side::Up, Side::Down].map(on), [None, Some('r'), None, Some('d')]);
    }

    #[test]
    fn a_laptop_below_two_displays_is_beside_the_one_that_it_shares_more_with() {
        let laptop = Rect::new(1600., 1080., 1512., 982.);
        // The second one ends a part of a pixel too low.
        let above = [('l', Rect::new(0., 0., 1920., 1080.)), ('r', Rect::new(1920., 0., 1920., 1080.4))];
        assert_eq!(beside(laptop, Side::Up, above.into_iter()), Some('r'));
        assert_eq!(beside(above[1].1, Side::Down, [('p', laptop)].into_iter()), Some('p'));
    }
}
