//! How each workspace is laid out: which layout it has, the order of its windows, and that every window that belongs into
//! its arrangement is there, whatever happened to windows, workspaces and outputs.

mod memory;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    Arrangement, Ask, Axis, Column, Desktop, Displays, Edges, Event, Extent, Field, Follow, Free, Given, Insets,
    Layout, Level, Node, Occupant, Output, OutputId, Place, Point, Rect, Rules, Scroll, Side, Size, Spot, Step, Tile,
    Window, WindowId, WorkspaceId, tiles::nearest,
};

pub(crate) use memory::Written;

/// The windows of a workspace, laid out.
#[derive(Clone, Debug)]
pub(crate) struct Laid {
    /// What the user chose for this workspace, or to have it as its display, the last one at the end. Where the settings
    /// have a layout for its number, only what they do not say yet.
    chosen: Vec<Option<&'static dyn Layout>>,
    /// One that cannot answer, and who does in its place.
    stand_in: Option<(&'static dyn Layout, &'static dyn Layout)>,
    layout: &'static dyn Layout,
    /// All its windows. Belongs to the workspace and not to a layout.
    order: Vec<WindowId>,
    now: Shelf,
    /// What other layouts left behind here.
    kept: Vec<(&'static dyn Layout, Shelf)>,
    /// Where the windows with a leaf are on the desktop, in a strip with the view at its start.
    pub(crate) places: BTreeMap<WindowId, (Rect, Edges)>,
    /// Goes up with each question, and with all that happens without one ([`Laid::knows`]). An answer to an older one
    /// comes too late.
    question: u32,
    /// Where the user moved the strip in this command.
    moved: Option<Anchor>,
    /// The arrangement before the layout was asked first in this command.
    saved: Option<Arrangement>,
}

/// An arrangement, and what it was made for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Shelf {
    arrangement: Arrangement,
    /// The workspace's order when it was put away.
    order: Vec<WindowId>,
    area: Option<Rect>,
    #[serde(skip)]
    strip: Option<Scroll>,
    /// Where the user has the strip. The view follows from it, and is another one while there is not enough room or its
    /// column is away.
    rest: Option<Rest>,
    /// Windows the layout gave no leaf. They float, and it is asked again after an event that is not about a
    /// new window.
    left_out: Vec<WindowId>,
    /// The window with a place that was in use last.
    followed: Option<WindowId>,
    /// The windows with a leaf as the layout was told of them last.
    #[serde(skip)]
    told: BTreeMap<WindowId, Told>,
}

/// What a layout is told of a window when it changes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Told {
    min_size: Size,
    max_size: Option<Size>,
    away: bool,
}

/// A place of a strip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Rest {
    by: Anchor,
    /// How far from the left edge of the area each window's column was then.
    lefts: Vec<(WindowId, f64)>,
}

/// A place of a strip, by one of its columns.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Anchor {
    window: WindowId,
    at: At,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum At {
    /// So far from the left edge of the area to the column's left edge.
    Left(f64),
    /// The same to its right edge.
    Right(f64),
    Middle,
}

/// A border that the user pulls.
#[derive(Clone, Debug)]
pub(crate) struct Pulling {
    window: WindowId,
    sides: Edges,
    on: WorkspaceId,
    /// What it was when the pull began. Each step is worked out from this one, so that the same place of the pointer gives
    /// the same sizes.
    began: Arc<Arrangement>,
    /// What the last step made of it. When something else changed that, the pull goes on from there.
    made: Arrangement,
    /// In a strip the edge of the column that is not pulled. It stays where it is, also where the strip could not rest.
    at: Option<Anchor>,
}

/// A window in the user's hand, and what it goes back to.
#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub(crate) window: WindowId,
    pub(crate) rect: Rect,
    /// [`Window::given`](crate::Window::given).
    pub(crate) given: Option<Given>,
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
            chosen: Vec::new(),
            stand_in: None,
            layout: &Free,
            order: Vec::new(),
            now: Shelf::default(),
            kept: Vec::new(),
            places: BTreeMap::new(),
            question: 0,
            moved: None,
            saved: None,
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
        self.saved = None;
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

    /// Brings the windows with a leaf in the order in which they are read, in the places that they have in it together.
    fn follow(&mut self) {
        let read = self.now.arrangement.windows();
        let there: BTreeSet<_> = read.iter().copied().collect();
        let places = self.order.iter_mut().filter(|id| there.contains(id));
        places.zip(read).for_each(|(place, id)| *place = id);
    }

    /// The nearest window before one in the order that has a leaf, or the first that has one.
    fn before(&self, id: WindowId) -> Option<WindowId> {
        let at = self.order.iter().position(|other| *other == id).unwrap_or(0);
        let mut before = self.order[..at].iter().rev();
        let arrangement = &self.now.arrangement;
        before.find(|other| arrangement.contains(**other)).copied().or_else(|| arrangement.windows().first().copied())
    }

    /// Whether the user chose the layout for this workspace.
    pub(crate) fn is_chosen(&self) -> bool {
        !self.chosen.is_empty()
    }

    /// Each layout is to be asked again for the windows that it gave no leaf, also those that are put away.
    pub(crate) fn ask_again(&mut self) {
        let kept = self.kept.iter_mut().map(|(_, shelf)| shelf);
        kept.chain([&mut self.now]).for_each(|shelf| shelf.left_out.clear());
    }

    /// Makes a window one that was never here.
    pub(crate) fn take_out(&mut self, id: WindowId) {
        self.order.retain(|other| *other != id);
        self.now.arrangement.remove(id);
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

    /// Whether an answer to a question about the other one is one about this: the layout, its arrangement, and the windows
    /// with their limits and the one in use are the same.
    fn knows(&self, was: &Self) -> bool {
        let (is, was, same) = (&self.now, &was.now, self.layout == was.layout);
        same && is.arrangement == was.arrangement && is.told == was.told && is.followed == was.followed
    }

    /// Where a window is, with the strip where it is.
    pub(crate) fn place(&self, id: WindowId) -> Option<(Rect, Edges)> {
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
    /// Whether windows on a workspace stay where they are put.
    pub fn is_free(&self, workspace: WorkspaceId) -> bool {
        self.layout(workspace).is_some_and(is_free)
    }

    /// The layout a workspace has.
    pub fn layout(&self, workspace: WorkspaceId) -> Option<&'static dyn Layout> {
        self.laid.get(&workspace).map(|laid| laid.layout)
    }

    /// The layout that is for this workspace alone, by a choice with [`Command::SetLayout`] or by its number in the
    /// settings. Without one it has that of its display.
    pub fn own_layout(&self, workspace: WorkspaceId) -> Option<&'static dyn Layout> {
        self.own_with(workspace, &self.laid.get(&workspace)?.chosen)
    }

    fn own_with(&self, on: WorkspaceId, chosen: &[Option<&'static dyn Layout>]) -> Option<&'static dyn Layout> {
        chosen.last().copied().unwrap_or_else(|| self.rules.tiling.of_number(self.number(on)?))
    }

    /// The number a workspace has in the settings. Only with a fixed count it has one that stays.
    pub fn number(&self, workspace: WorkspaceId) -> Option<u32> {
        let output = self.output_of(workspace);
        let place = match (self.rules.displays, self.rules.count.fixed()?) {
            (Displays::Separate, count) => self.workspaces.iter().take(count).position(|w| w.id == workspace),
            (Displays::Primary, _) if output != self.primary() => None,
            _ => self.workspaces(output).position(|w| w.id == workspace),
        };
        place.map(|at| at as u32 + 1)
    }

    /// The revision an asynchronous answer must name in [`Command::Arrange`](crate::Command::Arrange).
    pub fn layout_question(&self, workspace: WorkspaceId) -> Option<u32> {
        self.laid.get(&workspace).map(|laid| laid.question)
    }

    /// Whether a proposed layout leaves room for every tile that has room now.
    pub fn keeps_tiles(&self, workspace: WorkspaceId, arrangement: &Arrangement) -> bool {
        let Some(laid) = self.laid.get(&workspace) else { return false };
        let field = self.field(workspace, laid, self.occupants(workspace, laid, &[]));
        let next = field.resolve(arrangement);
        laid.places.keys().all(|id| next.places.contains_key(id))
    }

    /// How the windows of a workspace share it. One that is waited for has its leaf too.
    pub fn arrangement(&self, workspace: WorkspaceId) -> Option<&Arrangement> {
        self.laid.get(&workspace).map(|laid| &laid.now.arrangement)
    }

    /// The columns of a workspace that is a strip and has one to show.
    pub fn strip(&self, workspace: WorkspaceId) -> Option<&Scroll> {
        self.laid.get(&workspace)?.now.strip.as_ref()
    }

    /// The windows of a workspace in the order that every layout goes by, with those that float or are minimized,
    /// and those that are waited for.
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

    /// The half or the quarter a window has among free windows, by where it lies. None while it is somewhere else: in the
    /// hand, maximized, fullscreen, or without room.
    pub fn tile(&self, id: WindowId) -> Option<Tile> {
        let laid = self.laid.get(&self.windows.get(&id)?.workspace)?;
        let there = laid.places.contains_key(&id) && !self.is_held(id) && self.cover(id).is_none();
        laid.tile(id).filter(|_| there).map(|(tile, _)| tile)
    }

    /// The open room next to a snapped window in its group, and its place. None while another group has a window there.
    pub fn room_beside(&self, id: WindowId) -> Option<(Tile, Rect)> {
        self.tile(id)?;
        let on = self.windows.get(&id)?.workspace;
        let Arrangement::Free { groups } = self.arrangement(on)? else { return None };
        let whole = Rect::new(0., 0., 1., 1.);
        let room = groups.iter().find(|group| group.contains(id))?.room_beside(id, whole)?;
        let area = self.output_under(on)?.work_area();
        let [left, right] = [room.x, room.x + room.width].map(|x| (area.x + x * area.width).round());
        let [top, bottom] = [room.y, room.y + room.height].map(|y| (area.y + y * area.height).round());
        let rect = Rect::new(left, top, right - left, bottom - top);
        let is_taken = |window: &Window| {
            let (across, down) = (window.rect.center().x, window.rect.center().y);
            window.workspace == on && self.tile(window.id).is_some() && rect.contains(Point::new(across, down))
        };
        (!self.windows.values().any(is_taken)).then(|| (Tile::nearest(room, whole), rect))
    }

    /// The tile that the focus or a window goes to in a direction: the nearest one that shares a part of that side, and
    /// among several the one used last. From a window that floats it is the nearest one from its middle, or the one under
    /// that. None at the end of a tree or a strip, and among free windows.
    pub fn toward(&self, id: WindowId, side: Side) -> Option<WindowId> {
        let window = self.windows.get(&id)?;
        let laid = self.laid.get(&window.workspace).filter(|laid| !is_free(laid.layout))?;
        let field = self.field(window.workspace, laid, self.occupants(window.workspace, laid, &[]));
        let mut tiles = field.tiles(&laid.now.arrangement);
        let used = |id| self.history.iter().position(|other| *other == id);
        if self.is_tiled(id)
            && let Some(from) = tiles.get(&id)
        {
            return nearest(&tiles, *from, side, used);
        }
        let view = laid.now.strip.as_ref().map_or(0., |strip| strip.view);
        tiles.remove(&id);
        tiles.values_mut().for_each(|rect| rect.x -= view);
        let middle = window.rect.center();
        // Every point is in a tile or beside one, also when it lies on a border.
        let from = Rect::new(middle.x - 0.5, middle.y - 0.5, 1., 1.);
        let under = || tiles.iter().find(|(_, rect)| rect.contains(middle)).map(|(id, _)| *id);
        nearest(&tiles, from, side, used).or_else(under)
    }

    /// What [`Ask::Move`] would do with a window.
    pub fn step(&self, id: WindowId, side: Side) -> Step {
        let arranged = |desktop: &Self| Some(desktop.arrangement(desktop.windows.get(&id)?.workspace)?.clone());
        let Some(was) = arranged(self).filter(|_| self.is_laid_out(id)) else { return Step::End };
        let mut next = self.clone();
        next.imagined = true;
        next.ask(id, Ask::Move(side));
        let shares = |column: &Extent| side.axis() == Axis::Horizontal && column.windows.len() > 1;
        let out = self.windows.get(&id).and_then(|window| self.strip(window.workspace)?.column(id)).is_some_and(shares);
        match (arranged(&next).is_some_and(|next| next != was), self.toward(id, side)) {
            (true, Some(other)) if !out => Step::To(other),
            (true, _) => Step::Out,
            (false, None) if !out => Step::End,
            (false, _) => Step::Refused,
        }
    }

    /// The windows that change their size when these sides of a window are pulled ([`Command::Pull`](crate::Command::Pull)),
    /// or none when there is no border.
    pub fn pulled(&self, id: WindowId, sides: Edges) -> Vec<WindowId> {
        let Some((on, laid)) = self.windows.get(&id).and_then(|w| Some((w.workspace, self.laid.get(&w.workspace)?)))
        else {
            return Vec::new();
        };
        let field = self.field(on, laid, self.occupants(on, laid, &[]));
        let sides = chosen(sides).into_iter().flat_map(|side| field.pulled(&laid.now.arrangement, id, side));
        let mut windows: Vec<_> = sides.collect();
        windows.sort();
        windows.dedup();
        windows
    }

    /// Whether a window is in the user's hand. It is seen on whatever workspace they go to.
    pub fn is_held(&self, id: WindowId) -> bool {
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

    /// Whether a layout gave a window its place, and not the user or a state of the window among free ones.
    pub fn is_laid_out(&self, id: WindowId) -> bool {
        let layout = self.windows.get(&id).and_then(|window| self.layout(window.workspace));
        layout.is_some_and(|layout| !is_free(layout)) && self.is_tiled(id)
    }

    pub(crate) fn has_leaf(&self, id: WindowId) -> bool {
        let arrangement = self.windows.get(&id).and_then(|window| self.arrangement(window.workspace));
        !self.is_held(id) && arrangement.is_some_and(|arrangement| arrangement.contains(id))
    }

    /// The windows that are snapped together with one.
    pub fn group(&self, id: WindowId) -> Vec<WindowId> {
        let arrangement = self.windows.get(&id).and_then(|window| self.arrangement(window.workspace));
        let Some(Arrangement::Free { groups }) = arrangement else { return Vec::new() };
        let mut group = groups.iter().find(|group| group.contains(id)).map(Node::windows).unwrap_or_default();
        group.retain(|id| self.is_there(*id));
        group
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
    fn layout_for(&self, on: WorkspaceId, chosen: &[Option<&'static dyn Layout>]) -> &'static dyn Layout {
        let (tiling, output) = (&self.rules.tiling, self.output_of(on));
        // Windows that wait for an output have the layout of the one they were on.
        let output = if output == OutputId::UNSEEN { self.unseen } else { output };
        let display = tiling.displays.iter().find(|(id, _)| *id == output);
        self.own_with(on, chosen).or(display.map(|(_, layout)| *layout)).unwrap_or(tiling.layout)
    }

    /// What there is to know of a workspace.
    fn field<'a>(&'a self, on: WorkspaceId, laid: &'a Laid, windows: BTreeMap<WindowId, Occupant>) -> Field<'a> {
        let (tiling, order, area) = (&self.rules.tiling, &laid.order, self.area(on));
        Field { workspace: on, question: None, area, tiling, order, beside: None, windows }
    }

    /// What there is to know of the windows of a workspace. Nothing of it depends on the arrangement.
    fn occupants(&self, on: WorkspaceId, laid: &Laid, along: &[Luggage]) -> BTreeMap<WindowId, Occupant> {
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
                used: None,
                tile: along.iter().find(|luggage| luggage.window == *id).and_then(|luggage| luggage.tile),
            };
            Some((*id, occupant))
        };
        let mut occupants: BTreeMap<_, _> = laid.order.iter().filter_map(occupant).collect();
        for (at, id) in self.history.iter().enumerate() {
            occupants.entry(*id).and_modify(|occupant| occupant.used = Some(at));
        }
        occupants
    }

    /// The window used last among some.
    fn used_among(&self, counts: impl Fn(&WindowId) -> bool) -> Option<WindowId> {
        self.history.iter().rev().copied().find(counts)
    }

    /// The window used last of those to be seen that have a place or belong to one that has as a dialog, and the one with
    /// the place.
    fn used_in(&self, on: WorkspaceId, laid: &Laid) -> Option<(WindowId, WindowId)> {
        let placed = |id: &WindowId| self.lineage(*id).map(|window| window.id).find(|id| laid.places.contains_key(id));
        // A dialog that is on every workspace can be on another one than its window.
        let here = |id: &&WindowId| self.windows.get(id).is_some_and(|w| w.workspace == on) && self.is_shown(**id);
        self.history.iter().rev().filter(here).find_map(|id| Some((*id, placed(id)?)))
    }

    /// Asks the layout, and takes from its answer what can be used.
    fn tell(
        &self,
        on: WorkspaceId,
        laid: &mut Laid,
        event: Event,
        beside: Option<WindowId>,
        along: &[Luggage],
        windows: &mut BTreeMap<WindowId, Occupant>,
    ) {
        laid.question = laid.question.wrapping_add(1);
        let question = (!self.imagined).then_some(laid.question);
        let last = std::mem::take(&mut laid.now.arrangement);
        laid.saved.get_or_insert_with(|| last.clone());
        let field = Field { beside, question, ..self.field(on, laid, std::mem::take(windows)) };
        let mut next = laid.layout.next(last, &event, &field);
        if matches!(next, Arrangement::Free { .. })
            && !is_free(laid.layout)
            && let Some(saved) = &laid.saved
        {
            next = saved.clone();
        }
        next.keep(&mut |id| field.windows.contains_key(&id));
        *windows = field.windows;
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
        // An arrangement that is back has windows that were elsewhere already.
        let was = |on: WorkspaceId, id: &WindowId| before.windows.get(id).is_some_and(|w| w.workspace == on);
        let elsewhere = |on: WorkspaceId, id: &WindowId| {
            was(on, id) && self.windows.get(id).is_some_and(|window| window.workspace != on)
        };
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
            let used = || self.used_in(on, laid).map(|(_, placed)| placed);
            let same = Arc::ptr_eq(laid, was)
                && self.rules == before.rules
                && self.output_under(on) == before.output_under(on)
                && laid.now.area == Some(self.area(on))
                && laid.wanted() == self.layout_for(on, &laid.chosen)
                && (is_free(laid.layout) || used() == laid.now.followed);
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
        // A strip goes back to where it can rest.
        let pulled = |desktop: &Self| desktop.pulling.as_ref().map(|pulling| pulling.on);
        touched.extend(pulled(before).filter(|_| pulled(self) != pulled(before)));
        let pressed = [before.pressing, self.pressing].into_iter().flatten();
        let pressed = pressed.filter(|_| self.pressing != before.pressing);
        touched.extend(pressed.filter_map(|at| before.windows.get(&at.window)).map(|window| window.workspace));
        touched.retain(|on| self.workspaces.iter().any(|w| w.id == *on));
        touched
    }

    fn lay(&self, on: WorkspaceId, laid: &mut Laid, along: &[Luggage], before: &Self) {
        let wanted = self.layout_for(on, &laid.chosen);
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
        let placed = |id: &WindowId| {
            let mut lineage = self.lineage(*id).map(|window| window.id);
            lineage.find(|id| known(id) && laid.now.arrangement.contains(*id))
        };
        let used = self.history.iter().rev().find_map(placed);
        let used = used.or_else(|| self.used_among(known)).and_then(|id| laid.order.iter().position(|w| *w == id));
        let at = used.map_or(laid.order.len(), |at| at + 1);
        laid.order.splice(at..at, arrived.iter().copied());
        let mut windows = self.occupants(on, laid, along);

        for id in laid.now.arrangement.windows().into_iter().filter(|id| !here(id)) {
            // What happened while an arrangement was put away is no news to its layout.
            if !changed {
                self.tell(on, laid, Event::Closed(id), None, along, &mut windows);
            }
            laid.now.arrangement.remove(id);
        }
        let there: BTreeSet<_> = laid.now.arrangement.windows().into_iter().collect();
        if changed && among(&laid.now.order, &there) != among(&laid.order, &there) {
            laid.now.arrangement.refill(&laid.order);
        }
        let area = self.area(on);
        if let Some(was) = laid.now.area.replace(area).filter(|was| *was != area && !there.is_empty()) {
            self.tell(on, laid, Event::Area { was }, None, along, &mut windows);
        }
        for (id, was) in std::mem::take(&mut laid.now.told) {
            let Some(is) = self.told(id, &windows).filter(|_| there.contains(&id)) else { continue };
            let other = (is.min_size, is.max_size) != (was.min_size, was.max_size);
            if other || was.away && !is.away && !self.has_room(on, laid, id, &mut windows) {
                self.tell(on, laid, Event::Limits(id), None, along, &mut windows);
            }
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
            self.tell(on, laid, Event::Opened(id), beside, along, &mut windows);
            if !free && arrived.contains(&id) {
                laid.reorder(id);
            }
        }
        if !self.rules.tiling.together {
            laid.now.arrangement.part();
        }
        laid.saved = None;
        self.leave_out(laid);
        let told = laid.now.arrangement.windows().into_iter();
        laid.now.told = told.filter_map(|id| Some((id, self.told(id, &windows)?))).collect();
        self.resolve(on, laid, windows, before);
        if before.laid.get(&on).is_some_and(|was| was.question == laid.question && !laid.knows(was)) {
            laid.question = laid.question.wrapping_add(1);
        }
    }

    fn has_room(&self, on: WorkspaceId, laid: &Laid, id: WindowId, windows: &mut BTreeMap<WindowId, Occupant>) -> bool {
        let field = self.field(on, laid, std::mem::take(windows));
        let has_room = field.place(&laid.now.arrangement, id).is_some();
        *windows = field.windows;
        has_room
    }

    fn told(&self, id: WindowId, windows: &BTreeMap<WindowId, Occupant>) -> Option<Told> {
        let (window, away) = (self.windows.get(&id)?, windows.get(&id)?.away);
        Some(Told { min_size: window.min_size, max_size: window.max_size, away })
    }

    /// Notes the windows that the layout does not want.
    fn leave_out(&self, laid: &mut Laid) {
        let left_out = |id: &WindowId| !self.floats(*id) && !laid.now.arrangement.contains(*id);
        laid.now.left_out = laid.order.iter().copied().filter(left_out).collect();
    }

    /// Finds the places of the windows, and where the strip is.
    fn resolve(&self, on: WorkspaceId, laid: &mut Laid, windows: BTreeMap<WindowId, Occupant>, before: &Self) {
        let field = self.field(on, laid, windows);
        let (area, resolved) = (field.area, field.resolve(&laid.now.arrangement));
        laid.places = resolved.places;
        laid.now.strip = resolved.strip;
        let used = self.used_in(on, laid).map(|(_, placed)| placed);
        let (moved, arrangement) = (laid.moved.take(), &laid.now.arrangement);
        // Until all are back it goes by where it was with all of them.
        let is_partial = laid.order.iter().any(|id| !self.is_there(*id) && arrangement.contains(*id));
        let Some(strip) = &mut laid.now.strip else {
            laid.now.followed = laid.now.followed.filter(|_| is_partial).or(used);
            return;
        };
        // While a column is pulled its other edge stays, and from there the strip goes to where it can rest.
        let pulled = |desktop: &Self| desktop.pulling.as_ref().filter(|pulling| pulling.on == on)?.at;
        let pulled = |desktop: &Self| pulled(desktop).filter(|at| strip.column(at.window).is_some());
        let stays = pulled(self);
        let moved = stays.or(moved).or_else(|| pulled(before));
        // Nothing runs away from a hand that is down on it. The strip goes there afterwards, as if it were used only then.
        let pressed = self.pressing.filter(|at| moved.is_none() && used == Some(at.window));
        if let Some(view) = pressed.and_then(|at| at.view(strip, area.width)) {
            strip.view = view;
            return;
        }
        // The use of a column that is away only for a while is no place that the user gave the strip.
        let waits = |id: WindowId| arrangement.contains(id) && strip.column(id).is_none();
        let goes = !is_partial && used != laid.now.followed && !laid.now.followed.is_some_and(waits);
        let rest = laid.now.rest.take();
        let there = rest.as_ref().map(|rest| rest.by.window).filter(|id| arrangement.contains(*id));
        // A column that comes back goes where it was.
        let centre = goes && moved.is_none() && self.rules.tiling.follow == Follow::Centre;
        let centre = used.filter(|id| centre && there != Some(*id)).map(|window| Anchor { window, at: At::Middle });

        let view = moved.or(centre).and_then(|by| by.view(strip, area.width));
        let mut view = view.or_else(|| self.view(rest.as_ref()?, used, strip, area.width)).unwrap_or(0.);
        if stays.is_none() {
            if let Some(column) = used.and_then(|id| strip.column(id)) {
                view = view.max(column.whole.0).min(column.whole.1);
            }
            view = view.max(strip.stops[0]).min(strip.stops[strip.stops.len() - 1]);
        }
        strip.view = view;
        // With no window in lists in the strip it is the one that was moved.
        laid.now.rest = match used.or(moved.map(|by| by.window)) {
            Some(window) if moved.is_some() || goes || there.is_none() && !is_partial => {
                let columns = strip.columns.iter();
                let lefts: Vec<_> =
                    columns.flat_map(|column| column.windows.iter().map(|id| (*id, column.x - view))).collect();
                let left = lefts.iter().find(|(id, _)| *id == window).map_or(0., |(_, left)| *left);
                Some(Rest { by: centre.unwrap_or(Anchor { window, at: At::Left(left) }), lefts })
            }
            _ => rest,
        };
        laid.now.followed = laid.now.followed.filter(|_| is_partial).or(used);
    }

    /// Where a strip is to be. While the column it goes by is away it goes by the one in use, or the one used last that was
    /// there with it.
    fn view(&self, rest: &Rest, used: Option<WindowId>, strip: &Scroll, width: f64) -> Option<f64> {
        let left = |id: &WindowId| rest.lefts.iter().find(|(other, _)| other == id).map(|(_, left)| *left);
        rest.by.view(strip, width).or_else(|| {
            let there = |id: &WindowId| left(id).is_some() && strip.column(*id).is_some();
            let id = used.filter(there).or_else(|| self.used_among(there))?;
            Some(strip.column(id)?.x - left(&id)?)
        })
    }

    pub(crate) fn choose_layout(&mut self, on: WorkspaceId, layout: Option<&'static dyn Layout>) {
        if self.own_layout(on) == layout {
            return;
        }
        let is_numbered = self.number(on).is_some();
        let Some(laid) = self.laid.get_mut(&on).map(Arc::make_mut) else { return };
        if is_numbered {
            laid.chosen.retain(|before| *before != layout);
            laid.chosen.push(layout);
        } else {
            laid.chosen = layout.map(Some).into_iter().collect();
        }
    }

    /// Takes other rules. What the settings say of a numbered workspace takes the place of a choice made before, unless
    /// they are only behind with that: then they say what they did, or an earlier choice.
    pub(crate) fn set_rules(&mut self, rules: Rules) {
        let said = |desktop: &Self, on| desktop.number(on).map(|number| desktop.rules.tiling.of_number(number));
        let chosen: Vec<_> = self.laid.iter().filter(|(_, laid)| !laid.chosen.is_empty()).map(|(on, _)| *on).collect();
        let before: Vec<_> = chosen.into_iter().map(|on| (on, said(self, on))).collect();
        self.rules = rules;
        for (on, before) in before {
            let Some(now) = said(self, on) else { continue };
            let Some(laid) = self.laid.get_mut(&on) else { continue };
            let is_behind = before == Some(now) || laid.chosen.contains(&now);
            if laid.chosen.last() == Some(&now) || !is_behind {
                Arc::make_mut(laid).chosen.clear();
            }
        }
    }

    /// Lets another layout go on with the arrangement that is there.
    pub(crate) fn take_over(&mut self, on: WorkspaceId, layout: &'static dyn Layout) {
        let Some(wanted) = self.laid.get(&on).map(|laid| self.layout_for(on, &laid.chosen)) else { return };
        let Some(laid) = self.laid.get_mut(&on).map(Arc::make_mut) else { return };
        // Free windows and an arrangement have nothing to hand on to each other.
        if is_free(laid.layout) != is_free(layout) || is_free(wanted) != is_free(layout) {
            return;
        }
        laid.stand_in = (wanted != layout).then_some((wanted, layout));
        laid.kept.retain(|(other, _)| *other != layout);
        laid.layout = layout;
    }

    /// Takes the answer of a layout that was asked before, if nothing happened since that it does not know of.
    pub(crate) fn answer(&mut self, on: WorkspaceId, question: u32, arrangement: Arrangement, focus: Option<WindowId>) {
        let asked = |laid: &&Arc<Laid>| laid.question == question && !is_free(laid.layout);
        let usable = !matches!(arrangement, Arrangement::Free { .. });
        let Some(laid) = self.laid.get(&on).filter(asked).filter(|_| usable) else { return };
        let mut laid = Laid::clone(laid);
        laid.now.arrangement = arrangement;
        laid.now.arrangement.keep(&mut |id| laid.order.contains(&id));
        self.leave_out(&mut laid);
        self.laid.insert(on, Arc::new(laid));
        // An answer that comes while the user is somewhere else does not take the focus from there.
        let there = |id: &WindowId| self.windows.get(id).is_some_and(|w| w.workspace == on) && self.is_visible(*id);
        if let Some(id) = focus.filter(|id| self.output_of(on) == self.current && there(id)) {
            self.activate(id);
        }
    }

    pub(crate) fn hold(&mut self, id: Option<WindowId>) {
        if let Some(held) = self.held.take() {
            self.move_to(held.window, held.rect, held.given);
            let Some(window) = self.windows.get_mut(&held.window) else { return };
            window.state.maximized |= held.maximized;
            window.state.fullscreen |= held.fullscreen;
        }
        if let Some(window) = id.and_then(|id| self.windows.get_mut(&id)) {
            window.rect = window.restore.take().unwrap_or(window.rect);
            let (maximized, fullscreen) = (window.state.maximized, window.state.fullscreen);
            (window.state.maximized, window.state.fullscreen) = (false, false);
            self.held = Some(Held { window: window.id, rect: window.rect, given: window.given, maximized, fullscreen });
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
        let waits = !is_free(laid.layout) && !self.floats(id) && !laid.places.contains_key(&id);
        let held = self.held.take_if(|held| held.window == id);
        if let Some(held) = held.filter(|_| spot != Spot::Own) {
            self.move_to(id, held.rect, held.given);
        }
        if let Some(window) = self.windows.get_mut(&id) {
            (window.state.maximized, window.state.fullscreen) = (false, false);
        }
        if from != on || free && !matches!(spot, Spot::At(_)) {
            self.leave(id, from);
        }
        if free {
            self.homes.placed(id);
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
                    self.comes_last(id);
                    self.set_floats(id, false);
                }
                if free || !self.floats(id) {
                    let seen = self.seen_beside(id, on);
                    self.arrange(on, Event::Put(id, place), luggage);
                    self.pressing = self.pressing.filter(|_| seen.is_none());
                    if let Some(laid) = self.laid.get_mut(&on).filter(|_| seen.is_some()) {
                        Arc::make_mut(laid).moved = seen;
                    }
                }
            }
        }
    }

    /// The first other column whose beginning is in the picture. It stays there when a window gets another place, so that
    /// this lands where the user points. None where a strip goes by its middle.
    fn seen_beside(&self, id: WindowId, on: WorkspaceId) -> Option<Anchor> {
        let laid = self.laid.get(&on)?;
        if laid.now.rest.as_ref().is_some_and(|rest| rest.by.at == At::Middle) {
            return None;
        }
        let strip = laid.now.strip.as_ref()?;
        strip.columns.iter().filter(|column| column.x >= strip.view).find_map(|column| {
            let window = *column.windows.iter().find(|other| **other != id)?;
            Some(Anchor { window, at: At::Left(column.x - strip.view) })
        })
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
            let mut windows = self.occupants(on, inner, &[]);
            self.tell(on, inner, Event::Closed(id), None, &[], &mut windows);
            inner.now.arrangement.remove(id);
            self.laid.insert(on, laid);
        }
    }

    pub(crate) fn ask(&mut self, id: WindowId, ask: Ask) {
        let on = self.windows.get(&id).filter(|_| self.is_laid_out(id)).map(|window| window.workspace);
        if let Some(on) = on {
            self.arrange(on, Event::Asked(id, ask), Luggage { window: id, width: None, tile: None });
            self.go_on_from_view(on, id);
        }
    }

    /// Has a strip go by where a column is seen now. It can have been shown elsewhere than at the place that is kept for it,
    /// and would go back there with the next one that is used.
    fn go_on_from_view(&mut self, on: WorkspaceId, id: WindowId) {
        let Some(laid) = self.laid.get_mut(&on) else { return };
        let follows = laid.now.rest.as_ref().is_some_and(|rest| rest.by.at == At::Middle);
        let left = laid.now.strip.as_ref().and_then(|strip| Some(strip.column(id)?.x - strip.view));
        if let Some(left) = left.filter(|_| !follows) {
            Arc::make_mut(laid).moved = Some(Anchor { window: id, at: At::Left(left) });
        }
    }

    /// Tells a layout what the user did with a window. Only this changes the order of windows that are there already.
    fn arrange(&mut self, on: WorkspaceId, event: Event, luggage: Luggage) {
        let Some(mut shared) = self.laid.remove(&on) else { return };
        let (laid, id) = (Arc::make_mut(&mut shared), luggage.window);
        if !laid.order.contains(&id) {
            laid.order.push(id);
        }
        let (was, beside) = (laid.now.arrangement.windows(), laid.before(id));
        let field = self.field(on, laid, self.occupants(on, laid, &[luggage]));
        // A layout is asked about the columns that the user sees.
        let spread = field.spread(&laid.now.arrangement);
        let mut windows = field.windows;
        let whole = spread.map(|spread| (std::mem::replace(&mut laid.now.arrangement, spread.clone()), spread));
        self.tell(on, laid, event, beside, &[luggage], &mut windows);
        if let Some((whole, _)) = whole.filter(|(_, spread)| *spread == laid.now.arrangement) {
            laid.now.arrangement = whole;
        }
        let is = laid.now.arrangement.windows();
        let others = |windows: &[WindowId]| windows.iter().copied().filter(|other| *other != id).collect::<Vec<_>>();
        let changed: Vec<_> = was.iter().zip(&is).filter(|(was, is)| was != is).collect();
        match changed[..] {
            // Being snapped somewhere says nothing about the order.
            _ if matches!(event, Event::Opened(_)) => {}
            [(a, b), (c, d)] if matches!(event, Event::Put(_, Place::Swap(_))) && (a, b) == (d, c) => {
                let place = |id| laid.order.iter().position(|other| other == id);
                if let (Some(a), Some(b)) = (place(a), place(b)) {
                    laid.order.swap(a, b);
                }
            }
            [] if was.len() == is.len() => {}
            _ if is_free(laid.layout) || others(&was) == others(&is) => laid.reorder(id),
            _ => laid.follow(),
        }
        self.laid.insert(on, shared);
    }

    pub(crate) fn pull(&mut self, id: WindowId, sides: Edges, to: Point) {
        let Some(on) = self.windows.get(&id).map(|window| window.workspace).filter(|_| self.is_tiled(id)) else {
            return;
        };
        let last = self.pulling.take_if(|last| (last.window, last.sides, last.on) == (id, sides, on));
        let Some(mut shared) = self.laid.remove(&on) else { return };
        let (is, strip) = (&shared.now.arrangement, shared.now.strip.as_ref());
        let at = strip.and_then(|strip| {
            let (column, view) = (strip.column(id)?, strip.view);
            let at = if sides.left { At::Right(column.x + column.width - view) } else { At::Left(column.x - view) };
            Some(Anchor { window: id, at })
        });
        let began = last.filter(|last| last.made == *is).map_or_else(|| Arc::new(is.clone()), |last| last.began);

        let field = self.field(on, &shared, self.occupants(on, &shared, &[]));
        let start = field.resolve(&began);
        let mut made = Arrangement::clone(&began);
        if let Some((rect, _)) = start.places.get(&id) {
            let view = at.zip(start.strip.as_ref()).and_then(|(at, strip)| at.view(strip, field.area.width));
            let (x, to) = (rect.x - view.unwrap_or(0.), Point::new(to.x.round(), to.y.round()));
            for side in chosen(sides) {
                let by = match side {
                    Side::Left => to.x - x,
                    Side::Right => to.x - x - rect.width,
                    Side::Top => to.y - rect.y,
                    Side::Bottom => to.y - rect.y - rect.height,
                };
                field.pull(&mut made, id, side, by);
            }
        }
        Arc::make_mut(&mut shared).now.arrangement = made.clone();
        self.laid.insert(on, shared);
        self.pulling = Some(Pulling { window: id, sides, on, began, made, at });
    }

    /// Uses a window that a button or a finger is down on, with its strip where it is.
    pub(crate) fn press(&mut self, id: WindowId) {
        self.use_there(id);
        let pressing = self.lineage(id).find_map(|window| {
            let strip = self.strip(window.workspace)?;
            let left = strip.column(window.id)?.x - strip.view;
            Some(Anchor { window: window.id, at: At::Left(left) })
        });
        self.pressing = pressing;
    }

    pub(crate) fn drift(&mut self, on: WorkspaceId, to: f64) {
        let Some((strip, laid)) = self.strip(on).zip(self.laid.get(&on)) else { return };
        let to = to.max(strip.stops[0]).min(strip.stops[strip.stops.len() - 1]);
        let used = self.used_in(on, laid).map(|(_, placed)| placed);
        let column = used.and_then(|window| Some((window, strip.column(window)?.x)));
        self.pressing = column.map(|(window, x)| Anchor { window, at: At::Left(x - to) });
    }

    pub(crate) fn scroll(&mut self, on: WorkspaceId, to: f64) {
        self.pressing = None;
        let Some(strip) = self.strip(on) else { return };
        let off = |stop: &f64| (stop - to).abs();
        let Some(view) = strip.stops.iter().copied().min_by(|a, b| off(a).total_cmp(&off(b))) else { return };
        let whole = |column: &Extent| column.whole.0 <= view && view <= column.whole.1;
        let Some((focus, column)) = self.laid.get(&on).and_then(|laid| self.used_in(on, laid)) else { return };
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
