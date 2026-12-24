//! Where layer surfaces go: anchors, margins and exclusive zones, without anything of Wayland's objects.

use dwerg_layout::{Insets, Rect, Size};
use smithay::wayland::shell::wlr_layer::{
    Anchor, ExclusiveZone, KeyboardInteractivity, Layer, LayerSurfaceCachedState, Margins,
};

/// What a client asked for with its last commit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wish {
    pub layer: Layer,
    pub keyboard: KeyboardInteractivity,
    pub anchor: Anchor,
    /// 0 for as large as the anchors make it.
    size: (i32, i32),
    margin: Insets,
    zone: ExclusiveZone,
    edge: Option<Anchor>,
}

impl From<&LayerSurfaceCachedState> for Wish {
    fn from(state: &LayerSurfaceCachedState) -> Self {
        let Margins { top, right, bottom, left } = state.margin;
        Self {
            layer: state.layer,
            keyboard: state.keyboard_interactivity,
            anchor: state.anchor,
            size: state.size.into(),
            margin: Insets { top: top.into(), right: right.into(), bottom: bottom.into(), left: left.into() },
            zone: state.exclusive_zone,
            edge: state.exclusive_edge,
        }
    }
}

impl Wish {
    /// The edge that it keeps free for itself, and how much of it. In a corner there is none, unless it says which.
    fn exclusive(&self) -> Option<(Anchor, f64)> {
        let ExclusiveZone::Exclusive(zone) = self.zone else { return None };
        let (across, along) = (Anchor::LEFT | Anchor::RIGHT, Anchor::TOP | Anchor::BOTTOM);
        let edges = [(Anchor::TOP, across), (Anchor::BOTTOM, across), (Anchor::LEFT, along), (Anchor::RIGHT, along)];
        let of = |(edge, both): &(Anchor, Anchor)| self.anchor == *edge || self.anchor == *edge | *both;
        let edge = self.edge.or_else(|| edges.iter().find(|edge| of(edge)).map(|(edge, _)| *edge))?;
        Some((edge, zone.into()))
    }

    /// The size to draw at in a part of the output.
    fn size_in(&self, room: Rect) -> Size {
        let Insets { top, right, bottom, left } = self.margin;
        let side = |asked: i32, room: f64| if asked > 0 { asked.into() } else { room.max(1.) };
        Size::new(side(self.size.0, room.width - left - right), side(self.size.1, room.height - top - bottom))
    }

    /// Where a picture of a size goes in a part of the output.
    fn rect_in(&self, room: Rect, size: Size) -> Rect {
        let along =
            |(begin, end): (Anchor, Anchor), (before, after): (f64, f64), from: f64, room: f64, side: f64| match (
                self.anchor.contains(begin),
                self.anchor.contains(end),
            ) {
                (true, false) => from + before,
                (false, true) => from + room - side - after,
                (true, true) => from + before + ((room - before - after - side) / 2.).round(),
                (false, false) => from + ((room - side) / 2.).round(),
            };
        let Insets { top, right, bottom, left } = self.margin;
        let x = along((Anchor::LEFT, Anchor::RIGHT), (left, right), room.x, room.width, size.width);
        let y = along((Anchor::TOP, Anchor::BOTTOM), (top, bottom), room.y, room.height, size.height);
        Rect::new(x, y, size.width, size.height)
    }
}

/// A surface that has a place on the output, or is to have one.
pub(super) struct Item {
    pub wish: Wish,
    /// The size of its picture. Without one it keeps nothing free yet.
    pub picture: Option<Size>,
}

/// The size each is to draw at.
pub(super) struct Placed {
    pub size: Size,
    pub rect: Rect,
}

/// Places the surfaces of an output, given in the order in which they came, and says what they keep free of windows beyond
/// what the panel does. Those over the others are asked first, and those that keep something free before the rest.
///
/// All of them together keep at most half of what is left of the panel in each direction, or one program could leave no
/// room for any window.
pub(super) fn arrange(output: Size, panel: Insets, items: &[Item]) -> (Vec<Placed>, Insets) {
    let whole = Rect::new(0., 0., output.width, output.height);
    let free = |by: Insets| {
        let (width, height) = (output.width - panel.left - panel.right, output.height - panel.top - panel.bottom);
        let (x, y) = (panel.left + by.left, panel.top + by.top);
        Rect::new(x, y, width - by.left - by.right, height - by.top - by.bottom)
    };
    let least = free(Insets::default());
    let least = Size::new((least.width / 2.).round(), (least.height / 2.).round());
    let mut kept = Insets::default();
    let mut order: Vec<_> = (0..items.len()).collect();
    order.sort_by_key(|i| {
        let wish = &items[*i].wish;
        (wish.exclusive().is_none(), std::cmp::Reverse(wish.layer as u8))
    });
    let mut placed: Vec<_> = items.iter().map(|_| Placed { size: Size::default(), rect: Rect::default() }).collect();
    for i in order {
        let Item { wish, picture } = &items[i];
        let room = if wish.zone == ExclusiveZone::DontCare { whole } else { free(kept) };
        let size = wish.size_in(room);
        placed[i] = Placed { size, rect: wish.rect_in(room, picture.unwrap_or(size)) };
        let Some((edge, zone)) = wish.exclusive().filter(|_| picture.is_some()) else { continue };
        let more = |margin: f64, left: f64| (zone + margin).min(left).max(0.);
        let (across, down) = (room.width - least.width, room.height - least.height);
        match edge {
            Anchor::TOP => kept.top += more(wish.margin.top, down),
            Anchor::BOTTOM => kept.bottom += more(wish.margin.bottom, down),
            Anchor::LEFT => kept.left += more(wish.margin.left, across),
            _ => kept.right += more(wish.margin.right, across),
        }
    }
    (placed, kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Size = Size::new(1000., 600.);
    const PANEL: Insets = Insets { top: 30., right: 0., bottom: 0., left: 0. };

    fn wish(anchor: Anchor, size: (i32, i32), zone: ExclusiveZone) -> Wish {
        let (layer, keyboard, margin) = (Layer::Top, KeyboardInteractivity::None, Insets::default());
        Wish { layer, keyboard, anchor, size, margin, zone, edge: None }
    }

    fn rects(wishes: &[Wish]) -> (Vec<Rect>, Insets) {
        let sized = |wish: &Wish| Item { wish: *wish, picture: Some(wish.size_in(Rect::new(0., 0., 1000., 600.))) };
        let mut items: Vec<_> = wishes.iter().map(sized).collect();
        // As clients do: they draw at the size they are told.
        for (item, placed) in items.iter_mut().zip(arrange(OUTPUT, PANEL, &sized_first(wishes)).0) {
            item.picture = Some(placed.size);
        }
        let (placed, kept) = arrange(OUTPUT, PANEL, &items);
        (placed.iter().map(|placed| placed.rect).collect(), kept)
    }

    fn sized_first(wishes: &[Wish]) -> Vec<Item> {
        wishes.iter().map(|wish| Item { wish: *wish, picture: Some(Size::new(1., 1.)) }).collect()
    }

    #[test]
    fn a_surface_is_at_its_anchors_and_within_its_margins() {
        let margin = Insets { top: 1., right: 2., bottom: 3., left: 4. };
        let at = |anchor, size| rects(&[Wish { margin, ..wish(anchor, size, ExclusiveZone::DontCare) }]).0[0];
        assert_eq!(at(Anchor::empty(), (100, 50)), Rect::new(450., 275., 100., 50.));
        assert_eq!(at(Anchor::TOP | Anchor::LEFT, (100, 50)), Rect::new(4., 1., 100., 50.));
        assert_eq!(at(Anchor::BOTTOM | Anchor::RIGHT, (100, 50)), Rect::new(898., 547., 100., 50.));
        assert_eq!(at(Anchor::all(), (0, 0)), Rect::new(4., 1., 994., 596.));
    }

    #[test]
    fn exclusive_zones_begin_below_the_panel_and_add_up() {
        let across = Anchor::LEFT | Anchor::RIGHT;
        let bar = |edge| wish(edge | across, (0, 40), ExclusiveZone::Exclusive(40));
        let side = wish(Anchor::LEFT, (60, 100), ExclusiveZone::Exclusive(50));
        let rest = wish(Anchor::all(), (0, 0), ExclusiveZone::Neutral);
        let all = wish(Anchor::all(), (0, 0), ExclusiveZone::DontCare);
        // The ones that keep nothing free come first, and still know of the others.
        let (rects, kept) = rects(&[rest, all, bar(Anchor::TOP), bar(Anchor::TOP), bar(Anchor::BOTTOM), side]);
        assert_eq!(rects[0], Rect::new(50., 110., 950., 450.));
        assert_eq!(rects[1], Rect::new(0., 0., 1000., 600.));
        assert_eq!([rects[2].y, rects[3].y, rects[4].y], [30., 70., 560.]);
        assert_eq!(rects[5], Rect::new(0., 285., 60., 100.));
        assert_eq!(kept, Insets { top: 80., right: 0., bottom: 40., left: 50. });
    }

    #[test]
    fn a_corner_keeps_nothing_free_unless_it_says_at_which_edge() {
        let corner = wish(Anchor::TOP | Anchor::LEFT, (50, 50), ExclusiveZone::Exclusive(50));
        assert_eq!(rects(&[corner]).1, Insets::default());
        let said = Wish { edge: Some(Anchor::LEFT), ..corner };
        assert_eq!(rects(&[said]).1, Insets { left: 50., ..Insets::default() });
    }

    #[test]
    fn no_numbers_leave_windows_without_room() {
        let far = Insets { top: i32::MAX.into(), right: i32::MIN.into(), bottom: 0., left: 0. };
        let greedy = |anchor| Wish { margin: far, ..wish(anchor, (i32::MAX, 0), ExclusiveZone::Exclusive(u32::MAX)) };
        let along = Anchor::TOP | Anchor::BOTTOM;
        let (_, kept) = rects(&[greedy(Anchor::LEFT | along), greedy(Anchor::RIGHT | along), greedy(Anchor::all())]);
        assert!(kept.left + kept.right <= 500. && kept.top + kept.bottom <= 285., "{kept:?}");
        assert!([kept.left, kept.right, kept.top, kept.bottom].iter().all(|side| *side >= 0.), "{kept:?}");
    }

    #[test]
    fn a_surface_without_a_picture_keeps_nothing_free() {
        let bar = wish(Anchor::TOP, (100, 40), ExclusiveZone::Exclusive(40));
        assert_eq!(arrange(OUTPUT, PANEL, &[Item { wish: bar, picture: None }]).1, Insets::default());
    }
}
