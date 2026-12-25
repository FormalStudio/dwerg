//! How each workspace is laid out: which layout it has, the order of its windows, and that every window that belongs into
//! its arrangement is there, whatever happened to windows, workspaces and outputs.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::{
    Arrangement, Ask, Column, Desktop, Displays, Edges, Event, Extent, Field, Follow, Free, Insets, Layout, Level,
    Node, Occupant, Output, OutputId, Point, Rect, Scroll, Side, Size, Spot, Tile, WindowId, WorkspaceId,
};

/// The windows of a workspace, laid out.
#[derive(Clone, Debug)]
pub(crate) struct Laid {
    /// What the user chose for this workspace.
    chosen: Option<&'static dyn Layout>,
    /// One that cannot answer, and who does in its place.
    stand_in: Option<(&'static dyn Layout, &'static dyn Layout)>,
    layout: &'static dyn Layout,
    /// All its windows. Belongs to the workspace and not to a layout.
    order: Vec<WindowId>,
    now: Shelf,
    /// What other layouts left behind here.
    kept: Vec<(&'static dyn Layout, Shelf)>,
    /// Where the windows with a leaf are on the desktop, in a strip with the view at its start.
    places: BTreeMap<WindowId, (Rect, Edges)>,
    /// How often the layout was asked. An answer to an older question comes too late.
    question: u32,
    /// Where the user moved the strip, or pulled a column, in this command.
    moved: Option<Anchor>,
}

/// An arrangement, and what it was made for.
#[derive(Clone, Debug, Default)]
struct Shelf {
    arrangement: Arrangement,
    /// The workspace's order when it was put away.
    order: Vec<WindowId>,
    area: Option<Rect>,
    strip: Option<Scroll>,
    /// Where the user has the strip. The view follows from it, and is another one while there is not enough room or its
    /// column is away.
    rest: Option<Rest>,
    /// Windows the layout gave no leaf. They float, and it is asked again after an event that is not about a
    /// new window.
    left_out: Vec<WindowId>,
    /// The column that was in use last.
    followed: Option<WindowId>,
}

/// A place of a strip.
#[derive(Clone, Debug)]
struct Rest {
    by: Anchor,
    /// How far from the left edge of the area each window's column was then.
    lefts: Vec<(WindowId, f64)>,
}

/// A place of a strip, by one of its columns.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Anchor {
    window: WindowId,
    at: At,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    /// So far from the left edge of the area to the column's left edge.
    Left(f64),
    /// The same to its right edge.
    Right(f64),
    Middle,
}

/// A window in the user's hand, and what it goes back to.
#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub(crate) window: WindowId,
    pub(crate) rect: Rect,
    maximized: bool,
    fullscreen: bool,
}

/// What a window takes along to its new place.
#[derive(Clone, Copy)]
pub(crate) struct Luggage {
    window: WindowId,
    /// The width of its column, when the user gave it one and it was alone in it.
    width: Option<f64>,
    /// Its place among free windows, and its share of the area.
    tile: Option<(Tile, Size)>,
}

impl Default for Laid {
    fn default() -> Self {
        Self {
            chosen: None,
            stand_in: None,
            layout: &Free,
            order: Vec::new(),
            now: Shelf::default(),
            kept: Vec::new(),
            places: BTreeMap::new(),
            question: 0,
            moved: None,
        }
    }
}

fn is_free(layout: &'static dyn Layout) -> bool {
    layout == &Free as &dyn Layout
}

impl Laid {
    /// Puts the arrangement away and takes out what the other layout left behind here.
    fn change_to(&mut self, layout: &'static dyn Layout) {
        let kept = self.kept.iter().position(|(other, _)| *other == layout).map(|at| self.kept.swap_remove(at).1);
        let now = std::mem::replace(&mut self.now, kept.unwrap_or_default());
        self.kept.push((self.layout, Shelf { order: self.order.clone(), ..now }));
        self.layout = layout;
    }

    /// Puts a window in the order next to the one it is read after, or before.
    fn reorder(&mut self, id: WindowId) {
        // Groups have nothing to do with each other.
        let read = match &self.now.arrangement {
            Arrangement::Free { groups } => groups.iter().find(|group| group.contains(id)).map(Node::windows),
            other => Some(other.windows()),
        };
        let read = read.unwrap_or_default();
        let Some(at) = read.iter().position(|other| *other == id) else { return };
        let (before, after) = (at.checked_sub(1).map(|at| read[at]), read.get(at + 1).copied());
        let place = |to| self.order.iter().filter(|other| **other != id).position(|other| *other == to);
        let to = before.and_then(place).map(|at| at + 1).or(after.and_then(place));
        if let Some(to) = to {
            self.order.retain(|other| *other != id);
            self.order.insert(to, id);
        }
    }

    /// The nearest window before one in the order that has a leaf, or the first that has one.
    fn before(&self, id: WindowId) -> Option<WindowId> {
        let at = self.order.iter().position(|other| *other == id).unwrap_or(0);
        let mut before = self.order[..at].iter().rev();
        let arrangement = &self.now.arrangement;
        before.find(|other| arrangement.contains(**other)).copied().or_else(|| arrangement.windows().first().copied())
    }

    /// What a window takes along from here.
    fn luggage(&self, window: WindowId) -> Luggage {
        let width = match &self.now.arrangement {
            Arrangement::Strip(columns) => {
                let own = |column: &&Column| column.by_hand && column.node == Node::Window(window);
                columns.iter().find(own).map(|column| column.width)
            }
            _ => None,
        };
        Luggage { window, width, tile: self.tile(window) }
    }

    fn tile(&self, window: WindowId) -> Option<(Tile, Size)> {
        self.now.arrangement.tile(window).filter(|_| is_free(self.layout))
    }

    /// The layout it is to have, whoever stands in for that.
    fn wanted(&self) -> &'static dyn Layout {
        self.stand_in.map_or(self.layout, |(of, _)| of)
    }

    /// Where a window is, with the strip where it is.
    fn place(&self, id: WindowId) -> Option<(Rect, Edges)> {
        let view = self.now.strip.as_ref().map_or(0., |strip| strip.view);
        self.places.get(&id).map(|(rect, edges)| (Rect { x: rect.x - view, ..*rect }, *edges))
    }
}

/// The order of some windows only.
fn among(order: &[WindowId], windows: &BTreeSet<WindowId>) -> Vec<WindowId> {
    order.iter().copied().filter(|id| windows.contains(id)).collect()
}

impl Anchor {
    /// The view that has the column where it is to be, or none while it is away.
    fn view(self, strip: &Scroll, width: f64) -> Option<f64> {
        let column = strip.column(self.window)?;
        Some(match self.at {
            At::Left(at) => column.x - at,
            At::Right(at) => column.x + column.width - at,
            At::Middle => (column.x + (column.width - width) / 2.).round(),
        })
    }
}

impl Desktop {
    /// The layout a workspace has.
    pub fn layout(&self, workspace: WorkspaceId) -> Option<&'static dyn Layout> {
        self.laid.get(&workspace).map(|laid| laid.layout)
    }

    /// How the windows of a workspace share it.
    pub fn arrangement(&self, workspace: WorkspaceId) -> Option<&Arrangement> {
        self.laid.get(&workspace).map(|laid| &laid.now.arrangement)
    }

    /// The columns of a workspace that is a strip and has one to show.
    pub fn strip(&self, workspace: WorkspaceId) -> Option<&Scroll> {
        self.laid.get(&workspace)?.now.strip.as_ref()
    }

    /// The windows of a workspace in the order that every layout goes by, with those that float or are minimized.
    pub fn order(&self, workspace: WorkspaceId) -> &[WindowId] {
        self.laid.get(&workspace).map_or(&[], |laid| &laid.order)
    }

    /// Whether a window is to float where windows are laid out, by what it is or by what the user or a rule said. One
    /// that there is no room for floats too, until there is some, but not by this: it is not [placed](Desktop::is_placed).
    pub fn floats(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|window| {
            let by_itself = window.loose || window.state.level != Level::Normal;
            // One that is on every workspace has no place in the arrangement of any.
            self.is_sticky(id) || window.floats.unwrap_or(by_itself)
        })
    }

    /// The sides of a window that touch an edge or a neighbour because it is tiled.
    pub fn tiled(&self, id: WindowId) -> Edges {
        self.spot(id).map(|(_, edges)| edges).unwrap_or_default()
    }

    /// The half or the quarter a window has among free windows, by where it lies.
    pub fn tile(&self, id: WindowId) -> Option<Tile> {
        let laid = self.laid.get(&self.windows.get(&id)?.workspace)?;
        laid.tile(id).filter(|_| !self.is_held(id)).map(|(tile, _)| tile)
    }

    /// The windows that change their size when these sides of a window are pulled ([`Command::Pull`](crate::Command::Pull)),
    /// or none when there is no border.
    pub fn pulled(&self, id: WindowId, sides: Edges) -> Vec<WindowId> {
        let Some((on, laid)) = self.windows.get(&id).and_then(|w| Some((w.workspace, self.laid.get(&w.workspace)?)))
        else {
            return Vec::new();
        };
        let field = self.field(on, laid, None, &[]);
        let sides = chosen(sides).into_iter().flat_map(|side| field.pulled(&laid.now.arrangement, id, side));
        let mut windows: Vec<_> = sides.collect();
        windows.sort();
        windows.dedup();
        windows
    }

    pub(crate) fn is_held(&self, id: WindowId) -> bool {
        self.held.as_ref().is_some_and(|held| held.window == id)
    }

    /// Where an arrangement has a window, unless it is in the hand or floats.
    fn spot(&self, id: WindowId) -> Option<(Rect, Edges)> {
        let laid = self.laid.get(&self.windows.get(&id)?.workspace)?;
        let place = laid.place(id)?;
        let away = self.is_held(id) || !is_free(laid.layout) && self.floats(id);
        (!away).then_some(place)
    }

    /// Whether an arrangement gives a window its place.
    pub(crate) fn is_tiled(&self, id: WindowId) -> bool {
        self.spot(id).is_some()
    }

    /// Whether a layout gave a window its place.
    pub(crate) fn is_laid_out(&self, id: WindowId) -> bool {
        let layout = self.windows.get(&id).and_then(|window| self.layout(window.workspace));
        layout.is_some_and(|layout| !is_free(layout)) && self.is_tiled(id)
    }

    pub(crate) fn has_leaf(&self, id: WindowId) -> bool {
        let arrangement = self.windows.get(&id).and_then(|window| self.arrangement(window.workspace));
        !self.is_held(id) && arrangement.is_some_and(|arrangement| arrangement.contains(id))
    }

    /// The windows that are snapped together with one.
    pub(crate) fn group(&self, id: WindowId) -> Vec<WindowId> {
        let arrangement = self.windows.get(&id).and_then(|window| self.arrangement(window.workspace));
        let Some(Arrangement::Free { groups }) = arrangement else { return Vec::new() };
        groups.iter().find(|group| group.contains(id)).map(Node::windows).unwrap_or_default()
    }

    /// What a window covers because of what it is.
    fn cover(&self, id: WindowId) -> Option<Rect> {
        let window = self.windows.get(&id).filter(|window| window.state.fullscreen || window.state.maximized)?;
        let output = self.output_under(window.workspace).filter(|_| !self.is_held(id))?;
        Some(if window.state.fullscreen { output.rect } else { output.work_area() })
    }

    /// Where a window is because of what it is, or none when it is where the user put it.
    pub(crate) fn place_of(&self, id: WindowId) -> Option<Rect> {
        self.spot(id).map(|(rect, _)| rect).or_else(|| self.cover(id))
    }

    fn output_under(&self, on: WorkspaceId) -> Option<&Output> {
        self.screens.get(&self.output_of(on)).map(|screen| &screen.output)
    }

    fn area(&self, on: WorkspaceId) -> Rect {
        let gap = self.rules.tiling.outer_gap;
        let area = self.screens[&self.output_of(on)].output.work_area();
        area.inset(Insets { top: gap, right: gap, bottom: gap, left: gap })
    }

    /// The layout a workspace is to have by the user's choice and the settings.
    fn layout_for(&self, on: WorkspaceId, chosen: Option<&'static dyn Layout>) -> &'static dyn Layout {
        let (tiling, output) = (&self.rules.tiling, self.output_of(on));
        let place = match (self.rules.displays, self.rules.count.fixed()) {
            (_, None) => None,
            (Displays::Separate, Some(count)) => self.workspaces.iter().take(count).position(|w| w.id == on),
            (Displays::Primary, _) if output != self.primary() => None,
            _ => self.workspaces(output).position(|w| w.id == on),
        };
        let numbered = tiling.workspaces.iter().find(|(number, _)| Some(*number as usize) == place.map(|at| at + 1));
        // Windows that wait for an output have the layout of the one they were on.
        let output = if output == OutputId::UNSEEN { self.unseen } else { output };
        let display = tiling.displays.iter().find(|(id, _)| *id == output);
        chosen.or(numbered.map(|(_, layout)| *layout)).or(display.map(|(_, l)| *l)).unwrap_or(tiling.layout)
    }

    /// What there is to know of a workspace. With the number of a question it is for its layout.
    fn field<'a>(&'a self, on: WorkspaceId, laid: &'a Laid, question: Option<u32>, along: &[Luggage]) -> Field<'a> {
        let free = is_free(laid.layout);
        let here = |id: &WindowId| self.windows.get(id).is_some_and(|window| window.workspace == on);
        let highest = |id: &WindowId| here(id) && self.is_shown(*id) && self.cover(*id).is_some();
        let covering = self.raised.iter().rposition(highest).unwrap_or(0);
        let front: BTreeMap<_, _> = self.raised.iter().enumerate().skip(covering).map(|(at, id)| (*id, at)).collect();
        let occupant = |id: &WindowId| {
            let window = self.windows.get(id)?;
            let shown = self.is_shown(*id);
            let occupant = Occupant {
                min_size: window.min_size,
                opened: window.opened,
                away: !shown || !free && self.floats(*id),
                cover: self.cover(*id),
                front: front.get(id).copied().filter(|_| shown),
                tile: along.iter().find(|luggage| luggage.window == *id).and_then(|luggage| luggage.tile),
            };
            Some((*id, occupant))
        };
        let windows = laid.order.iter().filter_map(occupant).collect();
        let (tiling, order, area) = (&self.rules.tiling, &laid.order, self.area(on));
        Field { workspace: on, question, area, tiling, order, beside: None, windows }
    }

    /// The window used last among some.
    fn used_among(&self, counts: impl Fn(&WindowId) -> bool) -> Option<WindowId> {
        self.history.iter().rev().copied().find(counts)
    }

    /// The window used last of those that are in a column or belong to one as a dialog, and the one in the column.
    fn used_in(&self, strip: &Scroll) -> Option<(WindowId, WindowId)> {
        let column = |id: &WindowId| self.lineage(*id).map(|window| window.id).find(|id| strip.column(*id).is_some());
        self.history.iter().rev().find_map(|id| Some((*id, column(id)?)))
    }

    /// Asks the layout, and takes from its answer what can be used.
    fn tell(&self, on: WorkspaceId, laid: &mut Laid, event: Event, beside: Option<WindowId>, along: &[Luggage]) {
        laid.question = laid.question.wrapping_add(1);
        let question = (!self.imagined).then_some(laid.question);
        let field = Field { beside, ..self.field(on, laid, question, along) };
        let mut next = laid.layout.next(&laid.now.arrangement, &event, &field);
        next.keep(&mut |id| field.windows.contains_key(&id));
        if let (Arrangement::Strip(columns), Event::Opened(id) | Event::Put(id, _)) = (&mut next, event) {
            let width = along.iter().find(|luggage| luggage.window == id).and_then(|luggage| luggage.width);
            let own = columns.iter_mut().find(|column| column.node == Node::Window(id));
            if let Some((column, width)) = own.zip(width) {
                (column.width, column.by_hand) = (width, true);
            }
        }
        laid.now.arrangement = next;
        laid.now.left_out.clear();
    }

    /// Brings the arrangements of the workspaces that a command touched in line with what windows, workspaces, outputs
    /// and settings are now.
    pub(crate) fn lay_out(&mut self, before: &Self) {
        let touched = self.touched(before);
        let gone: Vec<_> = self.laid.keys().copied().filter(|on| self.workspaces.iter().all(|w| w.id != *on)).collect();
        let elsewhere = |on: WorkspaceId, id: &WindowId| self.windows.get(id).is_some_and(|w| w.workspace != on);
        let along: Vec<_> = touched
            .iter()
            .chain(&gone)
            .filter_map(|on| Some((*on, self.laid.get(on)?)))
            .flat_map(|(on, laid)| {
                laid.order.iter().filter(move |id| elsewhere(on, id)).map(move |id| laid.luggage(*id))
            })
            .collect();
        for on in touched {
            let mut laid = self.laid.remove(&on).unwrap_or_default();
            self.lay(on, Arc::make_mut(&mut laid), &along, before);
            self.laid.insert(on, laid);
        }
        gone.iter().for_each(|on| drop(self.laid.remove(on)));
    }

    /// The workspaces that are to be laid out anew, since something is different that their arrangement depends on.
    fn touched(&self, before: &Self) -> BTreeSet<WorkspaceId> {
        let mut touched = BTreeSet::new();
        for on in self.workspaces.iter().map(|w| w.id) {
            let (Some(laid), Some(was)) = (self.laid.get(&on), before.laid.get(&on)) else {
                touched.insert(on);
                continue;
            };
            let used = laid.now.strip.as_ref().and_then(|strip| self.used_in(strip)).map(|(_, column)| column);
            let same = Arc::ptr_eq(laid, was)
                && self.rules == before.rules
                && self.output_under(on) == before.output_under(on)
                && laid.now.area == Some(self.area(on))
                && laid.wanted() == self.layout_for(on, laid.chosen)
                && laid.now.strip.as_ref().is_none_or(|_| used == laid.now.followed);
            if !same {
                touched.insert(on);
            }
        }
        let held = |desktop: &Self| desktop.held.as_ref().map(|held| held.window);
        let hands = [held(self), held(before)].into_iter().flatten().filter(|_| held(self) != held(before));
        let other = |id: &WindowId| before.windows.get(id).is_none_or(|was| !was.is_like(&self.windows[id]));
        let changed: Vec<_> = hands.chain(self.windows.keys().copied().filter(other)).collect();
        for id in changed {
            // What a window is, its dialogs are too.
            let family = self.windows.keys().copied().filter(|other| self.descends(*other, id));
            let on = |desktop: &Self, id| desktop.windows.get(&id).map(|window| window.workspace);
            touched.extend(family.flat_map(|id| [on(self, id), on(before, id)]).flatten());
        }
        let gone = before.windows.values().filter(|window| !self.windows.contains_key(&window.id));
        touched.extend(gone.map(|window| window.workspace));
        touched.retain(|on| self.workspaces.iter().any(|w| w.id == *on));
        touched
    }

    fn lay(&self, on: WorkspaceId, laid: &mut Laid, along: &[Luggage], before: &Self) {
        let wanted = self.layout_for(on, laid.chosen);
        laid.stand_in = laid.stand_in.filter(|(of, _)| *of == wanted);
        let layout = laid.stand_in.map_or(wanted, |(_, by)| by);
        let (changed, free) = (laid.layout != layout, is_free(layout));
        if changed {
            laid.change_to(layout);
        }

        let here = |id: &WindowId| self.windows.get(id).is_some_and(|window| window.workspace == on);
        laid.order.retain(here);
        let known = |id: &WindowId| laid.order.contains(id);
        let mut arrived: Vec<_> =
            along.iter().map(|luggage| luggage.window).filter(|id| here(id) && !known(id)).collect();
        let mut new = self.on(on);
        new.retain(|id| !known(id) && !arrived.contains(id));
        new.sort_by_key(|id| self.windows[id].opened);
        arrived.extend(new);
        let used = self.used_among(|id| known(id) && laid.now.arrangement.contains(*id));
        let used = used.or_else(|| self.used_among(known)).and_then(|id| laid.order.iter().position(|w| *w == id));
        let at = used.map_or(laid.order.len(), |at| at + 1);
        laid.order.splice(at..at, arrived.iter().copied());

        for id in laid.now.arrangement.windows().into_iter().filter(|id| !here(id)) {
            // What happened while an arrangement was put away is no news to its layout.
            if !changed {
                self.tell(on, laid, Event::Closed(id), None, along);
            }
            laid.now.arrangement.remove(id);
        }
        let there: BTreeSet<_> = laid.now.arrangement.windows().into_iter().collect();
        if changed && among(&laid.now.order, &there) != among(&laid.order, &there) {
            laid.now.arrangement.refill(&laid.order);
        }
        let area = self.area(on);
        if let Some(was) = laid.now.area.replace(area).filter(|was| *was != area && !there.is_empty()) {
            self.tell(on, laid, Event::Area { was }, None, along);
        }
        let limits = |desktop: &Self, id: &WindowId| desktop.windows.get(id).map(|w| (w.min_size, w.max_size));
        let other = |id: &&WindowId| limits(before, id).is_some_and(|was| Some(was) != limits(self, id));
        for id in there.iter().filter(other) {
            self.tell(on, laid, Event::Limits(*id), None, along);
        }

        // Among free windows only one that was a tile where it comes from has a place here.
        let tiled = |id: &WindowId| along.iter().any(|luggage| luggage.window == *id && luggage.tile.is_some());
        let belongs = |id: &WindowId| if free { arrived.contains(id) && tiled(id) } else { !self.floats(*id) };
        let left_out = std::mem::take(&mut laid.now.left_out);
        for id in laid.order.clone() {
            if !belongs(&id) || left_out.contains(&id) || laid.now.arrangement.contains(id) {
                continue;
            }
            let beside = laid.before(id);
            self.tell(on, laid, Event::Opened(id), beside, along);
            if !free && arrived.contains(&id) {
                laid.reorder(id);
            }
        }
        self.leave_out(laid);
        self.resolve(on, laid);
    }

    /// Notes the windows that the layout does not want.
    fn leave_out(&self, laid: &mut Laid) {
        let left_out = |id: &WindowId| !self.floats(*id) && !laid.now.arrangement.contains(*id);
        laid.now.left_out = laid.order.iter().copied().filter(left_out).collect();
    }

    /// Finds the places of the windows, and where the strip is.
    fn resolve(&self, on: WorkspaceId, laid: &mut Laid) {
        let field = self.field(on, laid, None, &[]);
        let (area, resolved) = (field.area, field.resolve(&laid.now.arrangement));
        laid.places = resolved.places;
        laid.now.strip = resolved.strip;
        let (moved, arrangement) = (laid.moved.take(), &laid.now.arrangement);
        let Some(strip) = &mut laid.now.strip else { return };
        let used = self.used_in(strip).map(|(_, column)| column);
        // The use of a column that is away only for a while is no place that the user gave the strip.
        let waits = |id: WindowId| arrangement.contains(id) && strip.column(id).is_none();
        let goes = used != laid.now.followed && !laid.now.followed.is_some_and(waits);
        let rest = laid.now.rest.take();
        let there = rest.as_ref().map(|rest| rest.by.window).filter(|id| arrangement.contains(*id));
        // A column that comes back goes where it was.
        let centre = goes && moved.is_none() && self.rules.tiling.follow == Follow::Centre;
        let centre = used.filter(|id| centre && there != Some(*id)).map(|window| Anchor { window, at: At::Middle });

        let view = moved.or(centre).and_then(|by| by.view(strip, area.width));
        let mut view = view.or_else(|| self.view(rest.as_ref()?, strip, area.width)).unwrap_or(0.);
        if let Some(column) = used.and_then(|id| strip.column(id)) {
            view = view.max(column.whole.0).min(column.whole.1);
        }
        view = view.max(strip.stops[0]).min(strip.stops[strip.stops.len() - 1]);
        strip.view = view;
        laid.now.rest = match used {
            Some(window) if moved.is_some() || goes || there.is_none() => {
                let columns = strip.columns.iter();
                let lefts: Vec<_> =
                    columns.flat_map(|column| column.windows.iter().map(|id| (*id, column.x - view))).collect();
                let left = lefts.iter().find(|(id, _)| *id == window).map_or(0., |(_, left)| *left);
                Some(Rest { by: centre.unwrap_or(Anchor { window, at: At::Left(left) }), lefts })
            }
            _ => rest,
        };
        laid.now.followed = used;
    }

    /// Where a strip is to be. While the column it goes by is away it goes by another one, which was used last.
    fn view(&self, rest: &Rest, strip: &Scroll, width: f64) -> Option<f64> {
        let left = |id: &WindowId| rest.lefts.iter().find(|(other, _)| other == id).map(|(_, left)| *left);
        rest.by.view(strip, width).or_else(|| {
            let id = self.used_among(|id| left(id).is_some() && strip.column(*id).is_some())?;
            Some(strip.column(id)?.x - left(&id)?)
        })
    }

    pub(crate) fn choose_layout(&mut self, on: WorkspaceId, layout: Option<&'static dyn Layout>) {
        if let Some(laid) = self.laid.get_mut(&on).filter(|laid| laid.chosen != layout) {
            Arc::make_mut(laid).chosen = layout;
        }
    }

    /// Lets another layout go on with the arrangement that is there.
    pub(crate) fn take_over(&mut self, on: WorkspaceId, layout: &'static dyn Layout) {
        let Some(wanted) = self.laid.get(&on).map(|laid| self.layout_for(on, laid.chosen)) else { return };
        let Some(laid) = self.laid.get_mut(&on).map(Arc::make_mut) else { return };
        // Free windows and an arrangement have nothing to hand on to each other.
        if is_free(laid.layout) != is_free(layout) || is_free(wanted) != is_free(layout) {
            return;
        }
        laid.stand_in = (wanted != layout).then_some((wanted, layout));
        laid.kept.retain(|(other, _)| *other != layout);
        laid.layout = layout;
        laid.question = laid.question.wrapping_add(1);
    }

    /// Takes the answer of a layout that was asked before, if nothing else happened since.
    pub(crate) fn answer(&mut self, on: WorkspaceId, question: u32, arrangement: Arrangement, focus: Option<WindowId>) {
        let Some(laid) = self.laid.get(&on).filter(|laid| laid.question == question && !is_free(laid.layout)) else {
            return;
        };
        let mut laid = Laid::clone(laid);
        laid.question = question.wrapping_add(1);
        laid.now.arrangement = arrangement;
        laid.now.arrangement.keep(&mut |id| laid.order.contains(&id));
        self.leave_out(&mut laid);
        self.laid.insert(on, Arc::new(laid));
        // An answer that comes while the user is somewhere else does not take the focus from there.
        let there = |id: &WindowId| self.windows.get(id).is_some_and(|w| w.workspace == on && w.listed);
        if let Some(id) = focus.filter(|id| there(id) && self.is_visible(*id) && self.focus.is_none_or(|id| there(&id)))
        {
            self.activate(id);
        }
    }

    pub(crate) fn hold(&mut self, id: Option<WindowId>) {
        if let Some(held) = self.held.take() {
            self.move_to(held.window, held.rect);
            let Some(window) = self.windows.get_mut(&held.window) else { return };
            window.state.maximized |= held.maximized;
            window.state.fullscreen |= held.fullscreen;
        }
        if let Some(window) = id.and_then(|id| self.windows.get_mut(&id)) {
            window.rect = window.restore.take().unwrap_or(window.rect);
            let (maximized, fullscreen) = (window.state.maximized, window.state.fullscreen);
            (window.state.maximized, window.state.fullscreen) = (false, false);
            self.held = Some(Held { window: window.id, rect: window.rect, maximized, fullscreen });
        }
    }

    pub(crate) fn put(&mut self, id: WindowId, on: WorkspaceId, spot: Spot) {
        let Some(free) = self.layout(on).map(is_free) else { return };
        let Some((from, laid)) = self.windows.get(&id).and_then(|w| Some((w.workspace, self.laid.get(&w.workspace)?)))
        else {
            return;
        };
        let mut luggage = laid.luggage(id);
        // One that lay over the others only because there is no room did not choose to.
        let waits = !free && from == on && !self.floats(id) && !laid.places.contains_key(&id);
        let held = self.held.take_if(|held| held.window == id);
        if let Some(held) = held.filter(|_| spot != Spot::Own) {
            self.move_to(id, held.rect);
        }
        if let Some(window) = self.windows.get_mut(&id) {
            (window.state.maximized, window.state.fullscreen) = (false, false);
            // It lies where it was put, and not where it lay to its parent.
            window.over = window.over.filter(|_| spot != Spot::Own);
        }
        if from != on || free && !matches!(spot, Spot::At(_)) {
            self.leave(id, from);
        }
        if from != on {
            // It is in the order of one workspace only, wherever it ends up.
            self.laid.entry(from).and_modify(|laid| Arc::make_mut(laid).order.retain(|other| *other != id));
            self.move_family(id, on);
        }
        match spot {
            Spot::Own if !free && !waits && !self.floats(id) => self.set_floats(id, true),
            Spot::Edge(tile) if free => {
                luggage.tile = Some((tile, Size::new(0.5, 0.5)));
                self.arrange(on, Event::Opened(id), luggage);
            }
            Spot::Own | Spot::Edge(_) => {}
            Spot::At(place) => {
                if !free && self.floats(id) {
                    self.set_floats(id, false);
                }
                if free || !self.floats(id) {
                    self.arrange(on, Event::Put(id, place), luggage);
                }
            }
        }
    }

    fn set_floats(&mut self, id: WindowId, floats: bool) {
        self.windows.entry(id).and_modify(|window| window.floats = Some(floats));
    }

    /// Takes a window out of the arrangement it is in, so that it can get another place.
    fn leave(&mut self, id: WindowId, on: WorkspaceId) {
        if self.arrangement(on).is_some_and(|arrangement| arrangement.contains(id))
            && let Some(mut laid) = self.laid.remove(&on)
        {
            let inner = Arc::make_mut(&mut laid);
            self.tell(on, inner, Event::Closed(id), None, &[]);
            inner.now.arrangement.remove(id);
            self.laid.insert(on, laid);
        }
    }

    pub(crate) fn ask(&mut self, id: WindowId, ask: Ask) {
        let on = self.windows.get(&id).filter(|_| self.is_laid_out(id)).map(|window| window.workspace);
        if let Some(on) = on {
            self.arrange(on, Event::Asked(id, ask), Luggage { window: id, width: None, tile: None });
        }
    }

    /// Tells a layout what the user did with a window. Only this changes the order of windows that are there already.
    fn arrange(&mut self, on: WorkspaceId, event: Event, luggage: Luggage) {
        let Some(mut shared) = self.laid.remove(&on) else { return };
        let (laid, id) = (Arc::make_mut(&mut shared), luggage.window);
        if !laid.order.contains(&id) {
            laid.order.push(id);
        }
        let was = laid.now.arrangement.windows();
        let beside = laid.before(id);
        self.tell(on, laid, event, beside, &[luggage]);
        let is = laid.now.arrangement.windows();
        let changed: Vec<_> = was.iter().zip(&is).filter(|(was, is)| was != is).collect();
        match changed[..] {
            // Being snapped somewhere says nothing about the order.
            _ if matches!(event, Event::Opened(_)) => {}
            [(a, b), (c, d)] if was.len() == is.len() && (a, b) == (d, c) => {
                let place = |id| laid.order.iter().position(|other| other == id);
                if let (Some(a), Some(b)) = (place(a), place(b)) {
                    laid.order.swap(a, b);
                }
            }
            [] if was.len() == is.len() => {}
            _ => laid.reorder(id),
        }
        self.laid.insert(on, shared);
    }

    pub(crate) fn pull(&mut self, id: WindowId, sides: Edges, to: Point) {
        let Some((rect, _)) = self.spot(id) else { return };
        let Some(on) = self.windows.get(&id).map(|window| window.workspace) else { return };
        let Some(mut shared) = self.laid.remove(&on) else { return };
        let to = Point::new(to.x.round(), to.y.round());
        let mut arrangement = shared.now.arrangement.clone();
        let field = self.field(on, &shared, None, &[]);
        for side in chosen(sides) {
            let by = match side {
                Side::Left => to.x - rect.x,
                Side::Right => to.x - rect.x - rect.width,
                Side::Top => to.y - rect.y,
                Side::Bottom => to.y - rect.y - rect.height,
            };
            field.pull(&mut arrangement, id, side, by);
        }
        // The other side of a column stays where it is.
        let moved = shared.now.strip.as_ref().and_then(|strip| {
            let (column, view) = (strip.column(id)?, strip.view);
            let at = if sides.left { At::Right(column.x + column.width - view) } else { At::Left(column.x - view) };
            Some(Anchor { window: id, at })
        });
        let laid = Arc::make_mut(&mut shared);
        (laid.now.arrangement, laid.moved) = (arrangement, moved);
        laid.question = laid.question.wrapping_add(1);
        self.laid.insert(on, shared);
    }

    pub(crate) fn scroll(&mut self, on: WorkspaceId, to: f64) {
        let Some(strip) = self.strip(on) else { return };
        let off = |stop: &f64| (stop - to).abs();
        let Some(view) = strip.stops.iter().copied().min_by(|a, b| off(a).total_cmp(&off(b))) else { return };
        let whole = |column: &Extent| column.whole.0 <= view && view <= column.whole.1;
        let Some((focus, column)) = self.used_in(strip) else { return };
        let at = strip.columns.iter().position(|other| other.windows.contains(&column)).unwrap_or(0);
        // Only a column with a window in lists can be the one in use.
        let there = strip.columns.iter().enumerate().filter(|(_, column)| whole(column));
        let there = there.filter_map(|(i, there)| Some((i, self.used_among(|id| there.windows.contains(id))?)));
        let Some((i, used)) = there.min_by_key(|(i, _)| i.abs_diff(at)) else { return };
        let Some(left) = strip.column(used).map(|column| column.x) else { return };
        if let Some(laid) = self.laid.get_mut(&on) {
            Arc::make_mut(laid).moved = Some(Anchor { window: used, at: At::Left(left - view) });
        }
        if i != at {
            self.use_after(used, focus);
        }
    }
}

fn chosen(sides: Edges) -> Vec<Side> {
    let all =
        [(sides.left, Side::Left), (sides.right, Side::Right), (sides.top, Side::Top), (sides.bottom, Side::Bottom)];
    all.into_iter().filter(|(on, _)| *on).map(|(_, side)| side).collect()
}
