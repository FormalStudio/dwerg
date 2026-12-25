//! The layout of a workspace without one: windows lie where the user put them, and those at an edge form groups.

use crate::{Arrangement, Axis, Event, Field, Layout, Node, Place, Side, Size, Tile, WindowId};

/// GNOME's desktop, with halves, quarters and what is snapped together as one group.
#[derive(Clone, Copy, Debug)]
pub struct Free;

impl Layout for Free {
    fn name(&self) -> &str {
        "free"
    }

    fn next(&self, last: &Arrangement, event: &Event, field: &Field) -> Arrangement {
        let Arrangement::Free { .. } = last else { return Arrangement::default() };
        let mut next = last.clone();
        match *event {
            Event::Opened(id) => {
                if let (Some((tile, size)), Arrangement::Free { groups }) =
                    (field.windows.get(&id).and_then(|window| window.tile), &mut next)
                {
                    snap(groups, id, tile, size, field);
                }
            }
            Event::Closed(id) => next.remove(id),
            Event::Put(id, Place::Beside(other, side)) if id != other && next.contains(other) => {
                next.remove(id);
                next.split(other, side, id);
            }
            Event::Put(id, Place::Swap(other)) if next.contains(other) => next.swap(id, other),
            Event::Put(..) | Event::Asked(..) | Event::Area { .. } => {}
        }
        next
    }
}

/// Puts a window at an edge or in a corner: in the group in front, if it is in the picture and is divided that way, with
/// the size that the group has left there, and else in a group of its own. What was in that place of the group lies
/// under it from then on, in a group of its own as well.
fn snap(groups: &mut Vec<Node>, id: WindowId, tile: Tile, size: Size, field: &Field) {
    let seen = |group: &Node| group.windows().iter().any(|id| field.windows.get(id).is_some_and(|window| window.seen));
    if let Some(front) = groups.iter().rposition(seen) {
        let under = groups[front].clone();
        if let Some(place) = place(&mut groups[front], tile, size) {
            *place = Node::Window(id);
            let stay = groups[front].windows();
            groups.extend(under.kept(true, &mut |id| !stay.contains(&id)).filter(|under| *under != Node::Hole));
            let front = groups.remove(front);
            groups.push(front);
            return;
        }
    }
    let mut group = Node::Hole;
    if let Some(place) = place(&mut group, tile, size) {
        *place = Node::Window(id);
        groups.push(group);
    }
}

/// The part of a group at an edge or in a corner, divided off if it is not yet. None when the group is divided another
/// way.
fn place(group: &mut Node, tile: Tile, size: Size) -> Option<&mut Node> {
    let (x, y) = tile.sides();
    match (x, y) {
        (Some(x), None) => part(group, x, size.width, false),
        (None, Some(y)) => part(group, y, size.height, false),
        (Some(x), Some(y)) if matches!(group, Node::Split { axis: Axis::Vertical, .. }) => {
            part(part(group, y, size.height, false)?, x, size.width, true)
        }
        (Some(x), Some(y)) => part(part(group, x, size.width, false)?, y, size.height, true),
        (None, None) => None,
    }
}

/// The part of a node at a side. One that is not divided that way is, when it is empty or its window may go under.
fn part(node: &mut Node, side: Side, share: f64, over: bool) -> Option<&mut Node> {
    let divided = matches!(node, Node::Split { axis, .. } if *axis == side.axis());
    if !divided {
        if *node != Node::Hole && !over {
            return None;
        }
        let first = if side.is_after() { 1. - share } else { share };
        *node = Node::split(side.axis(), first, Node::Hole, Node::Hole);
    }
    let Node::Split { parts, .. } = node else { return None };
    let part = if side.is_after() { parts.last_mut() } else { parts.first_mut() };
    part.map(|(_, part)| part)
}
