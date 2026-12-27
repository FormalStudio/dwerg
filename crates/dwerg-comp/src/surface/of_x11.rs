//! Surfaces of Xwayland, which have a size of their own: their points are those of X11, and a window is drawn there for the
//! display with the largest scale. How many of them are one point of the desktop is kept with the surface, so that everything
//! else goes on in the desktop's points.

use std::cell::Cell;

use dwerg_layout::{Point, Rect, Size};
use smithay::{
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    wayland::compositor::with_states,
};

use super::{pixels_wide, root_of};
use crate::{State, xdg::Limits};

/// A point as Smithay has it.
type Place = smithay::utils::Point<f64, smithay::utils::Logical>;

/// What a surface of Xwayland says of itself in no Wayland request.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OfX11 {
    /// Points of X11 for each of the desktop's.
    pub scale: f64,
    /// In points of X11.
    pub limits: Limits,
}

pub(crate) fn set_of_x11(surface: &WlSurface, of: OfX11) {
    with_states(surface, |states| {
        states.data_map.insert_if_missing(|| Cell::new(of));
        if let Some(cell) = states.data_map.get::<Cell<OfX11>>() {
            cell.set(of);
        }
    });
}

pub(crate) fn of_x11(surface: &WlSurface) -> Option<OfX11> {
    with_states(surface, |states| states.data_map.get::<Cell<OfX11>>().map(Cell::get))
}

/// Points of a surface for each of the desktop's.
pub(crate) fn points(surface: &WlSurface) -> f64 {
    of_x11(surface).map_or(1., |of| of.scale)
}

/// The size of an X11 window without its shadow, in points of X11.
pub(crate) fn size_in_x11(surface: &WlSurface, of: OfX11) -> Option<(i32, i32)> {
    let ([left, top, right, below], (width, height)) = (of.limits.shadow, pixels_wide(surface)?);
    Some(((width - left - right).max(1), (height - top - below).max(1)))
}

/// What of an X11 window is no shadow, in points of the desktop from the corner of its picture.
pub(super) fn inner(surface: &WlSurface, of: OfX11) -> Option<Rect> {
    let (width, height) = size_in_x11(surface, of)?;
    let [left, top, ..] = of.limits.shadow;
    let [x, y, width, height] = [left, top, width, height].map(|side| f64::from(side) / of.scale);
    Some(Rect::new(x, y, width, height))
}

/// The smallest and the largest size of an X11 window on the desktop. 0 is no limit.
pub(crate) fn limits_of(of: OfX11) -> ((f64, f64), (f64, f64)) {
    let side = |(width, height): (i32, i32)| (f64::from(width) / of.scale, f64::from(height) / of.scale);
    (side(of.limits.min), side(of.limits.max))
}

pub(super) fn shrunk(size: Size, points: f64) -> Size {
    Size::new(size.width / points, size.height / points)
}

impl State {
    /// A surface of Xwayland that is no window yet, or the pointer, has the scale that windows have now.
    pub(crate) fn scale_of_x11(&self, surface: &WlSurface) {
        if surface.client().is_some_and(|client| self.x11.is_server(&client.id())) {
            set_of_x11(surface, OfX11 { scale: self.x11.scale(), limits: Limits::default() });
        }
    }

    /// A point of the desktop as a point of a surface, where that is at rest.
    pub(crate) fn point_in(&self, surface: &WlSurface, at: Point) -> Option<Point> {
        let (corner, points) = (self.surface_corner(surface)?, points(surface));
        Some(Point::new((at.x - corner.x) * points, (at.y - corner.y) * points))
    }

    /// The other way.
    pub(crate) fn point_from(&self, surface: &WlSurface, inside: Point) -> Option<Point> {
        let (corner, points) = (self.surface_corner(surface)?, points(surface));
        Some(Point::new(corner.x + inside.x / points, corner.y + inside.y / points))
    }

    /// Where Smithay is to have the hand for a surface that hears of it, and the surface with where its corner is by that.
    /// Smithay subtracts the one from the other and sends what is left. A grab keeps the corner of its begin, so for a surface
    /// with points of its own the corner is at zero. `grabbed` is what a grab sends to, whatever is below the hand.
    pub(crate) fn hand_for(
        &self,
        at: Point,
        on: Option<(WlSurface, Point)>,
        grabbed: Option<&WlSurface>,
    ) -> (Place, Option<(WlSurface, Place)>) {
        let own = |surface: &WlSurface| of_x11(&root_of(surface)).is_some();
        let place = match (grabbed, &on) {
            (Some(grabbed), _) if own(grabbed) => self.point_in(grabbed, at),
            (None, Some((surface, inside))) if own(surface) => Some(*inside),
            _ => None,
        };
        let corner = |inside: Point| {
            let from = place.unwrap_or(at);
            (from.x - inside.x, from.y - inside.y).into()
        };
        let to = place.unwrap_or(at);
        ((to.x, to.y).into(), on.map(|(surface, inside)| (surface, corner(inside))))
    }
}
