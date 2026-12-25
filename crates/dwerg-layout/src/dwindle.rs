//! One tree that fills the work area: each new window halves the place of another one.

use crate::{
    Arrangement, Ask, Axis, Event, Field, Layout, Node, Place, Rect, Side, WindowId,
    tiles::{pass, round},
};

/// A new window halves the focused one's place along its longer side, and splits keep their direction.
#[derive(Clone, Copy, Debug)]
pub struct Dwindle;

impl Layout for Dwindle {
    fn name(&self) -> &str {
        "dwindle"
    }

    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement {
        let mut next = tree(last);
        match *event {
            Event::Opened(id) => open(&mut next, id, field.beside, field),
            Event::Closed(id) => next.remove(id),
            Event::Put(id, Place::Beside(other, side)) if id != other && next.contains(other) => {
                next.remove(id);
                next.split(other, side, id);
            }
            Event::Put(id, Place::Swap(other)) if next.contains(other) => {
                if next.contains(id) {
                    next.swap(id, other);
                } else {
                    open(&mut next, id, Some(other), field);
                }
            }
            // One that has no leaf yet is opened after this.
            Event::Put(..) => {}
            Event::Asked(id, ask) => {
                if let Some(asked) = asked(&next, id, ask, field).filter(|asked| !field.loses(&next, asked)) {
                    next = asked;
                }
            }
            Event::Area { was } => {
                if longer(was) != longer(field.area) {
                    next.nodes_mut().into_iter().for_each(Node::turn);
                }
            }
            // The shares give way by themselves.
            Event::Limits(_) => {}
        }
        next
    }
}

/// An arrangement as one tree. The columns of a strip lie side by side in it.
fn tree(last: Arrangement) -> Arrangement {
    Arrangement::Fill(match last {
        Arrangement::Fill(node) => node,
        Arrangement::Strip(mut columns) if columns.len() == 1 => columns.remove(0).node,
        Arrangement::Strip(columns) if !columns.is_empty() => {
            let sum: f64 = columns.iter().map(|column| column.width).sum();
            let parts = columns.into_iter().map(|column| (column.width / sum, column.node)).collect();
            Node::Split { axis: Axis::Horizontal, parts }
        }
        Arrangement::Strip(_) | Arrangement::Free { .. } => Node::Hole,
    })
}

fn longer(rect: Rect) -> Axis {
    if rect.height > rect.width { Axis::Vertical } else { Axis::Horizontal }
}

fn after(axis: Axis) -> Side {
    if axis == Axis::Horizontal { Side::Right } else { Side::Bottom }
}

/// The sides a new window can take of a place, the better one first.
fn sides(place: Rect) -> [Side; 2] {
    let axis = longer(place);
    [after(axis), after(axis.across())]
}

/// Whether two windows have room in the halves of a place.
fn halves(place: Rect, side: Side, windows: [WindowId; 2], field: &Field) -> bool {
    let half = |length: f64| ((length - field.tiling.gap) / 2.).floor();
    let (width, height) = match side.axis() {
        Axis::Horizontal => (half(place.width), place.height),
        Axis::Vertical => (place.width, half(place.height)),
    };
    windows.map(|id| field.least(id)).iter().all(|least| least.width <= width && least.height <= height)
}

/// Halves the place of a window for a new one, or the largest one that has room for both.
fn open(tree: &mut Arrangement, id: WindowId, beside: Option<WindowId>, field: &Field) {
    let Some(beside) = beside else { return *tree = Arrangement::Fill(Node::Window(id)) };
    let bare = field.bare(Some(beside));
    let place = bare.place(tree, beside);
    let fits = |other: WindowId, place: Rect| {
        sides(place).into_iter().find(|side| halves(place, *side, [other, id], field)).map(|side| (other, side))
    };
    if let Some((other, side)) = place.and_then(|place| fits(beside, place)) {
        return tree.split(other, side, id);
    }
    let mut largest = None;
    for (other, (place, _)) in bare.resolve(tree).places {
        let size = place.width * place.height;
        if largest.is_none_or(|(most, _)| size > most)
            && let Some(there) = fits(other, place)
        {
            largest = Some((size, there));
        }
    }
    if let Some((_, (other, side))) = largest {
        return tree.split(other, side, id);
    }
    // In no half, but maybe when the others give way.
    let sides = sides(place.unwrap_or(field.area));
    let split = |side: &Side| {
        let mut next = tree.clone();
        next.split(beside, *side, id);
        next
    };
    let there = |next: &Arrangement| bare.place(next, id).is_some() && !field.loses(tree, next);
    let next = sides.iter().map(split).find(there).unwrap_or_else(|| split(&sides[0]));
    *tree = next;
}

fn asked(last: &Arrangement, id: WindowId, ask: Ask, field: &Field) -> Option<Arrangement> {
    let mut next = last.clone();
    match ask {
        Ask::Move(side) => pass(&mut next, id, field.toward(last, id, side)?, side),
        Ask::Column(_) => return None,
        Ask::NextSize => return next_size(last, id, field),
        Ask::Turn => {
            let tiles = field.tiles(last);
            let turned = next.at_split(id, &mut |axis, parts, _| {
                let turns = shown(parts, |id| tiles.contains_key(&id)).len() > 1;
                if turns {
                    *axis = axis.across();
                }
                turns
            });
            return turned.then_some(next);
        }
    }
    Some(next)
}

/// The numbers of the parts with a window to show.
fn shown(parts: &[(f64, Node)], has: impl Fn(WindowId) -> bool) -> Vec<usize> {
    (0..parts.len()).filter(|at| parts[*at].1.windows().into_iter().any(&has)).collect()
}

/// Gives a window the next share of the smallest split that it shares with another one to be seen.
fn next_size(last: &Arrangement, id: WindowId, field: &Field) -> Option<Arrangement> {
    let tiles = field.tiles(last);
    let has = |id| tiles.contains_key(&id);
    // What the parts to be seen have together, and what this one has of that.
    let shares = |parts: &[(f64, Node)], at: usize| {
        let shown = shown(parts, has);
        let sum: f64 = shown.iter().map(|part| parts[*part].0).sum();
        (shown.len() > 1).then_some((shown, parts[at].0 / sum))
    };
    let mut now = None;
    last.clone().at_split(id, &mut |_, parts, at| {
        now = shares(parts, at).map(|(_, share)| share);
        now.is_some()
    });
    let widths = round(&field.tiling.widths, now? + 1e-6, false).into_iter().filter(|width| *width < 1.);
    let with = |width: f64| {
        let mut next = last.clone();
        next.at_split(id, &mut |_, parts, at| {
            let Some((shown, now)) = shares(parts, at) else { return false };
            for part in shown {
                parts[part].0 *= if part == at { width / now } else { (1. - width) / (1. - now) };
            }
            true
        });
        next
    };
    field.resized(last, id, widths.map(with))
}
