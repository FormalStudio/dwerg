//! One tree that fills the work area: each new window halves the place of another one.

use crate::{
    Arrangement, Ask, Axis, Event, Field, Layout, Node, Place, Rect, Side, WindowId, resolve::Seen, tiles::round,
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
            Event::Put(id, place) => {
                // One that has no leaf yet, and gets none here, is opened after this.
                if let Some(put) = put(&next, id, place, field).filter(|put| !field.loses(&next, put)) {
                    next = put;
                }
            }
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
    let now = field.tree(Seen::Bare(Some(beside)), tree);
    let place = now.place(beside);
    let fits =
        |other: WindowId, place: Rect| sides(place).into_iter().find(|side| halves(place, *side, [other, id], field));
    let mut there = place.and_then(|place| Some((beside, fits(beside, place)?)));
    if there.is_none() {
        let mut most = 0.;
        for (other, place) in now.tiles() {
            let size = place.width * place.height;
            if size > most
                && let Some(side) = fits(other, place)
            {
                (most, there) = (size, Some((other, side)));
            }
        }
    }
    let sides = sides(place.unwrap_or(field.area));
    // In no half, but maybe when the others give way.
    let there = there.or_else(|| Some((beside, sides.into_iter().find(|side| now.takes(beside, side.axis(), id))?)));
    let (other, side) = there.unwrap_or((beside, sides[0]));
    tree.split(other, side, id);
}

fn put(last: &Arrangement, id: WindowId, place: Place, field: &Field) -> Option<Arrangement> {
    let mut next = last.clone();
    match place {
        Place::Beside(other, side) if id != other && last.contains(other) => {
            next.remove(id);
            next.split(other, side, id);
        }
        Place::Swap(other) if last.contains(other) && last.contains(id) => next.swap(id, other),
        Place::Swap(other) if last.contains(other) => open(&mut next, id, Some(other), field),
        _ => return None,
    }
    Some(next)
}

fn asked(last: &Arrangement, id: WindowId, ask: Ask, field: &Field) -> Option<Arrangement> {
    match ask {
        Ask::Move(side) => field.moved(last, id, side),
        Ask::Column(_) => None,
        Ask::NextSize => next_size(last, id, field),
        Ask::Turn => {
            let (mut next, tiles) = (last.clone(), field.tiles(last));
            let turned = next.at_split(id, &mut |axis, parts, _| {
                let turns = shown(parts, |id| tiles.contains_key(&id)).len() > 1;
                if turns {
                    *axis = axis.across();
                }
                turns
            });
            turned.then_some(next)
        }
    }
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
    let widths = round(&field.tiling.widths, now?, false).into_iter().filter(|width| *width < 1.);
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
