//! Columns side by side, as long as they need, of which the display shows a part.

use std::collections::BTreeSet;

use crate::{
    Arrangement, Ask, Axis, Column, Event, Field, Layout, Node, Place, Side, WindowId,
    tiles::{pass, round},
};

/// A new window is a column to the right of the focused one, and no other changes its size.
#[derive(Clone, Copy, Debug)]
pub struct Scrolling;

impl Layout for Scrolling {
    fn name(&self) -> &str {
        "scrolling"
    }

    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement {
        let mut columns = strip(last, field);
        let new = |id| Column { width: field.tiling.column_width, by_hand: false, node: Node::Window(id) };
        match *event {
            Event::Opened(id) => {
                let at = field.beside.and_then(|beside| find(&columns, beside)).map_or(0, |at| at + 1);
                columns.insert(at, new(id));
            }
            Event::Closed(id) => drop(take(&mut columns, id)),
            Event::Put(id, place) => {
                let last = Arrangement::Strip(columns.clone());
                put(&mut columns, id, place, &new, field);
                let mut had: BTreeSet<_> = field.resolve(&last).places.into_keys().collect();
                had.insert(id);
                give_columns(&mut columns, &had, field);
            }
            Event::Asked(id, ask) => {
                let last = Arrangement::Strip(columns);
                let next = asked(&last, id, ask, field).filter(|next| !field.loses(&last, next));
                return next.unwrap_or(last);
            }
            // Those without room on a smaller area float, so that they are back in their columns on the larger one.
            Event::Area { .. } => {}
            Event::Limits(id) => give_columns(&mut columns, &BTreeSet::from([id]), field),
        }
        Arrangement::Strip(columns)
    }
}

/// The columns of an arrangement. In a tree those are the parts that lie side by side.
fn strip(last: Arrangement, field: &Field) -> Vec<Column> {
    let column = |(width, node)| Column { width, by_hand: false, node };
    match last {
        Arrangement::Strip(columns) => columns,
        Arrangement::Fill(Node::Split { axis: Axis::Horizontal, parts }) => parts.into_iter().map(column).collect(),
        Arrangement::Fill(Node::Hole) | Arrangement::Free { .. } => Vec::new(),
        Arrangement::Fill(node) => vec![column((field.tiling.column_width, node))],
    }
}

fn find(columns: &[Column], id: WindowId) -> Option<usize> {
    columns.iter().position(|column| column.node.contains(id))
}

/// Takes a window out, as a column as wide as the one it was in.
fn take(columns: &mut Vec<Column>, id: WindowId) -> Option<Column> {
    let at = find(columns, id)?;
    if columns[at].node == Node::Window(id) {
        return Some(columns.remove(at));
    }
    columns[at].node.keep(false, &mut |other| other != id);
    Some(Column { node: Node::Window(id), ..columns[at] })
}

/// Puts a column on a side of the one with a window.
fn insert(columns: &mut Vec<Column>, beside: WindowId, side: Side, column: Column) {
    let at = find(columns, beside).map_or(columns.len(), |at| at + usize::from(side.is_after()));
    columns.insert(at, column);
}

fn put(columns: &mut Vec<Column>, id: WindowId, place: Place, new: &dyn Fn(WindowId) -> Column, field: &Field) {
    match place {
        Place::Column(number) => {
            let at = field.column(&Arrangement::Strip(columns.clone()), id, number);
            let column = take(columns, id).unwrap_or_else(|| new(id));
            columns.insert(at.min(columns.len()), column);
        }
        Place::Beside(other, side) if id != other && find(columns, other).is_some() => {
            let column = take(columns, id).unwrap_or_else(|| new(id));
            match (side.axis(), find(columns, other)) {
                (Axis::Vertical, Some(at)) => columns[at].node.halve(other, side, id),
                _ => insert(columns, other, side, column),
            }
        }
        Place::Swap(other) if id != other && find(columns, other).is_some() => {
            if find(columns, id).is_none() {
                return insert(columns, other, Side::Right, new(id));
            }
            let mut strip = Arrangement::Strip(std::mem::take(columns));
            strip.swap(id, other);
            *columns = strip_of(strip);
        }
        // One that has no leaf yet is opened after this.
        Place::Beside(..) | Place::Swap(_) => {}
    }
}

fn strip_of(arrangement: Arrangement) -> Vec<Column> {
    if let Arrangement::Strip(columns) = arrangement { columns } else { Vec::new() }
}

/// Gives those of some windows a column of their own that have no room under the others of theirs, but would have it there.
fn give_columns(columns: &mut Vec<Column>, windows: &BTreeSet<WindowId>, field: &Field) {
    let fits = |id: &WindowId| {
        let away = field.windows.get(id).is_none_or(|window| window.away);
        !away && field.least(*id).height <= field.area.height
    };
    let mut windows: BTreeSet<_> = windows.iter().copied().filter(fits).collect();
    loop {
        let places = field.resolve(&Arrangement::Strip(columns.clone())).places;
        let Some(id) = windows.iter().copied().find(|id| !places.contains_key(id)) else { return };
        windows.remove(&id);
        let others = find(columns, id).map(|at| columns[at].node.windows()).unwrap_or_default();
        if let Some(other) = others.into_iter().find(|other| *other != id)
            && let Some(column) = take(columns, id)
        {
            insert(columns, other, Side::Right, column);
        }
    }
}

fn asked(last: &Arrangement, id: WindowId, ask: Ask, field: &Field) -> Option<Arrangement> {
    let mut next = last.clone();
    let mut columns = strip_of(last.clone());
    match ask {
        Ask::NextSize | Ask::Turn => return next_size(last, id, field, ask == Ask::Turn),
        Ask::Move(side) if side.axis() == Axis::Vertical => {
            let other = field.toward(last, id, side)?;
            pass(&mut next, id, other, side);
            return Some(next);
        }
        Ask::Column(side) if side.axis() == Axis::Vertical => return None,
        Ask::Move(side) | Ask::Column(side) => {
            let tiles = field.tiles(last);
            let shown = |column: &Column| column.node.windows().into_iter().find(|w| *w != id && tiles.contains_key(w));
            let at = find(&columns, id)?;
            // Out of a shared column, or past the next one that is to be seen, or into it.
            if let Some(other) = shown(&columns[at]) {
                let column = take(&mut columns, id)?;
                insert(&mut columns, other, side, column);
            } else {
                let beside = if side.is_after() {
                    columns[at + 1..].iter().find_map(shown)
                } else {
                    columns[..at].iter().rev().find_map(shown)
                };
                let other = beside?;
                let column = take(&mut columns, id)?;
                if matches!(ask, Ask::Move(_)) {
                    insert(&mut columns, other, side, column);
                } else {
                    let at = find(&columns, other)?;
                    columns[at].node.append(id);
                }
            }
        }
    }
    Some(Arrangement::Strip(columns))
}

/// Gives the column of a window the next width, or the one before.
fn next_size(last: &Arrangement, id: WindowId, field: &Field, back: bool) -> Option<Arrangement> {
    let gap = field.tiling.gap;
    let now = field.bare(None).resolve(last).strip?.column(id)?.width;
    let widths = round(&field.tiling.widths, (now + gap) / (field.area.width + gap), back);
    let with = |width: f64| {
        let mut columns = strip_of(last.clone());
        for column in columns.iter_mut().filter(|column| column.node.contains(id)) {
            (column.width, column.by_hand) = (width, true);
        }
        Arrangement::Strip(columns)
    };
    field.resized(last, id, widths.into_iter().map(with))
}
