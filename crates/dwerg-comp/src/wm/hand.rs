//! A window in the hand, or its border.

use dwerg_layout::{Command, Edges, Point, Rect, Spot, View, WindowId, WindowState, WorkspaceId};
use smithay::{
    input::pointer::{CursorIcon, CursorImageStatus},
    reexports::wayland_server::Resource,
    utils::Serial,
    wayland::shell::xdg::ToplevelSurface,
};

use super::snap::{Snap, snap};
use crate::{State, shell::Holder, surface::root_of};

/// How far the hand goes until a window comes loose from the place that the desktop gave it.
const LOOSE: f64 = 48.;

/// `BTN_LEFT` and `BTN_MIDDLE` of `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;
const MIDDLE: u32 = 0x112;

pub(super) struct Hold {
    holder: Holder,
    window: WindowId,
    /// Where the hand took it, and where it is.
    from: Point,
    at: Point,
    does: Does,
}

#[derive(Clone, Copy)]
enum Does {
    /// It has not come loose yet.
    Tugs,
    /// The window's corner is this far from the hand.
    Carries(Point),
    Pulls,
}

/// What the pointer looks like while it pulls.
fn shape(sides: Edges) -> CursorIcon {
    match (sides.left, sides.right, sides.top, sides.bottom) {
        (true, _, true, _) => CursorIcon::NwResize,
        (true, _, _, true) => CursorIcon::SwResize,
        (_, true, true, _) => CursorIcon::NeResize,
        (_, true, _, true) => CursorIcon::SeResize,
        (true, ..) => CursorIcon::WResize,
        (_, true, ..) => CursorIcon::EResize,
        (_, _, true, _) => CursorIcon::NResize,
        _ => CursorIcon::SResize,
    }
}

/// The sides that a point of a window is next to: a third of it from each edge, and in the middle the nearest corner.
fn near(rect: Rect, at: Point) -> Edges {
    let (x, y) = ((at.x - rect.x) / rect.width.max(1.), (at.y - rect.y) / rect.height.max(1.));
    let middle = |share: f64| (1. / 3. ..=2. / 3.).contains(&share);
    let both = middle(x) == middle(y);
    Edges {
        left: x < 0.5 && (both || !middle(x)),
        right: x >= 0.5 && (both || !middle(x)),
        top: y < 0.5 && (both || !middle(y)),
        bottom: y >= 0.5 && (both || !middle(y)),
    }
}

impl State {
    /// An app gives a window to the hand that pressed on it, or its border at these sides.
    pub(crate) fn window_taken(&mut self, toplevel: &ToplevelSurface, serial: Serial, sides: Option<Edges>) {
        let client = toplevel.wl_surface().client().map(|client| client.id());
        let pressed_there = client.is_some() && self.pressed().is_some_and(|pressed| pressed.client == client);
        let window = self.xdg.window(toplevel.wl_surface()).filter(|_| pressed_there);
        if let Some((window, (holder, from, at))) = window.zip(self.holder_of(serial)) {
            self.take_window(window, sides, holder, from);
            self.window_dragged(at);
        }
    }

    /// A button goes down on a window while Super is held: the left one takes the window, and the middle one the border that
    /// is next to the pointer. False when it is a press like any other.
    pub(crate) fn window_grabbed(&mut self, button: u32) -> bool {
        let held = self.seats.keyboard_handle().is_some_and(|keyboard| keyboard.modifier_state().logo);
        let at = self.pointer();
        let on = self.under(at).filter(|_| held && [LEFT, MIDDLE].contains(&button));
        let Some(window) = on.and_then(|(surface, _)| self.xdg.window(&self.xdg.base(&root_of(&surface)))) else {
            return false;
        };
        let rect = self.desktop.layout().window(window).map(|window| window.rect).unwrap_or_default();
        self.take_window(window, (button == MIDDLE).then(|| near(rect, at)), Holder::Button(button), at);
        true
    }

    fn take_window(&mut self, window: WindowId, sides: Option<Edges>, holder: Holder, from: Point) {
        let fullscreen = self.desktop.layout().window(window).is_none_or(|window| window.state.fullscreen);
        if self.wm.hold.is_some() || self.desktop.view() != View::Desktop || fullscreen {
            return;
        }
        if sides.is_some_and(|sides| !self.begin_pull(window, sides, from)) {
            return;
        }
        let does = if sides.is_some() { Does::Pulls } else { Does::Tugs };
        self.wm.hold = Some(Hold { holder, window, from, at: from, does });
        self.take_hand(holder);
        if let Some(sides) = sides {
            self.set_cursor(CursorImageStatus::Named(shape(sides)));
        }
    }

    /// Whether a window or its border is in the hand, so that no surface hears of the pointer.
    pub(crate) fn has_window(&self) -> bool {
        self.wm.hold.is_some()
    }

    /// Whether it is in this hand.
    pub(crate) fn holds_window(&self, holder: Holder) -> bool {
        self.wm.hold.as_ref().is_some_and(|hold| hold.holder == holder)
    }

    /// Whether the pointer has it.
    pub(crate) fn pointer_has_window(&self) -> bool {
        self.wm.hold.as_ref().is_some_and(|hold| matches!(hold.holder, Holder::Button(_)))
    }

    /// The hand went somewhere else.
    pub(crate) fn window_dragged(&mut self, to: Point) {
        let Some(hold) = &mut self.wm.hold else { return };
        hold.at = to;
        let (window, from, does) = (hold.window, hold.from, hold.does);
        match does {
            Does::Pulls => self.pull_to(to),
            Does::Tugs => self.tug(window, from, to),
            Does::Carries(by) => self.carry(window, to, by),
        }
    }

    /// A window that the desktop gave its place comes loose after a way, in the size it had before and with the hand at the
    /// same share of its width.
    fn tug(&mut self, window: WindowId, from: Point, to: Point) {
        let layout = self.desktop.layout();
        let Some((rect, state)) = layout.window(window).map(|window| (window.rect, window.state)) else { return };
        let (x, y) = ((to.x - from.x).abs(), (to.y - from.y).abs());
        let loose = match layout.is_placed(window) {
            true if state.maximized => y >= LOOSE,
            true => x.max(y) >= LOOSE,
            false => x.max(y) > 0.,
        };
        if !loose {
            return;
        }
        self.apply(Command::Hold(Some(window)));
        let Some(size) = self.desktop.layout().window(window).map(|window| window.rect.size()) else { return };
        let share = (from.x - rect.x) / rect.width.max(1.);
        let by = Point::new(-(share * size.width).round(), -(from.y - rect.y).min(size.height - 1.).round());
        if let Some(hold) = &mut self.wm.hold {
            hold.does = Does::Carries(by);
        }
        self.carry(window, to, by);
    }

    /// Its upper edge does not go under the panel, or nobody could take it there again.
    fn carry(&mut self, window: WindowId, to: Point, by: Point) {
        let layout = self.desktop.layout();
        let Some(rect) = layout.window(window).map(|window| window.rect) else { return };
        let top = self.output_at(to).and_then(|output| layout.work_area(output)).map_or(f64::MIN, |area| area.y);
        let rect = Rect { x: (to.x + by.x).round(), y: (to.y + by.y).round().max(top), ..rect };
        self.apply(Command::SetRect { window, rect });
    }

    /// The hand let go.
    pub(crate) fn drop_window(&mut self) {
        let Some(hold) = self.end_hold() else { return };
        match hold.does {
            Does::Tugs => {}
            Does::Pulls => self.end_pull(),
            Does::Carries(_) => {
                let layout = self.desktop.layout();
                let output = self.output_at(hold.at).and_then(|output| layout.output(output));
                let on = output.and_then(|output| layout.active_workspace(output.id));
                let to = output.and_then(|output| snap(output, hold.at));
                match on {
                    Some(on) => self.drop_at(hold.window, on, to),
                    None => self.apply(Command::Hold(None)),
                }
            }
        }
    }

    fn drop_at(&mut self, window: WindowId, on: WorkspaceId, to: Option<Snap>) {
        match to {
            Some(Snap::Tile(tile)) => self.apply(Command::Put { window, on, spot: Spot::Edge(tile) }),
            Some(Snap::Maximized) => {
                // When it is not maximized any more it is where it was before the hand took it.
                self.apply(Command::Hold(None));
                self.apply(Command::MoveToWorkspace { window, workspace: on });
                let state = self.desktop.layout().window(window).map(|window| window.state);
                if let Some(state) = state {
                    self.apply(Command::SetState { window, state: WindowState { maximized: true, ..state } });
                }
            }
            None => self.apply(Command::Put { window, on, spot: Spot::Own }),
        }
    }

    /// Puts it back where it was. False when there is nothing in the hand.
    pub(crate) fn return_window(&mut self) -> bool {
        let Some(hold) = self.end_hold() else { return false };
        match hold.does {
            Does::Tugs => {}
            Does::Pulls => {
                self.pull_to(hold.from);
                self.end_pull();
            }
            Does::Carries(_) => self.apply(Command::Hold(None)),
        }
        true
    }

    fn end_hold(&mut self) -> Option<Hold> {
        let hold = self.wm.hold.take()?;
        if matches!(hold.does, Does::Pulls) {
            self.set_cursor(CursorImageStatus::default_named());
        }
        self.refresh_pointer();
        Some(hold)
    }

    /// A window is gone, and the hand is empty.
    pub(crate) fn let_go_of(&mut self, window: WindowId) {
        if self.wm.hold.as_ref().is_some_and(|hold| hold.window == window) {
            self.end_hold();
        }
        self.wm.late.remove(&window);
        self.leave_pull(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_pulled_at_the_side_or_corner_next_to_the_pointer() {
        let sides = |x: f64, y: f64| {
            let Edges { left, right, top, bottom } = near(Rect::new(100., 100., 300., 300.), Point::new(x, y));
            [(left, 'l'), (right, 'r'), (top, 't'), (bottom, 'b')]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, c)| *c)
                .collect()
        };
        let all: [String; 6] = [
            sides(110., 110.),
            sides(250., 110.),
            sides(390., 240.),
            sides(390., 390.),
            sides(240., 240.),
            sides(260., 240.),
        ];
        assert_eq!(all, ["lt", "t", "r", "rb", "lt", "rt"]);
    }
}
