//! What keeps the pointer from going its way: a lock or a confinement that an app asked for, and the screen of a fullscreen
//! game. And how far a mouse went, for an app that wants to know that instead of a place.
//!
//! A lock holds while its window has the keyboard, whatever is drawn over the window meanwhile and wherever its output goes.

use std::cell::RefCell;

use dwerg_layout::{Point, Rect, View};
use smithay::{
    input::pointer::{PointerHandle, RelativeMotionEvent},
    reexports::wayland_server::{
        DisplayHandle, Resource,
        protocol::{wl_pointer::WlPointer, wl_surface::WlSurface},
    },
    utils::{Logical, Rectangle, Serial},
    wayland::{
        compositor::{RectangleKind, RegionAttributes, SurfaceAttributes, with_states},
        pointer_constraints::{
            ConstraintRemove, PointerConstraint, PointerConstraintsHandler, PointerConstraintsState,
            with_pointer_constraint,
        },
        pointer_warp::{PointerWarpHandler, PointerWarpManager},
        relative_pointer::RelativePointerManagerState,
    },
};

use crate::{
    State,
    surface::{points, root_of, takes_input},
};

/// The surface that has the pointer to itself.
#[derive(Debug)]
pub(super) struct Held {
    surface: WlSurface,
    /// The point that the pointer does not leave, for a lock: from the corner of the window, which the app can not move.
    at: Option<Point>,
}

/// The globals of this.
pub(super) struct Globals {
    _constraints: PointerConstraintsState,
    _relative: RelativePointerManagerState,
    _warp: PointerWarpManager,
}

impl Globals {
    pub fn new(display: &DisplayHandle) -> Self {
        Self {
            _constraints: PointerConstraintsState::new::<State>(display),
            _relative: RelativePointerManagerState::new::<State>(display),
            _warp: PointerWarpManager::new::<State>(display),
        }
    }
}

/// How many rectangles a region is taken for what it is with. More than any program has, of those that mean something by
/// them, and few enough to go through for each motion of a mouse.
const MOST_RECTS: usize = 1024;
/// How many rectangles a region of a constraint is split with. Each of them is held against all the parts before it.
const MOST_SPLIT: usize = 64;

/// Where a pointer gets to that wants to go from one point to another and does not leave these rectangles. It goes along
/// their edges, and on from one to the next where they touch.
pub(crate) fn kept_in(rects: &[Rect], from: Point, to: Point) -> Point {
    let holds = |at: Point| rects.iter().find(|rect| rect.contains(at));
    if holds(to).is_some() {
        return to;
    }
    let Some(mut rect) = holds(from).or(rects.first()) else { return to };
    let side = |at: f64, start: f64, length: f64| at.min(start + length - 1.).max(start);
    loop {
        let at = Point::new(side(to.x, rect.x, rect.width), side(to.y, rect.y, rect.height));
        let on = |at: f64, to: f64| at + (to - at).clamp(-1., 1.);
        let (x, y) = (on(at.x, to.x), on(at.y, to.y));
        // Each is nearer than the one before, so this ends.
        let next = [Point::new(x, at.y), Point::new(at.x, y)].into_iter().filter(|next| *next != at).find_map(holds);
        match next.filter(|next| *next != rect) {
            Some(next) => rect = next,
            None => return at,
        }
    }
}

/// The parts of a rectangle that another one does not cover.
fn without(rect: Rect, hole: Rect) -> impl Iterator<Item = Rect> {
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let (left, top) = (hole.x.clamp(rect.x, right), hole.y.clamp(rect.y, bottom));
    let (hole_right, hole_bottom) = (hole.x + hole.width, hole.y + hole.height);
    let (end, low) = (hole_right.clamp(rect.x, right), hole_bottom.clamp(rect.y, bottom));
    let all = if end > left && low > top {
        [
            Rect::new(rect.x, rect.y, rect.width, top - rect.y),
            Rect::new(rect.x, low, rect.width, bottom - low),
            Rect::new(rect.x, top, left - rect.x, low - top),
            Rect::new(end, top, right - end, low - top),
        ]
    } else {
        [rect, Rect::default(), Rect::default(), Rect::default()]
    };
    all.into_iter().filter(|rect| rect.width > 0. && rect.height > 0.)
}

/// The rectangle around all that a region adds.
fn around(region: &RegionAttributes) -> Rect {
    let mut rects =
        region.rects.iter().filter(|(kind, _)| matches!(kind, RectangleKind::Add)).map(|(_, rect)| rect_of(rect));
    let first = rects.next().unwrap_or_default();
    rects.fold(first, |a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
        Rect::new(x, y, right - x, bottom - y)
    })
}

fn rect_of(rect: &Rectangle<i32, Logical>) -> Rect {
    Rect::new(rect.loc.x.into(), rect.loc.y.into(), rect.size.w.into(), rect.size.h.into())
}

/// A region as rectangles that do not cover each other.
fn parts(region: &RegionAttributes) -> Vec<Rect> {
    let mut parts = Vec::new();
    for (kind, rect) in &region.rects {
        let rect = rect_of(rect);
        parts = parts.into_iter().flat_map(|part| without(part, rect)).collect();
        if matches!(kind, RectangleKind::Add) && rect.width > 0. && rect.height > 0. {
            parts.push(rect);
        }
        if parts.len() > MOST_RECTS {
            return vec![around(region)];
        }
    }
    parts
}

/// The part of a surface that a constraint of it is for, as its last commit has it.
#[derive(Default)]
struct Part {
    /// The region that was split for it, each rectangle with whether it adds.
    split: Option<Vec<(bool, Rect)>>,
    /// None for all of the surface.
    rects: Option<Vec<Rect>>,
}

impl Part {
    /// Takes over the region of a commit. True if it had to be split, which one that is the same as before has not.
    fn set(&mut self, region: Option<&RegionAttributes>) -> bool {
        let Some(region) = region.filter(|region| region.rects.len() <= MOST_SPLIT) else {
            *self = Self { split: None, rects: region.map(|region| vec![around(region)]) };
            return false;
        };
        let adds = |kind: &RectangleKind| matches!(kind, RectangleKind::Add);
        let said = region.rects.iter().map(|(kind, rect)| (adds(kind), rect_of(rect)));
        if self.split.as_ref().is_some_and(|split| said.clone().eq(split.iter().copied())) {
            return false;
        }
        *self = Self { split: Some(said.collect()), rects: Some(parts(region)) };
        true
    }
}

fn with_part<T>(surface: &WlSurface, f: impl FnOnce(&mut Part) -> T) -> T {
    with_states(surface, |states| f(&mut states.data_map.get_or_insert(RefCell::<Part>::default).borrow_mut()))
}

fn is_constrained(surface: &WlSurface, pointer: &PointerHandle<State>) -> bool {
    with_pointer_constraint(surface, pointer, |constraint| constraint.is_some())
}

/// Whether the part that a constraint of a surface is for has this point.
fn is_in(surface: &WlSurface, at: Point) -> bool {
    with_part(surface, |part| part.rects.as_ref().is_none_or(|part| part.iter().any(|rect| rect.contains(at))))
}

impl State {
    /// The surface that has the pointer to itself.
    pub(crate) fn pointer_holder(&self) -> Option<&WlSurface> {
        self.input.hold.as_ref().map(|held| &held.surface)
    }

    /// Whether it is locked where it is.
    pub(crate) fn pointer_is_locked(&self) -> bool {
        self.input.hold.as_ref().is_some_and(|held| held.at.is_some())
    }

    /// Whether an app may keep the pointer in a surface: its window has the keyboard, no menu of somebody else
    /// is open, and the session is not locked.
    fn may_hold(&self, surface: &WlSurface) -> bool {
        let of = |surface: &WlSurface| self.surfaces.in_root(surface, Point::default()).map(|(root, _)| root);
        let focus = self.keyboard_focus();
        !self.is_locked()
            && self.desktop.view() == View::Desktop
            && !self.drags()
            && self.menus_let(surface)
            && focus.as_ref().and_then(of).is_some_and(|focus| of(surface) == Some(focus))
    }

    /// Lets go of a pointer that is not to be held any more, and holds one for the surface that it is on.
    pub(crate) fn look_at_hold(&mut self, on: Option<(&WlSurface, Point)>) {
        if self.game_panel.active() {
            return;
        }
        if let Some(held) = &self.input.hold {
            if self.may_hold(&held.surface) {
                return;
            }
            self.let_pointer_go();
        }
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let Some((surface, at)) = on.filter(|(surface, _)| self.may_hold(surface)) else { return };
        let Some(corner) = self.geometry_corner(&self.base_of(surface)) else { return };
        if !is_in(surface, at) {
            return;
        }
        if !is_constrained(surface, &pointer) {
            return;
        }
        // An app that has the pointer locked does not expect to hear of the way there after that.
        self.catch_up();
        let locks = with_pointer_constraint(surface, &pointer, |constraint| {
            let constraint = constraint?;
            constraint.activate();
            Some(matches!(&*constraint, PointerConstraint::Locked(_)))
        });
        if let Some(locks) = locks {
            let now = self.pointer();
            let at = locks.then(|| Point::new(now.x - corner.x, now.y - corner.y));
            self.input.hold = Some(Held { surface: surface.clone(), at });
        }
    }

    fn let_pointer_go(&mut self) {
        let (Some(held), Some(pointer)) = (self.input.hold.take(), self.seats.pointer_handle()) else { return };
        with_pointer_constraint(&held.surface, &pointer, |constraint| {
            if let Some(constraint) = constraint {
                constraint.deactivate();
            }
        });
        // The app is told where it is now, once.
        self.forget_below_pointer();
    }

    /// Makes regions of a surface that was committed quick to look through.
    pub(crate) fn simplify_regions(&mut self, surface: &WlSurface) {
        with_states(surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            if let Some(region) = &mut attributes.current().input_region
                && region.rects.len() > MOST_RECTS
            {
                let all = around(region);
                let (loc, size) = ((all.x as i32, all.y as i32), (all.width as i32, all.height as i32));
                region.rects = vec![(RectangleKind::Add, Rectangle::new(loc.into(), size.into()))];
            }
        });
        let Some(pointer) = self.seats.pointer_handle() else { return };
        if !is_constrained(surface, &pointer) {
            return;
        }
        let part = with_part(surface, std::mem::take);
        let part = with_pointer_constraint(surface, &pointer, |constraint| {
            let mut part = part;
            part.set(constraint?.region());
            Some(part)
        });
        with_part(surface, |own| *own = part.unwrap_or_default());
    }

    pub(crate) fn base_of(&self, surface: &WlSurface) -> WlSurface {
        self.xdg.base(&root_of(surface))
    }

    /// Where the pointer is in the surface that holds it. A locked one goes with the window, and with nothing that the app
    /// moves in it. A confined one that is not in its part any more, since the app moved that, is free.
    pub(crate) fn held_pointer(&mut self) -> Option<(WlSurface, Point)> {
        if self.game_panel.active() {
            return None;
        }
        self.look_at_hold(None);
        let Held { surface, at } = self.input.hold.as_ref()?;
        let surface = surface.clone();
        let to = match at {
            Some(at) => {
                let window = self.geometry_corner(&self.base_of(&surface))?;
                Point::new(window.x + at.x, window.y + at.y)
            }
            None => self.pointer(),
        };
        let inside = self.point_in(&surface, to)?;
        if at.is_none() && !self.is_in_part(&surface, inside) {
            self.let_pointer_go();
            return None;
        }
        if self.set_pointer(to) {
            self.place_cursor();
        }
        Some((surface, inside))
    }

    /// The rectangle of a surface's picture in its own coordinates.
    fn size_of(&self, surface: &WlSurface) -> Option<Rect> {
        let (root, _) = self.surfaces.in_root(surface, Point::default())?;
        let (.., rect) = self.surfaces.seen_in(&root).find(|(seen, ..)| *seen == surface)?;
        let points = points(surface);
        Some(Rect::new(0., 0., rect.width * points, rect.height * points))
    }

    fn is_in_part(&self, surface: &WlSurface, at: Point) -> bool {
        self.size_of(surface).is_some_and(|size| size.contains(at)) && is_in(surface, at) && takes_input(surface, at)
    }

    /// Where a pointer gets to in a surface that it is confined to.
    fn kept_in_surface(&self, surface: &WlSurface, from: Point, to: Point) -> Point {
        let Some(size) = self.size_of(surface) else { return from };
        let within = |rect: &Rect| {
            let (x, y) = (rect.x.max(0.), rect.y.max(0.));
            let (right, bottom) = ((rect.x + rect.width).min(size.width), (rect.y + rect.height).min(size.height));
            Some(Rect::new(x, y, right - x, bottom - y)).filter(|rect| rect.width > 0. && rect.height > 0.)
        };
        let part = with_part(surface, |part| {
            part.rects.as_ref().map_or(vec![size], |part| part.iter().filter_map(within).collect())
        });
        let at = kept_in(&part, from, to);
        if self.is_in_part(surface, at) { at } else { from }
    }

    /// The screen that the pointer does not leave: that of the fullscreen game in use, while the pointer is on it.
    fn screen_that_holds(&self) -> Option<Rect> {
        let layout = self.desktop.layout();
        let window = layout.window(layout.focus()?).filter(|window| window.state.fullscreen)?;
        let surface = self.xdg.surface(window.id)?;
        let app = self.settings.apps.get(&self.xdg.info(window.id).app_id);
        let holds = app.and_then(|app| app.hold_pointer).unwrap_or_else(|| self.is_game(surface));
        let rect = self.outputs.rect(self.window_output(window.id)?)?;
        (holds && self.may_hold(surface) && rect.contains(self.pointer())).then_some(rect)
    }

    /// The pointer moved by this much, and by so much before the speed of the settings was applied.
    pub(crate) fn pointer_moved_by(&mut self, by: Point, raw: Point) {
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let event = RelativeMotionEvent {
            delta: (by.x, by.y).into(),
            delta_unaccel: (raw.x, raw.y).into(),
            time: self.input_time(),
        };
        if !self.game_panel.active() {
            self.send_relative(&pointer, &event);
        }
        let from = self.pointer();
        let to = Point::new(from.x + by.x, from.y + by.y);
        if let Some(to) = self.goes_freely(to, true) {
            let at = self.pointer();
            let stopped = Point::new(to.x - at.x, to.y - at.y);
            self.push_corner(at, by, stopped);
            self.push_bar(at, by, stopped);
        }
    }

    /// The pointer moved to a place, as that of a tablet or of a window in another desktop does.
    pub(crate) fn pointer_goes_to(&mut self, to: Point) {
        self.goes_freely(to, false);
    }

    /// Moves the pointer as far as it may go. Returns the intended target unless an app or a game holds it.
    fn goes_freely(&mut self, to: Point, relative: bool) -> Option<Point> {
        if self.game_panel.active() {
            if let Some(rect) =
                self.game_in_front().and_then(|id| self.window_output(id)).and_then(|id| self.outputs.rect(id))
            {
                self.pointer_put(kept_in(&[rect], self.pointer(), to));
            }
            return None;
        }
        let from = self.pointer();
        if let Some(Held { surface, at }) = &self.input.hold {
            let inside = |place: Point| self.point_in(surface, place).filter(|_| at.is_none());
            let kept = inside(from).zip(inside(to)).map(|(from, to)| self.kept_in_surface(surface, from, to));
            if let Some(to) = kept.and_then(|at| self.point_from(surface, at)) {
                self.pointer_moved(to);
            } else if let Some(pointer) = self.seats.pointer_handle() {
                self.end_relative(&pointer);
            }
            return None;
        }
        if let Some(screen) = self.screen_that_holds() {
            self.pointer_moved(kept_in(&[screen], from, to));
            return None;
        }
        let ids = self.outputs.ids();
        if relative && let Some((at, aimed)) = self.across_displays(&ids, from, to) {
            self.pointer_moved(at);
            return Some(aimed);
        }
        let outputs: Vec<_> = ids.into_iter().filter_map(|id| self.outputs.rect(id)).collect();
        self.pointer_moved(kept_in(&outputs, from, to));
        Some(to)
    }

    /// Puts the pointer where the app that has it wants it, as long as that is seen there and nothing over it.
    fn put_pointer(&mut self, surface: &WlSurface, at: Point) {
        let Some(to) = self.point_from(surface, at) else { return };
        if self.under(to).is_some_and(|(there, _)| there == *surface) {
            self.pointer_moved(to);
        }
    }
}

impl PointerConstraintsHandler for State {
    fn new_constraint(&mut self, surface: &WlSurface, _: &PointerHandle<Self>) {
        self.simplify_regions(surface);
        // One is only looked at again when something has moved, for all this knows.
        self.forget_below_pointer();
    }

    fn remove_constraint(&mut self, surface: &WlSurface, _: &PointerHandle<Self>, how: ConstraintRemove) {
        let held = self.input.hold.take_if(|held| held.surface == *surface).is_some();
        self.forget_below_pointer();
        if let ConstraintRemove::Destroyed(PointerConstraint::Locked(lock)) = how
            && let Some(hint) = lock.cursor_position_hint().filter(|_| held && surface.is_alive())
        {
            self.put_pointer(surface, Point::new(hint.x, hint.y));
        }
    }
}

impl PointerWarpHandler for State {
    fn warp_pointer(
        &mut self,
        surface: WlSurface,
        _: WlPointer,
        at: smithay::utils::Point<f64, Logical>,
        serial: Serial,
    ) {
        let Some(pointer) = self.seats.pointer_handle() else { return };
        // The serial of an earlier visit is no leave to move it.
        let has = pointer.current_focus().as_ref() == Some(&surface) && pointer.last_enter() == Some(serial);
        if has && self.input.hold.is_none() && self.may_hold(&surface) {
            self.put_pointer(&surface, Point::new(at.x, at.y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rectangles in a row that each cover the half of the one before, from this place on.
    fn row(from: i32, count: i32) -> RegionAttributes {
        let rect = |i| Rectangle::new((from + i * 5, 0).into(), (10, 10).into());
        RegionAttributes { rects: (0..count).map(|i| (RectangleKind::Add, rect(i))).collect() }
    }

    #[test]
    fn a_region_is_split_when_it_is_another_one_and_not_at_each_commit() {
        let mut part = Part::default();
        let region = row(0, 64);
        let splits = (0..1000).filter(|_| part.set(Some(&region))).count();
        assert_eq!((splits, part.rects.as_ref().map(Vec::len)), (1, Some(64)));
        let splits = (0..1000).filter(|i| part.set(Some(&row(i % 2, 64)))).count();
        assert_eq!(splits, 999, "the first is the one that there was");
        let hole = (RectangleKind::Subtract, region.rects[0].1);
        assert!(part.set(Some(&RegionAttributes { rects: vec![region.rects[0], hole] })));
        assert_eq!(part.rects, Some(Vec::new()));
        assert!(!part.set(None));
        assert_eq!(part.rects, None, "all of the surface");
    }

    #[test]
    fn a_region_of_a_thousand_rectangles_is_never_split() {
        let mut part = Part::default();
        let region = row(0, 1000);
        assert_eq!((0..1000).filter(|_| part.set(Some(&region))).count(), 0);
        assert_eq!(part.rects, Some(vec![Rect::new(0., 0., 5005., 10.)]));
        assert_eq!((0..1000).filter(|i| part.set(Some(&row(*i, 1000)))).count(), 0);
        assert_eq!(part.rects, Some(vec![Rect::new(999., 0., 5005., 10.)]));
        assert!(part.set(Some(&RegionAttributes::default())));
        assert_eq!(part.rects, Some(Vec::new()), "a region of nothing is not the one before");
    }
}
