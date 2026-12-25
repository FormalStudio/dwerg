//! Three layouts for the tests of the model: a tree, a strip, and one that answers anything.

use std::{cell::RefCell, collections::BTreeMap};

use dwerg_layout::{Arrangement, Ask, Axis, Column, Event, Field, Layout, Node, Place, Side, WindowId, WorkspaceId};

use super::{Random, w};

thread_local! {
    /// The questions that [`Halves`] was asked last on this thread.
    static ASKED: RefCell<BTreeMap<WorkspaceId, u32>> = const { RefCell::new(BTreeMap::new()) };
}

/// The number of the last question about each workspace since this was called before.
pub fn asked() -> BTreeMap<WorkspaceId, u32> {
    ASKED.take()
}

/// A new window halves the place of the one it goes beside, along its longer side.
#[derive(Debug)]
pub struct Halves;

impl Layout for Halves {
    fn name(&self) -> &str {
        "halves"
    }

    fn next(&self, last: &Arrangement, event: &Event, field: &Field) -> Arrangement {
        if let Some(question) = field.question {
            ASKED.with_borrow_mut(|asked| asked.insert(field.workspace, question));
        }
        let mut next = if let Arrangement::Fill(_) = last { last.clone() } else { Arrangement::Fill(Node::Hole) };
        match *event {
            Event::Opened(id) => match field.beside {
                Some(beside) => {
                    let place = field.resolve(&next).places.get(&beside).map(|(rect, _)| *rect);
                    let tall = place.is_some_and(|rect| rect.height > rect.width);
                    next.split(beside, if tall { Side::Bottom } else { Side::Right }, id);
                }
                None => next = Arrangement::Fill(Node::Window(id)),
            },
            Event::Closed(id) => next.remove(id),
            Event::Put(id, Place::Beside(other, side)) if id != other => {
                next.remove(id);
                next.split(other, side, id);
            }
            Event::Put(id, Place::Swap(other)) => next.swap(id, other),
            Event::Asked(id, Ask::Move(side)) => {
                let read = next.windows();
                let Some(at) = read.iter().position(|other| *other == id) else { return next };
                let beside = if side.is_after() { Some(at + 1) } else { at.checked_sub(1) };
                if let Some(other) = beside.and_then(|at| read.get(at)) {
                    next.swap(id, *other);
                }
            }
            _ => {}
        }
        next
    }
}

/// A new window is a column of its own.
#[derive(Debug)]
pub struct Row;

fn column(columns: &[Column], id: WindowId) -> Option<usize> {
    columns.iter().position(|column| column.node.windows().contains(&id))
}

impl Layout for Row {
    fn name(&self) -> &str {
        "row"
    }

    fn next(&self, last: &Arrangement, event: &Event, field: &Field) -> Arrangement {
        let mut next = if let Arrangement::Strip(_) = last { last.clone() } else { Arrangement::Strip(Vec::new()) };
        let own = |id| Column { width: field.tiling.column_width, by_hand: false, node: Node::Window(id) };
        let insert = |next: &mut Arrangement, at: usize, id| {
            if let Arrangement::Strip(columns) = next {
                columns.insert(at.min(columns.len()), own(id));
            }
        };
        let of = |next: &Arrangement, id| match next {
            Arrangement::Strip(columns) => column(columns, id),
            _ => None,
        };
        match *event {
            Event::Opened(id) => {
                let at = field.beside.and_then(|beside| of(&next, beside)).map_or(0, |at| at + 1);
                insert(&mut next, at, id);
            }
            Event::Closed(id) => next.remove(id),
            Event::Put(id, place) => match place {
                Place::Swap(other) => next.swap(id, other),
                Place::Column(number) => {
                    let at = field.column(&next, id, number);
                    next.remove(id);
                    insert(&mut next, at, id);
                }
                Place::Beside(other, side) if other != id => {
                    next.remove(id);
                    let at = of(&next, other);
                    match (side.axis(), at) {
                        (Axis::Vertical, _) => next.split(other, side, id),
                        (Axis::Horizontal, Some(at)) => insert(&mut next, at + usize::from(side.is_after()), id),
                        _ => {}
                    }
                }
                Place::Beside(..) => {}
            },
            Event::Asked(id, Ask::Column(side)) => {
                let Arrangement::Strip(columns) = &next else { return next };
                let Some(at) = column(columns, id) else { return next };
                let beside = if side.is_after() { Some(at + 1) } else { at.checked_sub(1) };
                let other = beside.and_then(|at| columns.get(at)).and_then(|column| column.node.windows().pop());
                if let Some(other) = other {
                    next.remove(id);
                    next.split(other, Side::Bottom, id);
                }
            }
            Event::Asked(..) | Event::Area { .. } | Event::Limits(_) => {}
        }
        next
    }
}

/// Answers with any tree: windows left out, twice or never heard of, and shares that are none.
#[derive(Debug)]
pub struct Wild;

pub fn wild(random: &mut Random, deep: u32) -> Node {
    match random.below(if deep == 0 { 3 } else { 6 }) {
        0 => Node::Hole,
        1 | 2 => Node::Window(w(1 + random.below(16))),
        _ => {
            let axis = if random.one_in(2) { Axis::Horizontal } else { Axis::Vertical };
            let shares = [0.5, 0.05, 0., -1., 1e300, f64::NAN, f64::INFINITY, 0.3];
            let part = |random: &mut Random| (random.pick(&shares).unwrap(), wild(random, deep - 1));
            Node::Split { axis, parts: (0..random.below(5)).map(|_| part(random)).collect() }
        }
    }
}

impl Layout for Wild {
    fn name(&self) -> &str {
        "wild"
    }

    fn next(&self, last: &Arrangement, event: &Event, field: &Field) -> Arrangement {
        let about = format!("{event:?} {:?} {}", field.order, last.windows().len());
        let mut random = Random(about.bytes().fold(7, |sum, byte| sum * 31 % 1_000_003 + u64::from(byte)));
        match random.below(5) {
            0 => Arrangement::Free { groups: (0..random.below(4)).map(|_| wild(&mut random, 3)).collect() },
            1 | 2 => Arrangement::Fill(wild(&mut random, 4)),
            _ => {
                let widths = [0.5, 1. / 3., 1., 7., -2., f64::NAN];
                let column = |random: &mut Random| Column {
                    width: random.pick(&widths).unwrap(),
                    by_hand: random.one_in(2),
                    node: wild(random, 3),
                };
                Arrangement::Strip((0..random.below(6)).map(|_| column(&mut random)).collect())
            }
        }
    }
}
