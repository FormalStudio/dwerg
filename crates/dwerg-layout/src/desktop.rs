use std::{collections::BTreeMap, num::NonZeroU32};

use crate::{
    Displays, Edges, NewWindow, Output, OutputId, Rect, Rules, Size, Tile, Window, WindowId, WindowState, Workspace,
    WorkspaceId,
};

/// Everything that can happen to the desktop.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// The settings of workspaces are these.
    SetRules(Rules),
    /// These are all displays there are. The first is the primary one while [`Rules::primary`] is not among them.
    ///
    /// The workspaces of one that is gone go to the primary output, behind those it has, and with [`Displays::Together`]
    /// or from an output with a single workspace only their windows do. However many come and go, a window goes from its
    /// old place to its new one in one step.
    SetOutputs(Vec<Output>),
    /// A display has another size, place or edge. Changes nothing for one that is not there.
    SetOutput(Output),
    /// A window has its first picture.
    AddWindow(NewWindow),
    /// A window is gone. Its dialogs stay, without a parent.
    RemoveWindow(WindowId),
    /// Focus and raise a window with its dialogs, and go where it is. It is minimized no longer. Changes nothing for one
    /// in no list.
    ActivateWindow(WindowId),
    /// Show a workspace on its output, which is the one in use then. The focus goes to the window there that was used
    /// last, or to none.
    ///
    /// After a swipe this is sent when the fingers are lifted, not when the motion ends, so that what is typed goes to
    /// the right window.
    ActivateWorkspace(WorkspaceId),
    /// Put a window with its parent and dialogs on a workspace that exists. A sticky window only changes its output.
    MoveToWorkspace {
        /// The window.
        window: WindowId,
        /// Where it goes.
        workspace: WorkspaceId,
    },
    /// Put a window on a new workspace in front of another one. Changes nothing with a fixed count, or on an output with
    /// a single workspace.
    MoveToNewWorkspace {
        /// The window.
        window: WindowId,
        /// The workspace that will be the next one.
        before: WorkspaceId,
    },
    /// The user moved or resized a window. One whose middle is on another output now is on the workspace shown there.
    /// Changes nothing while the desktop gives it its size ([`Desktop::is_placed`]).
    SetRect {
        /// The window.
        window: WindowId,
        /// Its new place and size.
        rect: Rect,
    },
    /// A window took another size by itself. Its upper left corner stays, and so does its workspace, wherever its middle
    /// is now. Changes nothing while the desktop gives it its size ([`Desktop::is_placed`]).
    SetSize {
        /// The window.
        window: WindowId,
        /// Its new size.
        size: Size,
    },
    /// Make a window something else.
    SetState {
        /// The window.
        window: WindowId,
        /// All of what it is from now on.
        state: WindowState,
    },
    /// Put a window at an edge of the work area. It is maximized no longer.
    Tile {
        /// The window.
        window: WindowId,
        /// Which one, or none to give it its own size back.
        tile: Option<Tile>,
    },
    /// A window has other limits. Its size stays: they are kept for whoever resizes it next.
    SetLimits {
        /// The window.
        window: WindowId,
        /// The smallest size it takes.
        min_size: Size,
        /// The largest size it takes, when it has one.
        max_size: Option<Size>,
    },
    /// A window is a dialog of another one from now on, or of none. A parent that is gone counts as none, and one that
    /// is the window itself or a dialog of it is not taken.
    ///
    /// The window goes to its parent's workspace and in front of it, as a new dialog does. It keeps its place on the
    /// output, and the focus stays where it is. Without a parent it stays where it is.
    SetParent {
        /// The window.
        window: WindowId,
        /// The window it is a dialog of.
        parent: Option<WindowId>,
    },
}

/// What a [`Command`] changed. The new state is read from the [`Desktop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// An output is new or different, or it became the primary one or stopped being that.
    Output(OutputId),
    /// An output is gone.
    OutputRemoved(OutputId),
    /// A workspace is new, or has another place, or came to the front or left it.
    Workspace(WorkspaceId),
    /// A workspace is gone.
    WorkspaceRemoved(WorkspaceId),
    /// A window is new, or its state, workspace, parent or limits are different, and maybe its place.
    Window(WindowId),
    /// Nothing but a window's place or size is different, as with every step of a drag.
    Place(WindowId),
    /// A window is gone.
    WindowRemoved(WindowId),
    /// Another window has the focus, or none.
    Focus(Option<WindowId>),
    /// Its windows are in another order, are not the same ones, or one has another [`Desktop::level`] or
    /// [`Desktop::is_over_panel`], or went or came back with the window it is a dialog of.
    Stacking(WorkspaceId),
}

/// An output and the workspace it shows.
#[derive(Clone, Debug)]
pub(crate) struct Screen {
    pub(crate) output: Output,
    pub(crate) active: WorkspaceId,
}

/// The one model of outputs, workspaces and windows.
#[derive(Clone, Debug)]
pub struct Desktop {
    /// Never empty: without a display there is [`OutputId::UNSEEN`].
    pub(crate) screens: BTreeMap<OutputId, Screen>,
    /// The outputs in the order they were given.
    pub(crate) order: Vec<OutputId>,
    /// The workspaces of an output are in their order, those of several mixed.
    pub(crate) workspaces: Vec<Workspace>,
    pub(crate) windows: BTreeMap<WindowId, Window>,
    /// The window raised last comes last.
    pub(crate) raised: Vec<WindowId>,
    /// Windows in lists only, the one in use last at the end.
    history: Vec<WindowId>,
    pub(crate) focus: Option<WindowId>,
    /// The output in use.
    pub(crate) current: OutputId,
    /// The primary output when the workspaces were last shared out.
    pub(crate) led: OutputId,
    pub(crate) rules: Rules,
    pub(crate) next_workspace: NonZeroU32,
}

impl Default for Desktop {
    fn default() -> Self {
        Self::new()
    }
}

impl Desktop {
    /// Without outputs or windows.
    pub fn new() -> Self {
        let unseen = OutputId::UNSEEN;
        let output =
            Output { id: unseen, rect: Rect::new(0., 0., 1920., 1080.), reserved: Default::default(), notch: None };
        let first = NonZeroU32::MIN;
        let active = WorkspaceId::nth(first);
        let mut desktop = Self {
            screens: BTreeMap::from([(unseen, Screen { output, active })]),
            order: vec![unseen],
            workspaces: vec![Workspace { id: active, output: unseen, windows: Vec::new() }],
            windows: BTreeMap::new(),
            raised: Vec::new(),
            history: Vec::new(),
            focus: None,
            current: unseen,
            led: unseen,
            rules: Rules::default(),
            next_workspace: first.saturating_add(1),
        };
        desktop.share_out();
        desktop.settle();
        desktop
    }

    /// Does what the command says and tells what is different. A command that names something that is gone changes
    /// nothing.
    pub fn apply(&mut self, command: Command) -> Vec<Change> {
        if let Some((window, rect)) = self.only_place(&command) {
            let moved = self.windows.get_mut(&window).filter(|w| w.restore.is_none() && w.rect != rect);
            return moved.map(|w| w.rect = rect).map(|()| Change::Place(window)).into_iter().collect();
        }
        let before = self.clone();
        let by_hand = matches!(command, Command::SetRect { .. });
        match command {
            Command::SetRules(rules) => self.rules = rules,
            Command::SetOutputs(outputs) => self.set_outputs(outputs),
            Command::SetOutput(output) => {
                if let Some(screen) = self.screens.get_mut(&output.id).filter(|_| output.id != OutputId::UNSEEN) {
                    screen.output = output;
                }
            }
            Command::AddWindow(new) => self.add_window(new),
            Command::RemoveWindow(id) => {
                self.windows.remove(&id);
                self.raised.retain(|w| *w != id);
                self.history.retain(|w| *w != id);
                for dialog in self.windows.values_mut().filter(|w| w.parent == Some(id)) {
                    dialog.parent = None;
                }
            }
            Command::ActivateWindow(id) => self.activate(id),
            Command::ActivateWorkspace(id) => self.activate_workspace(id),
            Command::MoveToWorkspace { window, workspace } => self.move_family(window, workspace),
            Command::MoveToNewWorkspace { window, before } => {
                if self.windows.contains_key(&window)
                    && !self.is_sticky(window)
                    && let Some(new) = self.insert_workspace(before)
                {
                    self.move_family(window, new);
                }
            }
            Command::SetRect { window, rect } => self.move_to_output(window, rect),
            // Of a window that is gone. All others were done above.
            Command::SetSize { .. } => {}
            Command::SetState { window, state } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.state = state;
                }
            }
            Command::Tile { window, tile } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    w.state.maximized &= tile.is_none();
                    w.state.tile = tile;
                }
            }
            Command::SetLimits { window, min_size, max_size } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    (w.min_size, w.max_size) = (min_size, max_size);
                }
            }
            Command::SetParent { window, parent } => self.set_parent(window, parent),
        }
        self.share_out();
        if !by_hand {
            self.follow_outputs(&before);
        }
        self.settle();
        self.changes_since(&before)
    }

    /// The new place of a window when a command changes nothing else. One under the pointer moves with every event, so
    /// that is done without a look at the rest of the desktop.
    fn only_place(&self, command: &Command) -> Option<(WindowId, Rect)> {
        match *command {
            Command::SetRect { window, rect } => {
                let on = self.output_of(self.windows.get(&window)?.workspace);
                let stays = self.output_at(rect).is_none_or(|output| output == on);
                stays.then_some((window, Rect { width: rect.width.max(0.), height: rect.height.max(0.), ..rect }))
            }
            Command::SetSize { window, size } => {
                let rect = self.windows.get(&window)?.rect;
                Some((window, Rect { width: size.width.max(0.), height: size.height.max(0.), ..rect }))
            }
            _ => None,
        }
    }

    /// Makes everything true again that is always true.
    fn settle(&mut self) {
        let follow: Vec<_> = self.windows.keys().copied().filter(|id| self.is_sticky(*id)).collect();
        for id in follow {
            if let Some(output) = self.windows.get(&id).map(|w| self.output_of(w.workspace)) {
                let active = self.screens[&output].active;
                self.windows.entry(id).and_modify(|w| w.workspace = active);
            }
        }
        for window in self.windows.values_mut() {
            let output = self.workspaces.iter().find(|w| w.id == window.workspace).map(|w| w.output);
            let place = output.and_then(|id| self.screens.get(&id)).and_then(|s| place_of(window.state, &s.output));
            match place {
                Some(place) => {
                    window.restore.get_or_insert(window.rect);
                    window.rect = place;
                }
                None => window.rect = window.restore.take().unwrap_or(window.rect),
            }
        }
        if self.focus.is_some_and(|focus| !self.is_visible(focus)) {
            self.focus_last();
        }
        if let Some(window) = self.focus.and_then(|focus| self.windows.get(&focus)) {
            self.current = self.output_of(window.workspace);
        }
        let stacked: Vec<_> = self.workspaces.iter().map(|w| self.stacked(w.id)).collect();
        for (workspace, windows) in self.workspaces.iter_mut().zip(stacked) {
            workspace.windows = windows;
        }
    }

    fn changes_since(&self, before: &Self) -> Vec<Change> {
        let mut changes = Vec::new();
        let seen = |id: &OutputId| *id != OutputId::UNSEEN;
        for (id, screen) in self.screens.iter().filter(|(id, _)| seen(id)) {
            let is_primary = |desktop: &Self| desktop.primary() == *id;
            if before.screens.get(id).map(|s| &s.output) != Some(&screen.output)
                || is_primary(before) != is_primary(self)
            {
                changes.push(Change::Output(*id));
            }
        }
        let place = |desktop: &Self, workspace: &Workspace| {
            let mut row = desktop.workspaces.iter().filter(|w| w.output == workspace.output);
            let active = desktop.screens.get(&workspace.output).map(|s| s.active);
            (workspace.output, row.position(|w| w.id == workspace.id), active == Some(workspace.id))
        };
        let old = |id: WorkspaceId| before.workspaces.iter().find(|w| w.id == id);
        for workspace in &self.workspaces {
            if old(workspace.id).map(|old| place(before, old)) != Some(place(self, workspace)) {
                changes.push(Change::Workspace(workspace.id));
            }
        }
        for (id, window) in &self.windows {
            match before.windows.get(id) {
                Some(old) if old == window => {}
                Some(old) if *window == (Window { rect: window.rect, restore: window.restore, ..old.clone() }) => {
                    changes.push(Change::Place(*id));
                }
                _ => changes.push(Change::Window(*id)),
            }
        }
        let gone = before.windows.keys().filter(|id| !self.windows.contains_key(id));
        changes.extend(gone.map(|id| Change::WindowRemoved(*id)));
        let gone = before.workspaces.iter().filter(|old| self.workspaces.iter().all(|w| w.id != old.id));
        changes.extend(gone.map(|w| Change::WorkspaceRemoved(w.id)));
        let gone = before.screens.keys().filter(|id| seen(id) && !self.screens.contains_key(id));
        changes.extend(gone.map(|id| Change::OutputRemoved(*id)));
        for workspace in &self.workspaces {
            let was = old(workspace.id).map_or(&[][..], |old| &old.windows);
            let place =
                |desktop: &Self, id: WindowId| (id, desktop.level(id), desktop.is_over_panel(id), desktop.is_shown(id));
            if !was.iter().map(|id| place(before, *id)).eq(workspace.windows.iter().map(|id| place(self, *id))) {
                changes.push(Change::Stacking(workspace.id));
            }
        }
        if self.focus != before.focus {
            changes.push(Change::Focus(self.focus));
        }
        changes
    }

    fn add_window(&mut self, new: NewWindow) {
        if self.windows.contains_key(&new.id) {
            return;
        }
        let parent = new.parent.and_then(|parent| self.windows.get(&parent));
        let wanted = wanted(&new);
        let screen = &self.screens[&self.opens_on(&new)];
        let workspace = parent.map_or(screen.active, |parent| parent.workspace);
        let area = screen.output.work_area();
        let rect = wanted.unwrap_or_else(|| {
            let rect = parent.map_or(area, |parent| parent.rect).centered(new.size);
            Rect { x: rect.x.round(), y: rect.y.round(), ..rect }.moved_into(area)
        });
        let parent = parent.map(|parent| parent.id);
        let window = Window {
            id: new.id,
            workspace,
            parent,
            state: new.state,
            rect,
            restore: None,
            min_size: new.min_size,
            max_size: new.max_size,
            listed: new.listed,
        };
        self.windows.insert(new.id, window);
        let focus = new.focus && new.listed && self.is_visible(new.id);
        self.insert_raised(new.id, focus || !new.listed);
        if new.listed {
            self.history.insert(0, new.id);
        }
        if focus {
            self.activate(new.id);
        }
    }

    fn opens_on(&self, new: &NewWindow) -> OutputId {
        let parent = new.parent.and_then(|parent| self.windows.get(&parent));
        parent
            .map(|parent| self.output_of(parent.workspace))
            .or(new.output.filter(|id| self.screens.contains_key(id)))
            .or(wanted(new).and_then(|rect| self.output_at(rect)))
            .unwrap_or(self.current)
    }

    fn set_parent(&mut self, id: WindowId, parent: Option<WindowId>) {
        let parent = parent.filter(|parent| self.windows.contains_key(parent));
        if !self.windows.contains_key(&id) || parent.is_some_and(|parent| self.descends(parent, id)) {
            return;
        }
        self.windows.entry(id).and_modify(|w| w.parent = parent);
        let Some((parent, workspace)) = parent.and_then(|p| self.windows.get(&p)).map(|p| (p.id, p.workspace)) else {
            return;
        };
        let (dialogs, mut others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.raised).into_iter().partition(|other| self.descends(*other, id));
        self.move_windows(&dialogs, workspace);
        let was_behind = |others: &[WindowId]| others.iter().position(|other| *other == parent).map(|at| at + 1);
        // In front of the parent, and of the dialogs it has already.
        let at = was_behind(&others).unwrap_or(others.len());
        let at = others[at..].iter().rposition(|other| self.descends(*other, parent)).map_or(at, |last| at + last + 1);
        others.splice(at..at, dialogs);
        self.raised = others;
    }

    fn activate(&mut self, id: WindowId) {
        let Some(workspace) = self.windows.get(&id).filter(|w| w.listed).map(|w| w.workspace) else { return };
        let lineage: Vec<_> = self.lineage(id).map(|w| w.id).collect();
        for id in lineage {
            self.windows.entry(id).and_modify(|w| w.state.minimized = false);
        }
        self.show(workspace);
        self.raise(id);
        self.set_focus(id);
    }

    fn activate_workspace(&mut self, id: WorkspaceId) {
        if self.workspaces.iter().any(|w| w.id == id) {
            self.show(id);
            self.current = self.output_of(id);
            let stays = self.focus.is_some_and(|focus| self.is_visible(focus) && self.is_in_use(focus));
            if !stays {
                self.focus_last();
            }
        }
    }

    fn set_focus(&mut self, id: WindowId) {
        self.history.retain(|w| *w != id);
        self.history.push(id);
        self.focus = Some(id);
    }

    /// Gives the focus to the window in use last that can be seen on the output in use, or to none.
    fn focus_last(&mut self) {
        let last = self.history.iter().rev().copied().find(|id| self.is_visible(*id) && self.is_in_use(*id));
        self.focus = None;
        if let Some(id) = last {
            self.set_focus(id);
        }
    }

    /// Whether a window is on the output in use. Outputs that switch together are one.
    fn is_in_use(&self, id: WindowId) -> bool {
        self.rules.displays == Displays::Together
            || self.windows.get(&id).is_some_and(|w| self.output_of(w.workspace) == self.current)
    }

    /// Whether a window is in the picture on the desktop: its workspace is the one its output shows, and neither it nor a
    /// window it is a dialog of is minimized.
    pub fn is_visible(&self, id: WindowId) -> bool {
        let shown = |w: &Window| self.screens.values().any(|screen| screen.active == w.workspace);
        (self.is_sticky(id) || self.windows.get(&id).is_some_and(shown)) && self.is_shown(id)
    }

    /// The output the middle of a rectangle is on.
    fn output_at(&self, rect: Rect) -> Option<OutputId> {
        self.screens.values().find(|screen| screen.output.rect.contains(rect.center())).map(|screen| screen.output.id)
    }

    fn move_to_output(&mut self, id: WindowId, rect: Rect) {
        let rect = Rect { width: rect.width.max(0.), height: rect.height.max(0.), ..rect };
        let Some(active) = self.output_at(rect).map(|output| self.screens[&output].active) else { return };
        let visible = self.is_visible(id);
        if let Some(window) = self.windows.get_mut(&id).filter(|w| w.restore.is_none()) {
            window.rect = rect;
            if visible {
                window.workspace = active;
            }
        }
    }

    /// An output.
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs().find(|output| output.id == id)
    }

    /// All outputs, in the order of [`Command::SetOutputs`].
    pub fn outputs(&self) -> impl Iterator<Item = &Output> {
        let seen = self.order.iter().filter(|id| **id != OutputId::UNSEEN);
        seen.filter_map(|id| self.screens.get(id)).map(|screen| &screen.output)
    }

    /// The output with the dash and the search.
    pub fn primary_output(&self) -> Option<OutputId> {
        Some(self.primary()).filter(|id| *id != OutputId::UNSEEN)
    }

    /// The output in use: that of the focus, or of the workspace activated last. New windows open there.
    pub fn output_in_use(&self) -> Option<OutputId> {
        Some(self.current).filter(|id| *id != OutputId::UNSEEN)
    }

    /// The workspace an output shows.
    pub fn active_workspace(&self, output: OutputId) -> Option<WorkspaceId> {
        self.screens.get(&output).map(|screen| screen.active)
    }

    /// The workspaces of an output, in their order. A progress between workspaces counts them from 0.
    pub fn workspaces(&self, output: OutputId) -> impl Iterator<Item = &Workspace> {
        self.workspaces.iter().filter(move |w| w.output == output)
    }

    /// The workspace with a number, counted from 1: that of the key Super and the number. With [`Displays::Separate`]
    /// and a fixed count it can be on any output, else it is one of the output in use or, where that has a single
    /// one, of the primary output.
    pub fn numbered(&self, number: usize) -> Option<WorkspaceId> {
        let index = number.checked_sub(1)?;
        let row = match (self.rules.displays, self.rules.count.fixed()) {
            (Displays::Separate, Some(count)) => return self.workspaces[..count].get(index).map(|w| w.id),
            (Displays::Primary, _) => self.primary(),
            _ => self.current,
        };
        self.workspaces(row).nth(index).map(|w| w.id)
    }

    /// A window.
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    /// Whether the desktop gives a window its size, so that it takes none by itself: it is fullscreen, maximized or tiled.
    pub fn is_placed(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|window| window.restore.is_some())
    }

    /// The sides of a window that touch an edge or a neighbour because it is tiled.
    pub fn tiled(&self, id: WindowId) -> Edges {
        let Some(tile) = self.windows.get(&id).and_then(|window| window.state.tile) else { return Edges::default() };
        Edges { left: tile == Tile::Left, right: tile == Tile::Right, top: true, bottom: true }
    }

    /// The size a window would be given if it opened now, or none when it may choose its own.
    pub fn first_size(&self, new: &NewWindow) -> Option<Size> {
        place_of(new.state, &self.screens[&self.opens_on(new)].output).map(Rect::size)
    }

    /// The windows in lists, the one in use last at the end. The switcher shows them from there.
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.history.iter().filter_map(|id| self.windows.get(id))
    }

    /// Every window, also those in no list, in the order of their numbers.
    pub fn all_windows(&self) -> impl Iterator<Item = &Window> {
        self.windows.values()
    }

    /// The window that has the focus.
    pub fn focus(&self) -> Option<WindowId> {
        self.focus
    }

    /// What windows may cover when they are maximized, on the desktop.
    pub fn work_area(&self, output: OutputId) -> Option<Rect> {
        self.output(output).map(Output::work_area)
    }
}

/// Where a new window asked to be.
fn wanted(new: &NewWindow) -> Option<Rect> {
    new.place.map(|at| Rect::new(at.x, at.y, new.size.width, new.size.height))
}

/// Where a window is because of what it is, or none when it is where the user put it.
fn place_of(state: WindowState, output: &Output) -> Option<Rect> {
    let area = output.work_area();
    let half = (area.width / 2.).floor();
    match state {
        WindowState { fullscreen: true, .. } => Some(output.rect),
        WindowState { maximized: true, .. } => Some(area),
        WindowState { tile: Some(Tile::Left), .. } => Some(Rect { width: half, ..area }),
        WindowState { tile: Some(Tile::Right), .. } => {
            Some(Rect { x: area.x + half, width: area.width - half, ..area })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Insets, Point};

    fn screen() -> (Desktop, WindowId) {
        let mut desktop = Desktop::new();
        desktop.apply(Command::SetOutputs(vec![Output {
            id: OutputId::new(1).unwrap(),
            rect: Rect::new(0., 0., 1920., 1080.),
            reserved: Insets { top: 32., ..Default::default() },
            notch: None,
        }]));
        (desktop, WindowId::new(1).unwrap())
    }

    fn window(id: WindowId) -> NewWindow {
        NewWindow {
            id,
            output: None,
            place: None,
            parent: None,
            size: Size::new(800., 600.),
            min_size: Size::default(),
            max_size: None,
            state: WindowState::default(),
            focus: true,
            listed: true,
        }
    }

    #[test]
    fn a_new_window_opens_in_the_middle_of_the_work_area_with_the_focus() {
        let (mut desktop, id) = screen();
        let changes = desktop.apply(Command::AddWindow(window(id)));
        assert!(changes.contains(&Change::Focus(Some(id))));
        assert_eq!(desktop.window(id).unwrap().rect, Rect::new(560., 256., 800., 600.));
        assert!(desktop.apply(Command::ActivateWindow(WindowId::new(7).unwrap())).is_empty());
    }

    #[test]
    fn a_window_that_asks_for_a_place_gets_it() {
        let (mut desktop, id) = screen();
        let place = Some(Point::new(1600., 1000.));
        desktop.apply(Command::AddWindow(NewWindow { place, listed: false, ..window(id) }));
        let window = desktop.window(id).unwrap();
        assert_eq!((window.rect, window.listed), (Rect::new(1600., 1000., 800., 600.), false));
    }

    #[test]
    fn new_limits_change_the_limits_and_no_size() {
        let (mut desktop, id) = screen();
        desktop.apply(Command::AddWindow(window(id)));
        let rect = desktop.window(id).unwrap().rect;
        let limits = |window| Command::SetLimits {
            window,
            min_size: Size::new(900., 700.),
            max_size: Some(Size::new(1000., 800.)),
        };
        assert_eq!(desktop.apply(limits(id)), [Change::Window(id)]);
        let window = desktop.window(id).unwrap();
        assert_eq!((window.min_size, window.max_size), (Size::new(900., 700.), Some(Size::new(1000., 800.))));
        assert_eq!(window.rect, rect);
        assert!(desktop.apply(limits(id)).is_empty());
        assert!(desktop.apply(limits(WindowId::new(7).unwrap())).is_empty());
    }

    #[test]
    fn a_window_that_becomes_a_dialog_later_is_in_front_of_its_parent_without_the_focus() {
        let (mut desktop, dialog) = screen();
        let parent = WindowId::new(2).unwrap();
        desktop.apply(Command::AddWindow(window(dialog)));
        desktop.apply(Command::AddWindow(window(parent)));
        let rect = desktop.window(dialog).unwrap().rect;
        let set = Command::SetParent { window: dialog, parent: Some(parent) };
        let workspace = desktop.window(parent).unwrap().workspace;
        assert_eq!(desktop.apply(set.clone()), [Change::Window(dialog), Change::Stacking(workspace)]);
        assert_eq!(desktop.workspaces(OutputId::new(1).unwrap()).next().unwrap().windows, [parent, dialog]);
        assert_eq!((desktop.window(dialog).unwrap().rect, desktop.focus()), (rect, Some(parent)));
        assert!(desktop.apply(set).is_empty());
        let free = Command::SetParent { window: dialog, parent: None };
        assert_eq!(desktop.apply(free), [Change::Window(dialog)]);
        assert_eq!(desktop.window(dialog).unwrap().parent, None);
    }

    #[test]
    fn a_circle_of_parents_is_not_taken_and_an_unknown_parent_is_none() {
        let (mut desktop, a) = screen();
        let (b, c, gone) = (WindowId::new(2).unwrap(), WindowId::new(3).unwrap(), WindowId::new(9).unwrap());
        desktop.apply(Command::AddWindow(window(a)));
        desktop.apply(Command::AddWindow(NewWindow { parent: Some(a), ..window(b) }));
        desktop.apply(Command::AddWindow(NewWindow { parent: Some(b), ..window(c) }));
        for parent in [a, b, c] {
            assert!(desktop.apply(Command::SetParent { window: a, parent: Some(parent) }).is_empty());
        }
        assert_eq!(desktop.window(a).unwrap().parent, None);
        assert!(desktop.apply(Command::SetParent { window: gone, parent: Some(a) }).is_empty());
        assert_eq!(desktop.apply(Command::SetParent { window: c, parent: Some(gone) }), [Change::Window(c)]);
        assert_eq!(desktop.window(c).unwrap().parent, None);
        let d = WindowId::new(4).unwrap();
        desktop.apply(Command::AddWindow(NewWindow { parent: Some(gone), ..window(d) }));
        assert_eq!(desktop.window(d).unwrap().parent, None);
    }
}
