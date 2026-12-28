//! The border to resize a window by, outside of it. An app that draws no margin has nothing there to grab, so it is around
//! every window whose shadow is Dwerg's.

use dwerg_layout::{Edges, Point, Rect, Size, View, WindowId};
use dwerg_scene::NodeId;

use crate::{State, seat::Below};

/// How wide it is, as `draggable-border-width` of Mutter.
pub(super) const REACH: f64 = 10.;

/// How far it goes into a tile beside the window, which may have its scrollbar there.
const SHARED: f64 = 4.;

/// How far from a corner of the window an edge still pulls the other one there as well.
const CORNER: f64 = 14.;

const SIDES: [Edges; 4] = {
    const NONE: Edges = Edges { left: false, right: false, top: false, bottom: false };
    [
        Edges { left: true, ..NONE },
        Edges { right: true, ..NONE },
        Edges { top: true, ..NONE },
        Edges { bottom: true, ..NONE },
    ]
};

/// What a point outside a window pulls, from its corner, or nothing where no side that can move is next to it.
fn sides(size: Size, at: Point, moves: Edges) -> Option<Edges> {
    let near = |by: f64| {
        let (right, bottom) = (at.x >= size.width - by, at.y >= size.height - by);
        let (left, top) =
            (at.x < by && !(right && at.x > size.width / 2.), at.y < by && !(bottom && at.y > size.height / 2.));
        Edges {
            left: left && moves.left,
            right: right && !left && moves.right,
            top: top && moves.top,
            bottom: bottom && !top && moves.bottom,
        }
    };
    (near(0.) != Edges::default()).then(|| near(CORNER))
}

/// How wide the border is between a tile and those beside it, to the left, right, top and bottom.
fn reaches(tile: Rect, others: impl Iterator<Item = Rect>) -> [f64; 4] {
    let mut reaches = [REACH; 4];
    for other in others {
        let gaps = [
            tile.x - other.x - other.width,
            other.x - tile.x - tile.width,
            tile.y - other.y - other.height,
            other.y - tile.y - tile.height,
        ];
        // They share an edge when they are beside each other in one way and overlap in the other one.
        let [across, down] = [gaps[0].max(gaps[1]), gaps[2].max(gaps[3])];
        for (at, reach) in reaches.iter_mut().enumerate() {
            if gaps[at] >= 0. && if at < 2 { down < 0. } else { across < 0. } {
                *reach = reach.min(gaps[at] + SHARED);
            }
        }
    }
    reaches
}

impl State {
    /// The window that a node of the scene is the shadow of, with the sides of it that a point outside pulls. None when a
    /// press there is not for it.
    fn border_at(&self, shadow: NodeId, at: Point) -> Option<(WindowId, Edges)> {
        let (id, _) = self.framing.windows.iter().find(|(_, framed)| framed.shadow == shadow)?;
        let root = self.xdg.surface(*id)?;
        let there =
            self.desktop.view() == View::Desktop && self.desktop.layout().is_shown(*id) && self.modal_lets(root);
        let size = self.window_geometry(*id)?.size();
        let sides = sides(size, at, self.moving_sides(*id)).filter(|_| there)?;
        let [left, right, top, bottom] = self.reaches_of(*id);
        let near = at.x >= -left && at.x < size.width + right && at.y >= -top && at.y < size.height + bottom;
        near.then_some((*id, sides))
    }

    /// What of a window's frame a node of the scene is, for a point that nothing in front takes.
    pub(crate) fn framed_at(&self, node: NodeId, at: Point) -> Option<Below> {
        let border = || self.border_at(node, at).map(|(window, sides)| Below::Border(window, sides));
        self.bar_at(node, at).or_else(border).or_else(|| self.player_tab(node).map(|id| Below::Bar(id, None)))
    }

    fn reaches_of(&self, id: WindowId) -> [f64; 4] {
        let layout = self.desktop.layout();
        let Some(tile) = layout.window(id).filter(|_| layout.is_placed(id)) else { return [REACH; 4] };
        let others = layout
            .stacked_with(tile.workspace, id)
            .into_iter()
            .filter(|other| *other != id && layout.is_placed(*other) && layout.is_shown(*other));
        reaches(tile.rect, others.filter_map(|other| Some(layout.window(other)?.rect)))
    }

    /// The sides of a window that the user can pull.
    fn moving_sides(&self, id: WindowId) -> Edges {
        let layout = self.desktop.layout();
        let Some(window) = layout.window(id).filter(|window| !window.state.maximized && !window.state.fullscreen)
        else {
            return Edges::default();
        };
        let (least, most) = (window.min_size, window.max_size);
        let (across, down) = (most.is_none_or(|m| m.width > least.width), most.is_none_or(|m| m.height > least.height));
        let [left, right, top, bottom] = SIDES.map(|side| !layout.is_placed(id) || !layout.pulled(id, side).is_empty());
        Edges { left: left && across, right: right && across, top: top && down, bottom: bottom && down }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_beside_the_window_keeps_all_but_a_few_pixels() {
        let tile = Rect::new(100., 0., 100., 100.);
        let reaches = |others: &[Rect]| reaches(tile, others.iter().copied());
        assert_eq!(reaches(&[]), [10.; 4]);
        assert_eq!(reaches(&[Rect::new(200., 0., 50., 40.)]), [10., 4., 10., 10.]);
        assert_eq!(reaches(&[Rect::new(0., 0., 97., 100.), Rect::new(90., 120., 100., 50.)]), [7., 10., 10., 10.]);
        assert_eq!(reaches(&[Rect::new(200., 100., 50., 50.)]), [10.; 4], "it only touches a corner");
    }

    const ALL: Edges = Edges { left: true, right: true, top: true, bottom: true };

    #[test]
    fn a_point_outside_pulls_the_sides_next_to_it_that_can_move() {
        let name = |x: f64, y: f64, moves| {
            let Edges { left, right, top, bottom } = sides(Size::new(200., 100.), Point::new(x, y), moves)?;
            Some(
                ["l", "r", "t", "b"]
                    .into_iter()
                    .zip([left, right, top, bottom])
                    .filter(|(_, on)| *on)
                    .map(|(c, _)| c)
                    .collect::<String>(),
            )
        };
        for (x, y, pulls) in [
            (-5., 50., Some("l")),
            (205., 50., Some("r")),
            (100., -5., Some("t")),
            (100., 104., Some("b")),
            (-5., 5., Some("lt")),
            (5., -5., Some("lt")),
            (195., 104., Some("rb")),
            (100., 50., None),
            (5., 5., None),
        ] {
            assert_eq!(name(x, y, ALL).as_deref(), pulls, "{x}, {y}");
        }
        let right = Edges { right: true, ..Edges::default() };
        assert_eq!(name(205., 5., right).as_deref(), Some("r"));
        assert_eq!(name(195., -5., right), None, "above a side that stays");
    }
}
