//! A window in the hand, or its border.

use dwerg_layout::{Command, Edges, OutputId, Point, Rect, Size, Spot, View, WindowId, WindowState, WorkspaceId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_settings::{Modifier, keys::Side};
use smithay::{
    input::pointer::{CursorIcon, CursorImageStatus},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Serial,
};

use super::{acts::way, snap::Snap};
use crate::{
    State,
    desktop::Hand,
    input::kept_in,
    seat::{Below, Holder},
    surface::root_of,
};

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
    /// Where the hand took it, and where it is. That of the keys is at the middle of the window or at the edge that they
    /// pull, also where that is beyond the displays and the pointer can not follow.
    from: Point,
    at: Point,
    does: Does,
    motion: dwerg_anim::Hand,
}

#[derive(Clone, Copy)]
enum Does {
    /// It has not come loose yet.
    Tugs,
    Carries(Grip),
    /// Its border at these sides.
    Pulls(Edges),
    /// It pulls when an arrow key, or the pointer that comes to an edge, has said where.
    Chooses,
}

impl Hold {
    /// The window that is carried, and where the hand is.
    pub(super) fn carried(&self) -> Option<(WindowId, Point)> {
        matches!(self.does, Does::Carries(_)).then_some((self.window, self.at))
    }
}

/// How the hand has a window.
#[derive(Clone, Copy)]
pub(super) struct Grip {
    /// From the hand to the corner of the window.
    by: Point,
    /// The share of its width that is left of the hand.
    share: f64,
}

impl Grip {
    /// The same in another size.
    fn on(self, size: Size) -> Self {
        let by = Point::new(-(self.share * size.width).round(), self.by.y.max(1. - size.height).round());
        Self { by, ..self }
    }
}

/// Where the hand and its window were before the displays changed.
pub(crate) struct Before {
    window: Point,
    /// The display under the hand and its corner.
    display: Option<(OutputId, Point)>,
}

/// What the pointer looks like while it pulls.
pub(crate) fn shape(sides: Edges) -> CursorIcon {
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

fn corner(rect: Rect) -> Point {
    Point::new(rect.x, rect.y)
}

fn moved(at: Point, (x, y): (f64, f64)) -> Point {
    Point::new(at.x + x, at.y + y)
}

/// Where a step of a key takes the middle of a window. It does not leave the displays, and one that is beyond them does not
/// go farther.
fn stepped(displays: &[Rect], from: Point, to: Point) -> Point {
    let beyond = |at: Point| {
        let off = |at: f64, start: f64, long: f64| (start - at).max(at - (start + long - 1.)).max(0.);
        let all = displays.iter().map(|rect| off(at.x, rect.x, rect.width) + off(at.y, rect.y, rect.height));
        all.fold(f64::INFINITY, f64::min)
    };
    if beyond(to) <= beyond(from) {
        to
    } else if displays.iter().any(|rect| rect.contains(from)) {
        kept_in(displays, from, to)
    } else {
        from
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
    pub(crate) fn window_taken(&mut self, root: &WlSurface, serial: Serial, sides: Option<Edges>) {
        let window = self.xdg.window(root);
        if let Some((window, (holder, from, at))) = window.zip(self.holder_of(serial, root)) {
            self.take_window(window, sides, holder, from);
            self.window_dragged(at);
        }
    }

    /// A button goes down on a window while the key for that is held: the left one takes the window, and the middle one the
    /// border that is next to the pointer. The right one opens its menu, or the user has these two the other way round.
    /// The border around a window and its title bar need no key.
    /// False when it is a press like any other.
    pub(crate) fn window_grabbed(&mut self, button: u32) -> bool {
        let at = self.pointer();
        let bar = match self.frame_below(at) {
            Some(Below::Border(window, sides)) => {
                if button == LEFT {
                    self.take_window(window, Some(sides), Holder::Button(button), at);
                }
                return true;
            }
            Some(Below::Bar(window, on)) => Some((window, on)),
            _ => None,
        };
        let state = self.seats.keyboard_handle().map(|keyboard| keyboard.modifier_state()).unwrap_or_default();
        let windows = &self.settings.windows;
        let held = match windows.modifier {
            Modifier::Super => state.logo,
            Modifier::Alt => state.alt,
            Modifier::None => false,
        };
        let (menu, pulls) = if windows.modifier_resizes { (MIDDLE, RIGHT) } else { (RIGHT, MIDDLE) };
        let of_surface = |(surface, _)| self.xdg.window(&self.xdg.base(&root_of(&surface)));
        let on = bar.map(|(window, _)| window).or_else(|| self.under(at).and_then(of_surface));
        let Some(window) = on.filter(|_| held && [LEFT, MIDDLE, RIGHT].contains(&button)) else {
            if let Some((window, on)) = bar {
                self.bar_pressed(window, on, Hand::Button(button), at);
            }
            return bar.is_some();
        };
        if button == menu {
            self.open_window_menu(window, Some(at));
            return true;
        }
        let rect = self.desktop.layout().window(window).map(|window| window.rect).unwrap_or_default();
        self.take_window(window, (button == pulls).then(|| near(rect, at)), Holder::Button(button), at);
        true
    }

    pub(crate) fn take_window(&mut self, window: WindowId, sides: Option<Edges>, holder: Holder, from: Point) {
        let window = if sides.is_some() { window } else { self.desktop.layout().whole_of(window) };
        let fullscreen = self.desktop.layout().window(window).is_none_or(|window| window.state.fullscreen);
        let busy = self.wm.hold.is_some() || self.wm.pull.as_ref().is_some_and(|pull| !pull.ends) || self.is_modal();
        if busy || self.desktop.view() != View::Desktop || fullscreen {
            return;
        }
        if sides.is_some_and(|sides| !self.begin_pull(window, sides, from)) {
            return;
        }
        // At once, unlike one whose content is dragged.
        self.raise_pressed();
        self.end_held(Reason::Desktop);
        self.wm.dropped.remove(&window);
        let does = sides.map_or(Does::Tugs, Does::Pulls);
        self.wm.hold = Some(Hold {
            holder,
            window,
            from,
            at: from,
            does,
            motion: dwerg_anim::Hand::at(self.now(), from.x, from.y),
        });
        self.catch_player(window);
        self.take_hand(holder);
        if let Some(sides) = sides {
            self.set_cursor(CursorImageStatus::Named(shape(sides)));
        }
    }

    /// The same for a hand that carries something, which has this window go along from now on. One that did not lie under
    /// the hand is `loose` at once. False when it can not have it.
    pub(crate) fn take_along(&mut self, window: WindowId, holder: Holder, from: Point, loose: bool) -> bool {
        self.take_window(window, None, holder, from);
        let Some(whole) = self.wm.hold.as_ref().filter(|hold| hold.holder == holder).map(|hold| hold.window) else {
            return false;
        };
        if loose {
            self.loosen(whole, from);
        }
        true
    }

    /// Whether a window or its border is in the hand, so that no surface hears of the pointer.
    pub(crate) fn has_window(&self) -> bool {
        self.wm.hold.is_some()
    }

    /// Whether this window is in a hand, or its border.
    pub(crate) fn is_in_hand(&self, window: WindowId) -> bool {
        self.wm.hold.as_ref().is_some_and(|hold| hold.window == window)
    }

    /// Whether it is in this hand.
    pub(crate) fn holds_window(&self, holder: Holder) -> bool {
        self.wm.hold.as_ref().is_some_and(|hold| hold.holder == holder)
    }

    /// Whether the pointer has it.
    pub(crate) fn pointer_has_window(&self) -> bool {
        self.wm.hold.as_ref().is_some_and(|hold| matches!(hold.holder, Holder::Button(_) | Holder::Keys))
    }

    /// Gives a window to the arrow keys and to the pointer, which goes to its middle. It is let go by enter or a click, and
    /// no edge of a display takes it.
    pub(super) fn take_by_keys(&mut self, window: WindowId, resize: bool) {
        let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) else { return };
        if self.wm.hold.is_some() || self.is_modal() || self.desktop.view() != View::Desktop {
            return;
        }
        self.apply(Command::ActivateWindow(window));
        let window = if resize { window } else { self.desktop.layout().whole_of(window) };
        let at = Point::new(rect.x + (rect.width / 2.).round(), rect.y + (rect.height / 2.).round());
        self.put_pointer_near(at);
        let does = if resize { Does::Chooses } else { Does::Tugs };
        self.wm.hold = Some(Hold {
            holder: Holder::Keys,
            window,
            from: at,
            at,
            does,
            motion: dwerg_anim::Hand::at(self.now(), at.x, at.y),
        });
        self.take_hand(Holder::Keys);
        self.set_cursor(CursorImageStatus::Named(CursorIcon::Move));
    }

    /// Has the pointer as near to a place as it can get, which pulls at nothing.
    fn put_pointer_near(&mut self, at: Point) {
        self.pointer_put(kept_in(&self.displays(), at, at));
    }

    fn displays(&self) -> Vec<Rect> {
        self.outputs.ids().into_iter().filter_map(|id| self.outputs.rect(id)).collect()
    }

    /// A key while they have a window: no app hears of it, and of the desktop's own only what works over everything is done.
    /// False when they have none.
    pub(crate) fn key_moves_window(&mut self, key: u32) -> bool {
        if !self.holds_window(Holder::Keys) {
            return false;
        }
        if DONE.contains(&key) {
            self.drop_window();
        } else if let Some(side) = arrow(key) {
            self.step_window(side);
            self.repeat_key(key, move |state| state.step_window(side));
        } else {
            self.key_is_bound(key);
        }
        true
    }

    fn step_window(&mut self, side: Side) {
        let Some(hold) = self.wm.hold.as_ref().filter(|hold| hold.holder == Holder::Keys) else { return };
        let small = self.seats.keyboard_handle().is_some_and(|keyboard| keyboard.modifier_state().ctrl);
        let ((x, y), step) = (way(side), if small { SMALL_STEP } else { STEP });
        let by = (x * step, y * step);
        let pulls = match hold.does {
            Does::Chooses => Edges::default(),
            Does::Pulls(sides) => sides,
            _ => return self.step_carried(by),
        };
        let across = matches!(side, Side::Left | Side::Right);
        if if across { pulls.left || pulls.right } else { pulls.top || pulls.bottom } {
            return self.step_edge(by);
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

    /// Moves an edge from where it is, and not from where the hand is, which may have gone past what the window can be.
    fn step_edge(&mut self, by: (f64, f64)) {
        let Some(at) = self.wm.hold.as_ref().map(|hold| hold.at) else { return };
        let to = self.hand_at_border(moved(self.hand_at_border(at), by));
        self.window_dragged(to);
        self.put_pointer_near(to);
    }

    /// Moves a window from where it is, which is not where the hand is when it can not go farther.
    fn step_carried(&mut self, by: (f64, f64)) {
        let Some((window, from, at, does)) =
            self.wm.hold.as_ref().map(|hold| (hold.window, hold.from, hold.at, hold.does))
        else {
            return;
        };
        let grip = if let Does::Carries(grip) = does {
            grip
        } else {
            let Some(grip) = self.loosen(window, from) else { return };
            self.lay(window, at, grip);
            grip
        };
        let hand = |state: &Self| Some(moved(state.held_at()?, (-grip.by.x, -grip.by.y)));
        let Some(at) = hand(self) else { return };
        self.lay(window, stepped(&self.displays(), at, moved(at, by)), grip);
        let Some(at) = hand(self) else { return };
        if let Some(hold) = &mut self.wm.hold {
            hold.at = at;
        }
        self.aim(window, at);
        self.put_pointer_near(at);
    }

    /// Has the keys pull these sides, from where they are.
    fn pull_by_keys(&mut self, sides: Edges) {
        self.pull_to_the_end();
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
            // There is no border that way, and the one before is still pulled.
            if let Some(at) = self.wm.hold.as_ref().map(|hold| hold.at).filter(|_| before != Edges::default()) {
                self.begin_pull(window, before, at);
            }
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
        self.put_pointer_near(at);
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

    /// The pointer went from one place to another. Where the keys have a window it may not have been before.
    pub(crate) fn window_dragged_by_pointer(&mut self, from: Point, to: Point) {
        let Some(hold) = &self.wm.hold else { return };
        let to = match (hold.holder, hold.does) {
            (Holder::Keys, Does::Tugs | Does::Carries(_) | Does::Pulls(_)) => {
                moved(hold.at, (to.x - from.x, to.y - from.y))
            }
            _ => to,
        };
        self.window_dragged(to);
    }

    /// The hand went somewhere else.
    pub(crate) fn window_dragged(&mut self, to: Point) {
        let now = self.now();
        let Some(hold) = &mut self.wm.hold else { return };
        hold.motion.moved(now, to.x, to.y);
        hold.at = to;
        let (window, from, does) = (hold.window, hold.from, hold.does);
        match does {
            Does::Pulls(_) => self.pull_to(to),
            Does::Tugs => self.tug(window, from, to),
            Does::Carries(grip) => self.carry(window, to, grip),
            Does::Chooses => self.choose_side(window, to),
        }
    }

    /// A window in the hand, or let go from it, has chosen its size, which it had none of when it came loose. False when
    /// no hand had it.
    pub(crate) fn window_fits_hand(&mut self, window: WindowId, size: Size) -> bool {
        let hold = self.wm.hold.as_mut().filter(|hold| hold.window == window);
        if let Some((at, Does::Carries(grip))) = hold.map(|hold| (hold.at, &mut hold.does)) {
            *grip = grip.on(size);
            let grip = *grip;
            self.apply(Command::SetSize { window, size });
            self.carry(window, at, grip);
        } else if let Some((at, grip)) = self.wm.dropped.remove(&window) {
            self.apply(Command::SetSize { window, size });
            self.lay(window, at, grip.on(size));
        } else {
            return false;
        }
        true
    }

    /// Before a window becomes something else: what the hand does with it is done, as far as it got.
    pub(crate) fn window_leaves_hand(&mut self, window: WindowId) {
        if self.wm.hold.as_ref().is_some_and(|hold| hold.window == window) {
            self.end_mark();
            self.drop_window();
        }
        self.wm.dropped.remove(&window);
        if self.pulled_size(window).is_some() {
            self.finish_pull();
        }
    }

    /// The displays are about to change. What it says is for [`State::outputs_changed`].
    pub(crate) fn outputs_change(&mut self) -> Option<Before> {
        // The layout takes the windows along from where the hand has them.
        self.pull_to_the_end();
        let at = self.wm.hold.as_ref()?.at;
        let display = self.output_at(at).and_then(|id| Some((id, corner(self.outputs.rect(id)?))));
        Some(Before { window: self.held_at()?, display })
    }

    /// Where the hand is that has a window or its border.
    pub(crate) fn window_held_at(&self) -> Option<Point> {
        self.wm.hold.as_ref().map(|hold| hold.at)
    }

    fn held_at(&self) -> Option<Point> {
        let window = self.desktop.layout().window(self.wm.hold.as_ref()?.window)?;
        Some(corner(window.rect))
    }

    /// The displays have changed. The pointer is on one of them, and the hand goes on with its window where that has come to.
    /// One that carries it over a display that is still there stays on that.
    pub(crate) fn outputs_changed(&mut self, before: Option<Before>) {
        let rects = self.displays();
        let carries = self.wm.hold.as_ref().is_some_and(|hold| matches!(hold.does, Does::Carries(_)));
        let went = |before: Before| {
            let display = before.display.filter(|_| carries);
            let display = display.and_then(|(id, was)| Some((was, corner(self.outputs.rect(id)?))));
            let (was, is) = display.or_else(|| Some((before.window, self.held_at()?)))?;
            Some((is.x - was.x, is.y - was.y))
        };
        let by = before.and_then(went).unwrap_or_default();
        let by_pointer = self.wm.hold.is_none() || self.pointer_has_window();
        if by_pointer {
            let at = moved(self.pointer(), by);
            self.set_pointer(kept_in(&rects, at, at));
        }
        let Some(hold) = &mut self.wm.hold else { return };
        (hold.from, hold.at) = (moved(hold.from, by), moved(hold.at, by));
        let (window, at, does, keys) = (hold.window, hold.at, hold.does, hold.holder == Holder::Keys);
        if matches!(does, Does::Pulls(sides) if !self.begin_pull(window, sides, at)) {
            return self.drop_window();
        }
        self.window_dragged(if keys { at } else { kept_in(&rects, at, at) });
    }

    /// A window that the desktop gave its place comes loose after a way, in the size it had before and with the hand at the
    /// same share of its width.
    fn tug(&mut self, window: WindowId, from: Point, to: Point) {
        let layout = self.desktop.layout();
        let Some(state) = layout.window(window).map(|window| window.state) else { return };
        let (x, y) = ((to.x - from.x).abs(), (to.y - from.y).abs());
        let loose = match layout.is_placed(window) {
            true if state.maximized => y >= LOOSE,
            true => x.max(y) >= LOOSE,
            false => x.max(y) > 0.,
        };
        if loose && let Some(grip) = self.loosen(window, from) {
            self.carry(window, to, grip);
        }
    }

    fn loosen(&mut self, window: WindowId, from: Point) -> Option<Grip> {
        let rect = self.desktop.layout().window(window)?.rect;
        self.apply(Command::Hold(Some(window)));
        self.keep_corner(window, false, false);
        let size = self.desktop.layout().window(window)?.rect.size();
        let share = (from.x - rect.x) / rect.width.max(1.);
        let grip = Grip { by: Point::new(0., rect.y - from.y), share }.on(size);
        if let Some(hold) = &mut self.wm.hold {
            hold.does = Does::Carries(grip);
        }
        Some(grip)
    }

    fn carry(&mut self, window: WindowId, to: Point, grip: Grip) {
        self.lay(window, to, grip);
        self.aim(window, to);
    }

    /// Has a window lie where the hand has it. Its upper edge does not go under the panel, or nobody could take it there
    /// again.
    fn lay(&mut self, window: WindowId, to: Point, Grip { by, .. }: Grip) {
        let layout = self.desktop.layout();
        let Some(rect) = layout.window(window).map(|window| window.rect) else { return };
        let top = self.output_at(to).and_then(|output| layout.work_area(output)).map_or(f64::MIN, |area| area.y);
        let rect = Rect { x: (to.x + by.x).round(), y: (to.y + by.y).round().max(top), ..rect };
        self.apply(Command::SetRect { window, rect });
    }

    /// The hand let go.
    pub(crate) fn drop_window(&mut self) {
        let to = self.wm.mark.as_ref().map(|mark| mark.to);
        let Some(hold) = self.end_hold() else { return };
        match hold.does {
            Does::Tugs | Does::Chooses => {}
            Does::Pulls(_) => self.end_pull(),
            Does::Carries(grip) => {
                if to.is_none() && self.xdg.is_sizeless(hold.window) {
                    self.wm.dropped.insert(hold.window, (hold.at, grip));
                }
                let speed = hold.motion.speed(self.now());
                let landing = self.land_player(hold.window, hold.at, speed);
                let output = self.output_at(kept_in(&self.displays(), hold.at, hold.at));
                match output.and_then(|output| self.desktop.layout().active_workspace(output)) {
                    Some(on) => self.drop_at(hold.window, on, to),
                    None => self.apply(Command::Hold(None)),
                }
                if let Some((from, hide)) = landing {
                    self.fit_videos();
                    self.settle_player(hold.window, from, hide, speed);
                }
            }
        }
        self.window_put(hold.window);
        if matches!(to, Some(Snap::Tile(_))) {
            self.offer_room(hold.window);
        }
    }

    fn drop_at(&mut self, window: WindowId, on: WorkspaceId, to: Option<Snap>) {
        match to {
            Some(Snap::Tile(tile)) => self.apply(Command::Put { window, on, spot: Spot::Edge(tile) }),
            Some(Snap::Place(place)) => {
                let lands = self.desktop.layout().lands(window, on, place).is_some();
                self.apply(Command::Put { window, on, spot: if lands { Spot::At(place) } else { Spot::Own } });
            }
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
            Does::Carries(..) => {
                self.apply(Command::Hold(None));
                self.apply(Command::EndPress);
            }
        }
        self.window_put(hold.window);
        true
    }

    fn end_hold(&mut self) -> Option<Hold> {
        let hold = self.wm.hold.take()?;
        self.end_mark();
        self.wm.drift = None;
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
        if self.desktop.is_lifted(window) {
            // What is left of it goes back, or the one it belonged to.
            self.desktop.forget_lifted(window);
            self.set_preview_down(false);
        }
        self.forget_player(window);
        self.tow_lost(window);
        self.wm.late.remove(&window);
        self.wm.dropped.remove(&window);
        self.waits_no_more(window);
        self.switch_loses(window);
        self.leave_pull(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_takes_the_middle_of_a_window_no_farther_off_the_displays() {
        let displays = [Rect::new(0., 0., 1000., 800.), Rect::new(1000., 0., 500., 400.)];
        let step = |from: (f64, f64), to: (f64, f64)| {
            let Point { x, y } = stepped(&displays, Point::new(from.0, from.1), Point::new(to.0, to.1));
            (x, y)
        };
        assert_eq!(step((995., 100.), (1005., 100.)), (1005., 100.), "to the display beside it");
        assert_eq!(step((995., 600.), (1005., 600.)), (999., 600.), "up to the edge");
        assert_eq!(step((1520., 100.), (1530., 100.)), (1520., 100.));
        assert_eq!(step((1520., 100.), (1510., 100.)), (1510., 100.), "back");
        assert_eq!(step((1520., 100.), (1520., 110.)), (1520., 110.), "along the edge");
    }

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
