//! A window in the hand, or its border.

use dwerg_layout::{Command, Edges, Point, Rect, Size, Spot, View, WindowId, WindowState, WorkspaceId};
use dwerg_settings::keys::Side;
use smithay::{
    input::pointer::{CursorIcon, CursorImageStatus},
    utils::Serial,
    wayland::shell::xdg::ToplevelSurface,
};

use super::{acts::way, snap::Snap};
use crate::{State, input::kept_in, seat::Holder, surface::root_of};

/// How far the hand goes until a window comes loose from the place that the desktop gave it.
const LOOSE: f64 = 48.;

/// `BTN_LEFT` and `BTN_MIDDLE` of `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;

/// `KEY_ENTER`, `KEY_KPENTER` and `KEY_SPACE`.
const DONE: [u32; 3] = [28, 96, 57];
/// How far an arrow key takes a window or its edge, and with Ctrl.
const STEP: f64 = 10.;
const SMALL_STEP: f64 = 1.;

fn arrow(key: u32) -> Option<Side> {
    match key {
        103 => Some(Side::Up),
        105 => Some(Side::Left),
        106 => Some(Side::Right),
        108 => Some(Side::Down),
        _ => None,
    }
}

pub(super) struct Hold {
    holder: Holder,
    pub window: WindowId,
    /// Where the hand took it, and where it is.
    from: Point,
    at: Point,
    does: Does,
}

#[derive(Clone, Copy)]
enum Does {
    /// It has not come loose yet.
    Tugs,
    /// The window's corner is this far from the hand, which has it at this share of its width.
    Carries(Point, f64),
    /// Its border at these sides.
    Pulls(Edges),
    /// It pulls when an arrow key, or the pointer that comes to an edge, has said where.
    Chooses,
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
        let window = self.xdg.window(toplevel.wl_surface());
        if let Some((window, (holder, from, at))) = window.zip(self.holder_of(serial, toplevel.wl_surface())) {
            self.take_window(window, sides, holder, from);
            self.window_dragged(at);
        }
    }

    /// A button goes down on a window while Super is held: the left one takes the window, and the middle one the border that
    /// is next to the pointer. The right one opens its menu. False when it is a press like any other.
    pub(crate) fn window_grabbed(&mut self, button: u32) -> bool {
        let held = self.seats.keyboard_handle().is_some_and(|keyboard| keyboard.modifier_state().logo);
        let at = self.pointer();
        let on = self.under(at).filter(|_| held && [LEFT, MIDDLE, RIGHT].contains(&button));
        let Some(window) = on.and_then(|(surface, _)| self.xdg.window(&self.xdg.base(&root_of(&surface)))) else {
            return false;
        };
        if button == RIGHT {
            self.open_window_menu(window, Some(at));
            return true;
        }
        let rect = self.desktop.layout().window(window).map(|window| window.rect).unwrap_or_default();
        self.take_window(window, (button == MIDDLE).then(|| near(rect, at)), Holder::Button(button), at);
        true
    }

    fn take_window(&mut self, window: WindowId, sides: Option<Edges>, holder: Holder, from: Point) {
        let fullscreen = self.desktop.layout().window(window).is_none_or(|window| window.state.fullscreen);
        let busy = self.wm.hold.is_some() || self.shell_modal().is_some();
        if busy || self.desktop.view() != View::Desktop || fullscreen {
            return;
        }
        if sides.is_some_and(|sides| !self.begin_pull(window, sides, from)) {
            return;
        }
        let does = sides.map_or(Does::Tugs, Does::Pulls);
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
        self.wm.hold.as_ref().is_some_and(|hold| matches!(hold.holder, Holder::Button(_) | Holder::Keys))
    }

    /// Gives a window to the arrow keys and to the pointer, which goes to its middle. It is let go by enter or a click.
    pub(super) fn take_by_keys(&mut self, window: WindowId, resize: bool) {
        let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) else { return };
        if self.wm.hold.is_some() || self.shell_modal().is_some() || self.desktop.view() != View::Desktop {
            return;
        }
        self.apply(Command::ActivateWindow(window));
        self.pointer_goes_to(Point::new(rect.x + (rect.width / 2.).round(), rect.y + (rect.height / 2.).round()));
        let at = self.pointer();
        let does = if resize { Does::Chooses } else { Does::Tugs };
        self.wm.hold = Some(Hold { holder: Holder::Keys, window, from: at, at, does });
        self.take_hand(Holder::Keys);
        self.set_cursor(CursorImageStatus::Named(CursorIcon::Move));
    }

    /// A key while they have a window: nobody else hears of it. False when they have none.
    pub(crate) fn key_moves_window(&mut self, key: u32) -> bool {
        if !self.holds_window(Holder::Keys) {
            return false;
        }
        if DONE.contains(&key) {
            self.drop_window();
        } else if let Some(side) = arrow(key) {
            self.step_window(side);
            self.repeat_key(key, move |state| state.step_window(side));
        }
        true
    }

    fn step_window(&mut self, side: Side) {
        let Some(hold) = self.wm.hold.as_ref().filter(|hold| hold.holder == Holder::Keys) else { return };
        let pulls = match hold.does {
            Does::Chooses => Edges::default(),
            Does::Pulls(sides) => sides,
            _ => return self.step_pointer(side),
        };
        let across = matches!(side, Side::Left | Side::Right);
        if if across { pulls.left || pulls.right } else { pulls.top || pulls.bottom } {
            return self.step_pointer(side);
        }
        // The first key for this way says which edge it is, and moves nothing.
        let (left, right) = (side == Side::Left || pulls.left, side == Side::Right || pulls.right);
        self.pull_by_keys(Edges {
            left,
            right,
            top: side == Side::Up || pulls.top,
            bottom: side == Side::Down || pulls.bottom,
        });
    }

    fn step_pointer(&mut self, side: Side) {
        let small = self.seats.keyboard_handle().is_some_and(|keyboard| keyboard.modifier_state().ctrl);
        let ((x, y), step) = (way(side), if small { SMALL_STEP } else { STEP });
        let at = self.pointer();
        self.pointer_goes_to(Point::new(at.x + x * step, at.y + y * step));
    }

    /// Has the keys pull these sides, from where they are.
    fn pull_by_keys(&mut self, sides: Edges) {
        let Some((window, from, does)) = self.wm.hold.as_ref().map(|hold| (hold.window, hold.from, hold.does)) else {
            return;
        };
        let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) else { return };
        let middle = |start: f64, long: f64, near: bool, far: bool| match (near, far) {
            (true, _) => start,
            (_, true) => start + long,
            _ => start + (long / 2.).round(),
        };
        let at = Point::new(
            middle(rect.x, rect.width, sides.left, sides.right),
            middle(rect.y, rect.height, sides.top, sides.bottom),
        );
        let before = if let Does::Pulls(sides) = does { sides } else { Edges::default() };
        if !self.begin_pull(window, sides, at) {
            return;
        }
        // Escape takes back what was pulled the other way before as well.
        let from = Point::new(
            if before.left || before.right { from.x } else { at.x },
            if before.top || before.bottom { from.y } else { at.y },
        );
        if let Some(hold) = &mut self.wm.hold {
            (hold.from, hold.at, hold.does) = (from, at, Does::Pulls(sides));
        }
        self.pointer_goes_to(at);
        self.set_cursor(CursorImageStatus::Named(shape(sides)));
    }

    /// The pointer looks for an edge to pull.
    fn choose_side(&mut self, window: WindowId, to: Point) {
        let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) else { return };
        let (right, bottom) = (rect.x + rect.width - 1., rect.y + rect.height - 1.);
        let sides = Edges { left: to.x <= rect.x, right: to.x >= right, top: to.y <= rect.y, bottom: to.y >= bottom };
        if sides != Edges::default() {
            self.pull_by_keys(sides);
        }
    }

    /// The hand went somewhere else.
    pub(crate) fn window_dragged(&mut self, to: Point) {
        let Some(hold) = &mut self.wm.hold else { return };
        hold.at = to;
        let (window, from, does) = (hold.window, hold.from, hold.does);
        match does {
            Does::Pulls(_) => self.pull_to(to),
            Does::Tugs => self.tug(window, from, to),
            Does::Carries(by, _) => self.carry(window, to, by),
            Does::Chooses => self.choose_side(window, to),
        }
    }

    /// A window in the hand has chosen its size, which it had none of when it came loose. False when it is not in the hand.
    pub(crate) fn window_fits_hand(&mut self, window: WindowId, size: Size) -> bool {
        let Some(hold) = self.wm.hold.as_mut().filter(|hold| hold.window == window) else { return false };
        let Does::Carries(by, share) = &mut hold.does else { return false };
        *by = Point::new(-(*share * size.width).round(), by.y.max(1. - size.height).round());
        let (by, at) = (*by, hold.at);
        self.apply(Command::SetSize { window, size });
        self.carry(window, at, by);
        true
    }

    /// Before a window becomes something else: what the hand does with it is done, as far as it got.
    pub(crate) fn window_leaves_hand(&mut self, window: WindowId) {
        if self.wm.hold.as_ref().is_some_and(|hold| hold.window == window) {
            self.end_mark();
            self.drop_window();
        }
        if self.pulled_size(window).is_some() {
            self.finish_pull();
        }
    }

    /// The displays are about to change. Says where the window in the hand is, for [`State::outputs_changed`].
    pub(crate) fn outputs_change(&mut self) -> Option<Point> {
        // The layout takes the windows along from where the hand has them.
        self.finish_pull();
        self.held_at()
    }

    fn held_at(&self) -> Option<Point> {
        let window = self.desktop.layout().window(self.wm.hold.as_ref()?.window)?;
        Some(Point::new(window.rect.x, window.rect.y))
    }

    /// The displays have changed. The pointer is on one of them, and the hand goes on with its window where that has come to.
    pub(crate) fn outputs_changed(&mut self, before: Option<Point>) {
        let rects: Vec<_> = self.outputs.ids().into_iter().filter_map(|id| self.outputs.rect(id)).collect();
        let (x, y) = before.zip(self.held_at()).map_or((0., 0.), |(was, is)| (is.x - was.x, is.y - was.y));
        let moved = |at: Point| Point::new(at.x + x, at.y + y);
        let by_pointer = self.wm.hold.is_none() || self.pointer_has_window();
        if by_pointer {
            let at = moved(self.pointer());
            self.set_pointer(kept_in(&rects, at, at));
        }
        let Some(hold) = &mut self.wm.hold else { return };
        (hold.from, hold.at) = (moved(hold.from), moved(hold.at));
        let (window, at, does) = (hold.window, hold.at, hold.does);
        if matches!(does, Does::Pulls(sides) if !self.begin_pull(window, sides, at)) {
            return self.drop_window();
        }
        self.window_dragged(kept_in(&rects, at, at));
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
        self.keep_corner(window, false, false);
        let Some(size) = self.desktop.layout().window(window).map(|window| window.rect.size()) else { return };
        let share = (from.x - rect.x) / rect.width.max(1.);
        let by = Point::new(-(share * size.width).round(), -(from.y - rect.y).min(size.height - 1.).round());
        if let Some(hold) = &mut self.wm.hold {
            hold.does = Does::Carries(by, share);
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
        self.aim(window, to);
    }

    /// The hand let go.
    pub(crate) fn drop_window(&mut self) {
        let to = self.wm.mark.as_ref().map(|mark| mark.to);
        let Some(hold) = self.end_hold() else { return };
        match hold.does {
            Does::Tugs | Does::Chooses => {}
            Does::Pulls(_) => self.end_pull(),
            Does::Carries(..) => {
                let output = self.output_at(hold.at);
                match output.and_then(|output| self.desktop.layout().active_workspace(output)) {
                    Some(on) => self.drop_at(hold.window, on, to),
                    None => self.apply(Command::Hold(None)),
                }
            }
        }
        self.window_put(hold.window);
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
            Does::Tugs | Does::Chooses => {}
            Does::Pulls(_) => {
                self.pull_to(hold.from);
                self.end_pull();
            }
            Does::Carries(..) => self.apply(Command::Hold(None)),
        }
        self.window_put(hold.window);
        true
    }

    fn end_hold(&mut self) -> Option<Hold> {
        let hold = self.wm.hold.take()?;
        self.end_mark();
        if matches!(hold.does, Does::Pulls(_)) || hold.holder == Holder::Keys {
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
        self.waits_no_more(window);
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
