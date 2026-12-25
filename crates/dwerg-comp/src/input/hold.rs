//! What keeps the pointer from going its way: a lock or a confinement that an app asked for, and the screen of a fullscreen
//! game. And how far a mouse went, for an app that wants to know that instead of a place.
//!
//! A lock holds while its window has the keyboard, whatever is drawn over the window meanwhile and wherever its output goes.

use dwerg_layout::{Point, Rect, View};
use smithay::{
    input::pointer::{PointerHandle, RelativeMotionEvent},
    reexports::wayland_server::{
        DisplayHandle, Resource,
        protocol::{wl_pointer::WlPointer, wl_surface::WlSurface},
    },
    utils::{Logical, Serial},
    wayland::{
        compositor::{RectangleKind, RegionAttributes},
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
    surface::{root_of, takes_input},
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

/// Where a pointer gets to that wants to go from one point to another and does not leave these rectangles.
pub(super) fn kept_in(rects: &[Rect], from: Point, to: Point) -> Point {
    let inside = |at: Point| rects.iter().find(|rect| rect.contains(at));
    if inside(to).is_some() {
        return to;
    }
    inside(from).or(rects.first()).map_or(to, |rect| {
        let side = |at: f64, start: f64, length: f64| at.min(start + length - 1.).max(start);
        Point::new(side(to.x, rect.x, rect.width), side(to.y, rect.y, rect.height))
    })
}

/// The part of a surface that a confinement is for, as rectangles in it.
fn parts(region: Option<&RegionAttributes>, size: Rect) -> Vec<Rect> {
    let Some(region) = region else { return vec![size] };
    let adds = region.rects.iter().filter(|(kind, _)| matches!(kind, RectangleKind::Add));
    let rects = adds.map(|(_, rect)| {
        let rect = Rect::new(rect.loc.x.into(), rect.loc.y.into(), rect.size.w.into(), rect.size.h.into());
        let (right, bottom) = ((rect.x + rect.width).min(size.width), (rect.y + rect.height).min(size.height));
        let (x, y) = (rect.x.max(0.), rect.y.max(0.));
        Rect::new(x, y, right - x, bottom - y)
    });
    rects.filter(|rect| rect.width > 0. && rect.height > 0.).collect()
}

fn is_in(region: Option<&RegionAttributes>, at: Point) -> bool {
    region.is_none_or(|region| region.contains((at.x.floor() as i32, at.y.floor() as i32)))
}

impl State {
    /// The surface that has the pointer to itself.
    pub(crate) fn pointer_holder(&self) -> Option<&WlSurface> {
        self.input.hold.as_ref().map(|held| &held.surface)
    }

    /// Whether an app may keep the pointer in a surface: its window has the keyboard, and no menu of somebody else is open.
    fn may_hold(&self, surface: &WlSurface) -> bool {
        let of = |surface: &WlSurface| self.surfaces.in_root(surface, Point::default()).map(|(root, _)| root);
        let focus = self.keyboard_focus();
        self.desktop.view() == View::Desktop
            && !self.drags()
            && self.menus_let(surface)
            && focus.as_ref().and_then(of).is_some_and(|focus| of(surface) == Some(focus))
    }

    /// Lets go of a pointer that is not to be held any more, and holds one for the surface that it is on.
    pub(crate) fn look_at_hold(&mut self, on: Option<(&WlSurface, Point)>) {
        if let Some(held) = &self.input.hold {
            if self.may_hold(&held.surface) {
                return;
            }
            self.let_pointer_go();
        }
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let Some((surface, at)) = on.filter(|(surface, _)| self.may_hold(surface)) else { return };
        let Some(corner) = self.geometry_corner(&self.base_of(surface)) else { return };
        let locks = with_pointer_constraint(surface, &pointer, |constraint| {
            let constraint = constraint.filter(|constraint| is_in(constraint.region(), at))?;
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
    }

    pub(super) fn base_of(&self, surface: &WlSurface) -> WlSurface {
        self.xdg.base(&root_of(surface))
    }

    /// Where the pointer is in the surface that holds it. A locked one goes with the window, and with nothing that the app
    /// moves in it. A confined one that is not in its part any more, since the app moved that, is free.
    pub(crate) fn held_pointer(&mut self) -> Option<(WlSurface, Point)> {
        self.look_at_hold(None);
        let Held { surface, at } = self.input.hold.as_ref()?;
        let (surface, corner) = (surface.clone(), self.surface_corner(surface)?);
        let to = match at {
            Some(at) => {
                let window = self.geometry_corner(&self.base_of(&surface))?;
                Point::new(window.x + at.x, window.y + at.y)
            }
            None => self.pointer(),
        };
        let inside = Point::new(to.x - corner.x, to.y - corner.y);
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
        Some(Rect::new(0., 0., rect.width, rect.height))
    }

    /// The part of a surface that its constraint is for.
    fn held_region(&self, surface: &WlSurface) -> Option<RegionAttributes> {
        let pointer = self.seats.pointer_handle()?;
        with_pointer_constraint(surface, &pointer, |constraint| constraint?.region().cloned())
    }

    fn is_in_part(&self, surface: &WlSurface, at: Point) -> bool {
        self.size_of(surface).is_some_and(|size| size.contains(at))
            && is_in(self.held_region(surface).as_ref(), at)
            && takes_input(surface, at)
    }

    /// Where a pointer gets to in a surface that it is confined to.
    fn kept_in_surface(&self, surface: &WlSurface, from: Point, to: Point) -> Point {
        let Some(size) = self.size_of(surface) else { return from };
        let at = kept_in(&parts(self.held_region(surface).as_ref(), size), from, to);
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
        self.look_below_pointer();
        let Some(pointer) = self.seats.pointer_handle() else { return };
        let event = RelativeMotionEvent {
            delta: (by.x, by.y).into(),
            delta_unaccel: (raw.x, raw.y).into(),
            time: self.input_time(),
        };
        pointer.relative_motion(self, None, &event);
        let from = self.pointer();
        let to = Point::new(from.x + by.x, from.y + by.y);
        if let Some(Held { surface, at }) = &self.input.hold {
            let corner = if at.is_none() { self.surface_corner(surface) } else { None };
            let Some(corner) = corner else { return pointer.frame(self) };
            let inside = |at: Point| Point::new(at.x - corner.x, at.y - corner.y);
            let at = self.kept_in_surface(surface, inside(from), inside(to));
            return self.pointer_moved(Point::new(corner.x + at.x, corner.y + at.y));
        }
        if let Some(screen) = self.screen_that_holds() {
            return self.pointer_moved(kept_in(&[screen], from, to));
        }
        let outputs: Vec<_> = self.outputs.ids().into_iter().filter_map(|id| self.outputs.rect(id)).collect();
        let at = kept_in(&outputs, from, to);
        self.pointer_moved(at);
        self.push_corner(at, by, Point::new(to.x - at.x, to.y - at.y));
    }

    /// Puts the pointer where the app that has it wants it, as long as that is seen there and nothing over it.
    fn put_pointer(&mut self, surface: &WlSurface, at: Point) {
        let Some(corner) = self.surface_corner(surface) else { return };
        let to = Point::new(corner.x + at.x, corner.y + at.y);
        if self.under(to).is_some_and(|(there, _)| there == *surface) {
            self.pointer_moved(to);
        }
    }
}

impl PointerConstraintsHandler for State {
    fn new_constraint(&mut self, _: &WlSurface, _: &PointerHandle<Self>) {
        // One is only looked at again when something has moved, for all this knows.
        self.forget_below_pointer();
    }

    fn remove_constraint(&mut self, surface: &WlSurface, _: &PointerHandle<Self>, how: ConstraintRemove) {
        let held = self.input.hold.take_if(|held| held.surface == *surface).is_some();
        if let ConstraintRemove::Destroyed(PointerConstraint::Locked(lock)) = how
            && let Some(hint) = lock.cursor_position_hint().filter(|_| held && surface.is_alive())
        {
            self.put_pointer(surface, Point::new(hint.x, hint.y));
        }
        self.forget_below_pointer();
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
        if has && self.input.hold.is_none() {
            self.put_pointer(&surface, Point::new(at.x, at.y));
        }
    }
}
