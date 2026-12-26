//! Where a window in the hand goes when it is let go.

use crate::{Command, Desktop, Place, Point, Rect, Side, Spot, WindowId, WorkspaceId};

/// The share of a tile at each of its sides that means beside it. In between the two change places.
const BESIDE: f64 = 0.25;

/// From a point to the nearest one in a rectangle.
fn way(at: Point, rect: Rect) -> f64 {
    let past = |at: f64, from: f64, length: f64| (from - at).max(at - from - length).max(0.);
    past(at.x, rect.x, rect.width).hypot(past(at.y, rect.y, rect.height))
}

/// The side of a rectangle that a point is next to, or none in its middle.
fn side(at: Point, rect: Rect) -> Option<Side> {
    let (x, y) = ((at.x - rect.x) / rect.width, (at.y - rect.y) / rect.height);
    let sides = [(x, Side::Left), (1. - x, Side::Right), (y, Side::Top), (1. - y, Side::Bottom)];
    let (share, side) = sides.into_iter().min_by(|(a, _), (b, _)| a.total_cmp(b))?;
    (share < BESIDE).then_some(side)
}

impl Desktop {
    /// The place that a point stands for while a window is in the hand, for [`Spot::At`]. Between two tiles and outside of
    /// all it is beside the nearest one, and in the room that the window left it is that: it changes places with itself.
    /// Among free windows it is only the tile that is there and in front, and none where there is no tile.
    ///
    /// This is cheap. Whether the window can have the place is what [`Desktop::lands`] says.
    pub fn over(&self, id: WindowId, on: WorkspaceId, at: Point) -> Option<Place> {
        let laid = self.laid.get(&on)?;
        if self.is_free(on) {
            let tiles = self.windows().filter(|window| window.workspace == on && self.tile(window.id).is_some());
            let there = tiles.filter(|window| window.id != id && window.rect.contains(at)).last()?;
            let (other, rect) = (there.id, there.rect);
            return Some(side(at, rect).map_or(Place::Swap(other), |side| Place::Beside(other, side)));
        }
        let tiles = laid.places.keys().filter(|other| **other == id || self.is_laid_out(**other));
        let tiles = tiles.filter_map(|other| Some((*other, laid.place(*other)?.0)));
        let Some((other, rect)) = tiles.min_by(|(_, a), (_, b)| way(at, *a).total_cmp(&way(at, *b))) else {
            return Some(Place::Column(0));
        };
        Some(match side(at, rect).filter(|_| other != id) {
            Some(side) => Place::Beside(other, side),
            None => Place::Swap(other),
        })
    }

    /// Where a window will be when it is put there, once everything rests. A place that it cannot have leads back to the
    /// room that it left. None when there is no such room either, and it would float.
    pub fn lands(&self, id: WindowId, on: WorkspaceId, place: Place) -> Option<Rect> {
        let next = self.imagine(Command::Put { window: id, on, spot: Spot::At(place) });
        next.windows.get(&id).filter(|_| next.is_tiled(id)).map(|window| window.rect)
    }
}
