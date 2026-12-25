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
        let Arrangement::Free { groups } = last else { return Arrangement::default() };
        let mut groups = groups.clone();
        match *event {
            Event::Opened(id) => {
                if let Some((tile, size)) = field.windows.get(&id).and_then(|window| window.tile) {
                    snap(&mut groups, id, tile, size, field);
                }
            }
            Event::Closed(id) => close(&mut groups, id, field),
            Event::Put(id, Place::Beside(other, side)) if id != other && last.contains(other) => {
                close(&mut groups, id, field);
                let mut next = Arrangement::Free { groups };
                next.split(other, side, id);
                return next;
            }
            Event::Put(id, Place::Swap(other)) if last.contains(other) => {
                let mut next = last.clone();
                next.swap(id, other);
                return next;
            }
            Event::Put(..) | Event::Asked(..) | Event::Area { .. } | Event::Limits(_) => {}
        }
        Arrangement::Free { groups }
    }
}

/// How far in front a group is: as far as the first of its windows that can be seen. None when none can.
fn front(group: &Node, field: &Field) -> Option<usize> {
    group.windows().iter().filter_map(|id| field.windows.get(id)?.front).max()
}

/// Puts a window at an edge or in a corner: in the group in front, if it is divided that way, with the size that the group
/// has left there, and else in a group of its own. What was in that place of the group lies under it from then on, in a
/// group of its own as well.
fn snap(groups: &mut Vec<Node>, id: WindowId, tile: Tile, size: Size, field: &Field) {
    let first = groups.iter_mut().filter(|group| front(group, field).is_some()).max_by_key(|group| front(group, field));
    if let Some(group) = first {
        let mut under = group.clone();
        if let Some(place) = place(group, tile, size) {
            *place = Node::Window(id);
            under.keep(true, &mut |id| !group.contains(id));
            groups.extend((under != Node::Hole).then_some(under));
            return;
        }
    }
    let mut group = Node::Hole;
    if let Some(place) = place(&mut group, tile, size) {
        *place = Node::Window(id);
        groups.push(group);
    }
}

/// Takes a window out of its group. What lay right under the room it leaves is in the picture there now, so it belongs to
/// the group from then on.
fn close(groups: &mut Vec<Node>, id: WindowId, field: &Field) {
    let Some(at) = groups.iter().position(|group| group.contains(id)) else { return };
    let mut group = groups.swap_remove(at);
    group.keep(true, &mut |other| other != id);
    if group == Node::Hole {
        return;
    }
    let place = front(&group, field);
    groups.sort_by_key(|group| front(group, field));
    for at in (0..groups.len()).rev().filter(|at| front(&groups[*at], field) <= place).collect::<Vec<_>>() {
        let Some(joined) = join(&group, &groups[at]) else { break };
        group = joined;
        groups.remove(at);
    }
    groups.push(group);
}

/// Two groups as one, with the shares of the first, when each window of the second lies where the first has room.
fn join(over: &Node, under: &Node) -> Option<Node> {
    match (over, under) {
        (Node::Hole, node) | (node, Node::Hole) => Some(node.clone()),
        (Node::Split { axis, parts }, Node::Split { axis: other, parts: others })
            if axis == other && parts.len() == others.len() =>
        {
            let joined = |((share, over), (_, under)): (&(f64, Node), &(f64, Node))| Some((*share, join(over, under)?));
            let parts = parts.iter().zip(others).map(joined).collect::<Option<_>>()?;
            Some(Node::Split { axis: *axis, parts })
        }
        _ => None,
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
