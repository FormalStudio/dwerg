//! How each workspace is laid out: which layout it has, the order of its windows, and that every window that belongs into
//! its arrangement is there, whatever happened to windows, workspaces and outputs.

use std::collections::BTreeMap;

use crate::{
    Arrangement, Ask, Column, Desktop, Displays, Edges, Event, Extent, Field, Follow, Free, Insets, Layout, Level,
    Occupant, Point, Rect, Scroll, Side, Size, Spot, Tile, WindowId, WorkspaceId,
};

/// The windows of a workspace, laid out.
#[derive(Clone, Debug)]
pub(crate) struct Laid {
    /// What the user chose for this workspace.
    chosen: Option<&'static dyn Layout>,
    layout: &'static dyn Layout,
    /// All its windows. Belongs to the workspace and not to a layout.
    order: Vec<WindowId>,
    now: Shelf,
    /// What other layouts left behind here.
    kept: Vec<(&'static dyn Layout, Shelf)>,
    /// Windows the layout gave no leaf. They float, and it is asked again after an event that is not about a
    /// new window.
    left_out: Vec<WindowId>,
    /// Where the windows with a leaf are on the desktop.
    places: BTreeMap<WindowId, (Rect, Edges)>,
    /// What the strip has to keep where it is at the next change.
    anchor: Option<Anchor>,
    /// How far each window of the strip was from the left edge of the area when it was last there. Its dialogs lie by that.
    offsets: BTreeMap<WindowId, f64>,
}

/// An arrangement, and what it was made for.
#[derive(Clone, Debug, Default)]
struct Shelf {
    arrangement: Arrangement,
    /// The workspace's order when it was put away.
    order: Vec<WindowId>,
    area: Option<Rect>,
    strip: Option<Scroll>,
    /// The column that was last brought into the view.
    followed: Option<(WindowId, Extent)>,
}

/// The left or the right edge of a column, and how far it is from the left edge of the area.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    window: WindowId,
    end: bool,
    at: f64,
}

/// A window in the user's hand, and what it goes back to.
#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub(crate) window: WindowId,
    pub(crate) rect: Rect,
    maximized: bool,
    fullscreen: bool,
}

/// What a window takes along from another workspace.
struct Luggage {
    window: WindowId,
    /// The width of its column, when the user gave it one and it was alone in it.
    width: Option<f64>,
    /// Its share of the area as a tile among free windows.
    tile: Option<Size>,
}

impl Default for Laid {
    fn default() -> Self {
        let (layout, now) = (&Free, Shelf::default());
        let (places, offsets) = (BTreeMap::new(), BTreeMap::new());
        let (order, kept, left_out) = (Vec::new(), Vec::new(), Vec::new());
        Self { chosen: None, layout, order, now, kept, left_out, places, anchor: None, offsets }
    }
}

fn is_free(layout: &'static dyn Layout) -> bool {
    layout.name() == Free.name()
}

impl Laid {
    /// Puts the arrangement away and takes out what the other layout left behind here.
    fn change_to(&mut self, layout: &'static dyn Layout) {
        let kept = self.kept.iter().position(|(other, _)| *other == layout).map(|at| self.kept.swap_remove(at).1);
        self.now.order = self.order.clone();
        self.kept.push((self.layout, std::mem::replace(&mut self.now, kept.unwrap_or_default())));
        self.layout = layout;
        self.offsets.clear();
        self.left_out.clear();
    }

    /// Puts a window in the order next to the one it is read after, or before.
    fn reorder(&mut self, id: WindowId) {
        let read = self.now.arrangement.windows();
        let Some(at) = read.iter().position(|other| *other == id) else { return };
        let (before, after) = (at.checked_sub(1).map(|at| read[at]), read.get(at + 1).copied());
        let place = |id| self.order.iter().filter(|other| **other != read[at]).position(|other| *other == id);
        let to = before.and_then(place).map(|at| at + 1).or(after.and_then(place));
        if let Some(to) = to {
            self.order.retain(|other| *other != id);
            self.order.insert(to, id);
        }
    }

    /// The nearest window before one in the order that has a leaf, or the first that has one.
    fn before(&self, id: WindowId) -> Option<WindowId> {
        let read = self.now.arrangement.windows();
        let at = self.order.iter().position(|other| *other == id).unwrap_or(0);
        let mut before = self.order[..at].iter().rev();
        before.find(|other| read.contains(other)).or(read.first()).copied()
    }
}

/// The order of some windows only.
fn among(order: &[WindowId], windows: &[WindowId]) -> Vec<WindowId> {
    order.iter().copied().filter(|id| windows.contains(id)).collect()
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

    /// Whether a window floats on a workspace that is laid out. One there is no room for does too, until there is.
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
        let away = self.is_held(id) || !is_free(laid.layout) && self.floats(id);
        laid.places.get(&id).copied().filter(|_| !away)
    }

    /// Whether a layout gave a window its place.
    pub(crate) fn is_laid_out(&self, id: WindowId) -> bool {
        let layout = self.windows.get(&id).and_then(|window| self.layout(window.workspace));
        layout.is_some_and(|layout| !is_free(layout)) && self.spot(id).is_some()
    }

    pub(crate) fn has_leaf(&self, id: WindowId) -> bool {
        let arrangement = self.windows.get(&id).and_then(|window| self.arrangement(window.workspace));
        !self.is_held(id) && arrangement.is_some_and(|arrangement| arrangement.contains(id))
    }

    /// The windows that are snapped together with one.
    pub(crate) fn group(&self, id: WindowId) -> Vec<WindowId> {
        let arrangement = self.windows.get(&id).and_then(|window| self.arrangement(window.workspace));
        let Some(Arrangement::Free { groups }) = arrangement else { return Vec::new() };
        groups.iter().map(|group| group.windows()).find(|group| group.contains(&id)).unwrap_or_default()
    }

    /// What a window covers because of what it is.
    fn cover(&self, id: WindowId) -> Option<Rect> {
        let window = self.windows.get(&id).filter(|_| !self.is_held(id))?;
        let output = &self.screens.get(&self.output_of(window.workspace))?.output;
        let maximized = window.state.maximized.then(|| output.work_area());
        if window.state.fullscreen { Some(output.rect) } else { maximized }
    }

    /// Where a window is because of what it is, or none when it is where the user put it.
    pub(crate) fn place_of(&self, id: WindowId) -> Option<Rect> {
        self.spot(id).map(|(rect, _)| rect).or_else(|| self.cover(id))
    }

    fn area(&self, on: WorkspaceId) -> Rect {
        let gap = self.rules.tiling.outer_gap;
        let area = self.screens[&self.output_of(on)].output.work_area();
        area.inset(Insets { top: gap, right: gap, bottom: gap, left: gap })
    }

    fn layout_for(&self, on: WorkspaceId, chosen: Option<&'static dyn Layout>) -> &'static dyn Layout {
        let (tiling, output) = (&self.rules.tiling, self.output_of(on));
        let place = match (self.rules.displays, self.rules.count.fixed()) {
            (_, None) => None,
            (Displays::Separate, Some(count)) => self.workspaces.iter().take(count).position(|w| w.id == on),
            (Displays::Primary, _) if output != self.primary() => None,
            _ => self.row(output).iter().position(|id| *id == on),
        };
        let numbered = tiling.workspaces.iter().find(|(number, _)| Some(*number as usize) == place.map(|at| at + 1));
        let display = tiling.displays.iter().find(|(id, _)| *id == output);
        chosen.or(numbered.map(|(_, layout)| *layout)).or(display.map(|(_, l)| *l)).unwrap_or(tiling.layout)
    }

    fn field<'a>(&'a self, on: WorkspaceId, laid: &'a Laid, beside: Option<WindowId>, from: &[Luggage]) -> Field<'a> {
        let free = is_free(laid.layout);
        let half = Size::new(0.5, 0.5);
        let highest = |id: &&WindowId| laid.order.contains(id) && self.is_shown(**id) && self.cover(**id).is_some();
        let covering = self.raised.iter().rfind(highest);
        let under = self.raised.iter().take_while(|id| covering.is_some_and(|over| *id != over));
        let under: Vec<_> = under.collect();
        let occupant = |id: &WindowId| {
            let window = self.windows.get(id)?;
            let shown = self.is_shown(*id);
            let size = from.iter().find(|luggage| luggage.window == *id).and_then(|luggage| luggage.tile);
            let occupant = Occupant {
                min_size: window.min_size,
                opened: window.opened,
                away: !shown || !free && self.floats(*id),
                cover: self.cover(*id),
                seen: shown && !under.contains(&id),
                tile: window.state.tile.map(|tile| (tile, size.unwrap_or(half))),
            };
            Some((*id, occupant))
        };
        let windows = laid.order.iter().filter_map(occupant).collect();
        Field { area: self.area(on), tiling: &self.rules.tiling, order: &laid.order, beside, windows }
    }

    /// The window used last among some.
    fn used_among(&self, counts: impl Fn(&WindowId) -> bool) -> Option<WindowId> {
        self.history.iter().rev().copied().find(counts)
    }

    /// Asks the layout, and takes from its answer what can be used.
    fn tell(&self, on: WorkspaceId, laid: &mut Laid, event: Event, beside: Option<WindowId>, from: &[Luggage]) {
        let field = self.field(on, laid, beside, from);
        let mut next = laid.layout.next(&laid.now.arrangement, &event, &field);
        next.keep(&mut |id| field.windows.contains_key(&id));
        laid.now.arrangement = next;
        laid.left_out.clear();
    }

    /// Brings every workspace's arrangement in line with what windows, workspaces, outputs and settings are now.
    pub(crate) fn lay_out(&mut self) {
        let mut all = std::mem::take(&mut self.laid);
        let from: Vec<_> = all.iter().flat_map(|(on, laid)| self.leaving(*on, laid)).collect();
        for on in self.workspaces.iter().map(|w| w.id).collect::<Vec<_>>() {
            let mut laid = all.remove(&on).unwrap_or_default();
            let moved = self.lay(on, &mut laid, &from);
            self.laid.insert(on, laid);
            for (dialog, by) in moved {
                if let Some(window) = self.windows.get_mut(&dialog) {
                    window.restore.as_mut().unwrap_or(&mut window.rect).x += by;
                }
            }
        }
    }

    /// The windows that are on another workspace now, in their order.
    fn leaving(&self, on: WorkspaceId, laid: &Laid) -> Vec<Luggage> {
        let gone = |id: &&WindowId| self.windows.get(id).is_some_and(|window| window.workspace != on);
        let pack = |id: &WindowId| {
            let (mut width, mut tile) = (None, None);
            match &laid.now.arrangement {
                Arrangement::Strip(columns) => {
                    let own = |column: &&Column| column.by_hand && column.node.windows() == [*id];
                    width = columns.iter().find(own).map(|column| column.width);
                }
                free @ Arrangement::Free { .. } if free.contains(*id) => {
                    let share = |(rect, _): &(Rect, Edges)| {
                        let area = laid.now.area?;
                        Some(Size::new(rect.width / area.width.max(1.), rect.height / area.height.max(1.)))
                    };
                    tile = laid.places.get(id).filter(|_| self.cover(*id).is_none()).and_then(share);
                }
                _ => {}
            }
            Luggage { window: *id, width, tile }
        };
        laid.order.iter().filter(gone).map(pack).collect()
    }

    /// Lays a workspace out. Returns the dialogs that go along with a strip, and how far.
    fn lay(&self, on: WorkspaceId, laid: &mut Laid, from: &[Luggage]) -> Vec<(WindowId, f64)> {
        let layout = self.layout_for(on, laid.chosen);
        let (changed, free) = (laid.layout != layout, is_free(layout));
        if changed {
            laid.change_to(layout);
        }

        let mut here = self.on(on);
        here.sort_by_key(|id| self.windows[id].opened);
        laid.order.retain(|id| here.contains(id));
        let known = |id: &WindowId| laid.order.contains(id);
        let used = self.used_among(|id| known(id) && laid.now.arrangement.contains(*id));
        let used = used.or_else(|| self.used_among(known)).and_then(|id| laid.order.iter().position(|w| *w == id));
        let moved = from.iter().map(|luggage| luggage.window).filter(|id| here.contains(id));
        let mut arrived: Vec<WindowId> = Vec::new();
        for id in moved.chain(here.iter().copied()) {
            if !known(&id) && !arrived.contains(&id) {
                arrived.push(id);
            }
        }
        let at = used.map_or(laid.order.len(), |at| at + 1);
        laid.order.splice(at..at, arrived.iter().copied());

        let stays = |id: &WindowId| {
            self.windows.get(id).is_some_and(|w| w.workspace == on && (!free || w.state.tile.is_some()))
        };
        for id in laid.now.arrangement.windows().into_iter().filter(|id| !stays(id)) {
            // What happened while an arrangement was put away is no news to its layout.
            if !changed {
                self.tell(on, laid, Event::Closed(id), None, from);
            }
            laid.now.arrangement.remove(id);
        }
        let there = laid.now.arrangement.windows();
        if changed && among(&laid.now.order, &there) != among(&laid.order, &there) {
            laid.now.arrangement.refill(&laid.order);
        }
        let area = self.area(on);
        if let Some(was) = laid.now.area.replace(area).filter(|was| *was != area && !there.is_empty()) {
            self.tell(on, laid, Event::Area { was }, None, from);
        }
        let belongs = |id: &WindowId| if free { stays(id) } else { !self.floats(*id) };
        let left_out = std::mem::take(&mut laid.left_out);
        for id in laid.order.clone() {
            if !belongs(&id) || laid.now.arrangement.contains(id) || left_out.contains(&id) {
                continue;
            }
            let beside = laid.before(id);
            self.tell(on, laid, Event::Opened(id), beside, from);
            if let (Arrangement::Strip(columns), Some(width)) =
                (&mut laid.now.arrangement, from.iter().find(|luggage| luggage.window == id).and_then(|l| l.width))
            {
                let own = columns.iter_mut().filter(|column| column.node.windows() == [id]);
                own.for_each(|column| (column.width, column.by_hand) = (width, true));
            }
            if !free && arrived.contains(&id) {
                laid.reorder(id);
            }
        }
        laid.left_out =
            laid.order.iter().copied().filter(|id| belongs(id) && !laid.now.arrangement.contains(*id)).collect();

        let resolved = self.field(on, laid, None, from).resolve(&laid.now.arrangement);
        laid.places = resolved.places;
        let was = std::mem::replace(&mut laid.now.strip, resolved.strip);
        let anchor = laid.anchor.take();
        let Some(strip) = &mut laid.now.strip else { return Vec::new() };
        let focus = self.used_among(|id| strip.column(*id).is_some());
        strip.view = self.view(strip, was.as_ref(), focus, anchor, laid.now.followed.as_ref(), area.width);
        laid.places.values_mut().for_each(|(rect, _)| rect.x -= strip.view);
        laid.now.followed = focus.and_then(|id| Some((id, strip.column(id)?.clone())));
        let moved: BTreeMap<_, _> = strip
            .columns
            .iter()
            .flat_map(|column| column.windows.iter().map(|id| (*id, column.x - strip.view)))
            .map(|(id, to)| (id, to - laid.offsets.insert(id, to).unwrap_or(to)))
            .collect();
        laid.offsets.retain(|id, _| here.contains(id));
        let along =
            |id: &WindowId| Some((*id, self.lineage(*id).skip(1).find_map(|over| moved.get(&over.id).copied())?));
        laid.order.iter().filter(|id| !moved.contains_key(id)).filter_map(along).filter(|(_, by)| *by != 0.).collect()
    }

    /// Where a strip rests: what was in the picture stays where it is, but for what it takes to have the column of the
    /// focus whole in the area.
    fn view(
        &self,
        strip: &Scroll,
        was: Option<&Scroll>,
        focus: Option<WindowId>,
        anchor: Option<Anchor>,
        followed: Option<&(WindowId, Extent)>,
        width: f64,
    ) -> f64 {
        let (first, last) = (strip.stops[0], strip.stops[strip.stops.len() - 1]);
        let held = anchor.and_then(|anchor| {
            let column = strip.column(anchor.window)?;
            Some(column.x + if anchor.end { column.width } else { 0. } - anchor.at)
        });
        let still = || {
            let was = was?;
            let known = self.used_among(|id| strip.column(*id).is_some() && was.column(*id).is_some())?;
            Some(strip.column(known)?.x - (was.column(known)?.x - was.view))
        };
        let mut view = held.or_else(still).or(was.map(|was| was.view)).unwrap_or(0.);
        if let Some((id, column)) = focus.and_then(|id| Some((id, strip.column(id)?))) {
            let news = followed.is_none_or(|(before, extent)| (*before, extent) != (id, column));
            if self.rules.tiling.follow == Follow::Centre && news {
                view = (column.x + (column.width - width) / 2.).round();
            }
            view = view.max(column.whole.0).min(column.whole.1);
        }
        view.max(first).min(last)
    }

    pub(crate) fn choose_layout(&mut self, on: WorkspaceId, layout: Option<&'static dyn Layout>) {
        self.laid.entry(on).and_modify(|laid| laid.chosen = layout);
    }

    pub(crate) fn hold(&mut self, id: Option<WindowId>) {
        if let Some(held) = self.held.take()
            && let Some(window) = self.windows.get_mut(&held.window)
        {
            window.rect = held.rect;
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
        let held = self.held.take_if(|held| held.window == id);
        let Some(window) = self.windows.get_mut(&id) else { return };
        (window.state.maximized, window.state.fullscreen) = (false, false);
        if let Some(held) = held.filter(|_| spot != Spot::Own) {
            window.rect = held.rect;
        }
        if window.workspace != on {
            self.move_family(id, on);
        }
        match spot {
            Spot::Own if free => self.set_tile(id, None),
            Spot::Own if !self.floats(id) => drop(self.windows.entry(id).and_modify(|w| w.floats = Some(true))),
            Spot::Edge(tile) if free => {
                self.leave_group(id);
                self.set_tile(id, Some(tile));
            }
            Spot::Own | Spot::Edge(_) => {}
            Spot::At(place) => {
                if !free && self.floats(id) {
                    self.windows.entry(id).and_modify(|w| w.floats = Some(false));
                }
                if free || !self.floats(id) {
                    self.arrange(on, id, Event::Put(id, place));
                }
            }
        }
    }

    /// Takes a window out of what it is snapped together with, so that it can get another place.
    pub(crate) fn leave_group(&mut self, id: WindowId) {
        let laid = self.windows.get(&id).and_then(|window| self.laid.get_mut(&window.workspace));
        if let Some(laid) = laid.filter(|laid| is_free(laid.layout)) {
            laid.now.arrangement.remove(id);
        }
    }

    fn set_tile(&mut self, id: WindowId, tile: Option<Tile>) {
        self.windows.entry(id).and_modify(|window| window.state.tile = tile);
    }

    pub(crate) fn ask(&mut self, id: WindowId, ask: Ask) {
        let on = self.windows.get(&id).filter(|_| self.is_laid_out(id)).map(|window| window.workspace);
        if let Some(on) = on {
            self.arrange(on, id, Event::Asked(id, ask));
        }
    }

    /// Tells a layout what the user did with a window. Only this changes the order of windows that are there already.
    fn arrange(&mut self, on: WorkspaceId, id: WindowId, event: Event) {
        let Some(mut laid) = self.laid.remove(&on) else { return };
        if !laid.order.contains(&id) {
            laid.order.push(id);
        }
        let was = laid.now.arrangement.windows();
        let beside = laid.before(id);
        self.tell(on, &mut laid, event, beside, &[]);
        let is = laid.now.arrangement.windows();
        let changed: Vec<_> = was.iter().zip(&is).filter(|(was, is)| was != is).collect();
        match changed[..] {
            [(a, b), (c, d)] if was.len() == is.len() && (a, b) == (d, c) => {
                let place = |id| laid.order.iter().position(|other| other == id);
                if let (Some(a), Some(b)) = (place(a), place(b)) {
                    laid.order.swap(a, b);
                }
            }
            [] if was.len() == is.len() => {}
            _ => laid.reorder(id),
        }
        if is_free(laid.layout) {
            let field = self.field(on, &laid, None, &[]);
            let (area, places) = (field.area, field.resolve(&laid.now.arrangement).places);
            for id in was.into_iter().chain(is.iter().copied()) {
                let known = self.windows.get(&id).and_then(|window| window.state.tile);
                let nearest = || places.get(&id).map(|(rect, _)| Tile::nearest(*rect, area));
                let tile = known.or_else(nearest).or(Some(Tile::Left)).filter(|_| is.contains(&id));
                self.set_tile(id, tile);
            }
        }
        self.laid.insert(on, laid);
    }

    pub(crate) fn pull(&mut self, id: WindowId, sides: Edges, to: Point) {
        let Some((rect, _)) = self.spot(id) else { return };
        let Some((on, mut laid)) =
            self.windows.get(&id).and_then(|w| Some((w.workspace, self.laid.remove(&w.workspace)?)))
        else {
            return;
        };
        let to = Point::new(to.x.round(), to.y.round());
        let mut arrangement = laid.now.arrangement.clone();
        let field = self.field(on, &laid, None, &[]);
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
        let anchor = laid.now.strip.as_ref().and_then(|strip| {
            let column = strip.column(id)?;
            let edge = column.x + if sides.left { column.width } else { 0. };
            Some(Anchor { window: id, end: sides.left, at: edge - strip.view })
        });
        (laid.now.arrangement, laid.anchor) = (arrangement, anchor);
        self.laid.insert(on, laid);
    }

    pub(crate) fn scroll(&mut self, on: WorkspaceId, to: f64) {
        let Some(strip) = self.strip(on) else { return };
        let off = |stop: &f64| (stop - to).abs();
        let Some(view) = strip.stops.iter().copied().min_by(|a, b| off(a).total_cmp(&off(b))) else { return };
        let whole = |column: &Extent| column.whole.0 <= view && view <= column.whole.1;
        let Some(focus) = self.used_among(|id| strip.column(*id).is_some()) else { return };
        let at = strip.columns.iter().position(|column| column.windows.contains(&focus)).unwrap_or(0);
        let there = strip.columns.iter().enumerate().filter(|(_, column)| whole(column));
        let Some((_, column)) = there.min_by_key(|(i, _)| i.abs_diff(at)) else { return };
        let used = self.used_among(|id| column.windows.contains(id)).unwrap_or(focus);
        let anchor = strip.column(used).map(|column| Anchor { window: used, end: false, at: column.x - view });
        self.laid.entry(on).and_modify(|laid| laid.anchor = anchor);
        if used != focus {
            self.use_after(used, focus);
        }
    }
}

fn chosen(sides: Edges) -> Vec<Side> {
    let all =
        [(sides.left, Side::Left), (sides.right, Side::Right), (sides.top, Side::Top), (sides.bottom, Side::Bottom)];
    all.into_iter().filter(|(on, _)| *on).map(|(_, side)| side).collect()
}
