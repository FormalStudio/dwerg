use std::collections::BTreeMap;

use crate::{
    Insets, NewWindow, Output, OutputId, Rect, Size, Tile, Window, WindowId, WindowState, Workspace, WorkspaceId,
};

/// Everything that can happen to the desktop.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A display was connected, or has another size, place or edge.
    SetOutput(Output),
    /// A display is gone. Its windows move.
    RemoveOutput(OutputId),
    /// A window has its first picture.
    AddWindow(NewWindow),
    /// A window is gone.
    RemoveWindow(WindowId),
    /// Focus and raise a window, and go where it is.
    ActivateWindow(WindowId),
    /// Show a workspace on its output.
    ActivateWorkspace(WorkspaceId),
    /// Put a window on a workspace that exists.
    MoveToWorkspace {
        /// The window.
        window: WindowId,
        /// Where it goes.
        workspace: WorkspaceId,
    },
    /// Put a window on a new workspace in front of another one.
    MoveToNewWorkspace {
        /// The window.
        window: WindowId,
        /// The workspace that will be the next one.
        before: WorkspaceId,
    },
    /// The user moved or resized a window, or it took another size by itself.
    SetRect {
        /// The window.
        window: WindowId,
        /// Its new place and size.
        rect: Rect,
    },
    /// Make a window something else.
    SetState {
        /// The window.
        window: WindowId,
        /// All of what it is from now on.
        state: WindowState,
    },
    /// Put a window at an edge of the work area.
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
    /// An output is new or different.
    Output(OutputId),
    /// An output is gone.
    OutputRemoved(OutputId),
    /// A workspace is new, or has another place, or came to the front or left it.
    Workspace(WorkspaceId),
    /// A workspace is gone.
    WorkspaceRemoved(WorkspaceId),
    /// A window is new, or its place, state or workspace is different.
    Window(WindowId),
    /// A window is gone.
    WindowRemoved(WindowId),
    /// Another window has the focus, or none.
    Focus(Option<WindowId>),
    /// The order of a workspace's windows is different.
    Stacking(WorkspaceId),
}

/// What an output shows at rest. The numbers are the stops of the overview's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The desktop.
    Desktop = 0,
    /// The overview with window previews.
    Windows = 1,
    /// The overview with the app grid.
    Apps = 2,
}

/// Where things are on an output in one [`View`], in the output's own coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// The background of each workspace, with the first one first.
    pub workspaces: Vec<(WorkspaceId, Rect)>,
    /// Every window on those, the lowest first.
    pub windows: Vec<(WindowId, Rect)>,
    /// The room for the dash, which is centred in it.
    pub dash: Rect,
    /// The room for the search entry.
    pub search: Rect,
    /// The room for the app grid.
    pub grid: Rect,
}

/// The one model of outputs, workspaces and windows.
#[derive(Clone, Debug, Default)]
pub struct Desktop {
    outputs: BTreeMap<OutputId, (Output, WorkspaceId)>,
    workspaces: Vec<Workspace>,
    windows: BTreeMap<WindowId, Window>,
    /// The window in use last comes last.
    history: Vec<WindowId>,
    last_workspace: u32,
}

impl Desktop {
    /// Without outputs or windows.
    pub fn new() -> Self {
        Self::default()
    }

    /// Does what the command says and tells what is different. A command that names something that is gone changes
    /// nothing.
    pub fn apply(&mut self, command: Command) -> Vec<Change> {
        let mut changes = Vec::new();
        match command {
            Command::SetOutput(output) => self.set_output(output, &mut changes),
            Command::AddWindow(new) => self.add_window(new, &mut changes),
            Command::RemoveWindow(id) => {
                if self.windows.remove(&id).is_some() {
                    self.workspaces.iter_mut().for_each(|w| w.windows.retain(|w| *w != id));
                    let focused = self.focus() == Some(id);
                    self.history.retain(|w| *w != id);
                    changes.push(Change::WindowRemoved(id));
                    if focused {
                        changes.push(Change::Focus(self.focus()));
                    }
                }
            }
            Command::ActivateWindow(id) => self.activate(id, &mut changes),
            Command::SetRect { window, rect } => {
                if let Some(w) = self.windows.get_mut(&window).filter(|w| w.rect != rect) {
                    w.rect = rect;
                    changes.push(Change::Window(window));
                }
            }
            Command::SetLimits { window, min_size, max_size } => {
                let limits = (min_size, max_size);
                if let Some(w) = self.windows.get_mut(&window).filter(|w| (w.min_size, w.max_size) != limits) {
                    (w.min_size, w.max_size) = limits;
                    changes.push(Change::Window(window));
                }
            }
            Command::SetParent { window, parent } => self.set_parent(window, parent, &mut changes),
            Command::RemoveOutput(_)
            | Command::ActivateWorkspace(_)
            | Command::MoveToWorkspace { .. }
            | Command::MoveToNewWorkspace { .. }
            | Command::SetState { .. }
            | Command::Tile { .. } => {}
        }
        changes
    }

    fn set_output(&mut self, output: Output, changes: &mut Vec<Change>) {
        let id = output.id;
        if let Some((known, _)) = self.outputs.get_mut(&id) {
            if *known != output {
                *known = output;
                changes.push(Change::Output(id));
            }
            return;
        }
        self.last_workspace += 1;
        let Some(workspace) = WorkspaceId::new(self.last_workspace) else { return };
        self.workspaces.push(Workspace { id: workspace, output: id, windows: Vec::new() });
        self.outputs.insert(id, (output, workspace));
        changes.extend([Change::Output(id), Change::Workspace(workspace)]);
    }

    fn add_window(&mut self, new: NewWindow, changes: &mut Vec<Change>) {
        let output = new.output.or_else(|| self.outputs.keys().next().copied());
        let Some((output, workspace)) = output.and_then(|id| self.outputs.get(&id)) else { return };
        let (area, workspace) = (output.rect.inset(output.reserved), *workspace);
        self.windows.insert(
            new.id,
            Window {
                id: new.id,
                workspace,
                parent: new.parent.filter(|parent| self.windows.contains_key(parent)),
                state: new.state,
                rect: new.place.map_or_else(
                    || area.centered(new.size),
                    |at| Rect::new(at.x, at.y, new.size.width, new.size.height),
                ),
                restore: None,
                min_size: new.min_size,
                max_size: new.max_size,
                listed: new.listed,
            },
        );
        if let Some(w) = self.workspaces.iter_mut().find(|w| w.id == workspace) {
            w.windows.push(new.id);
        }
        changes.push(Change::Window(new.id));
        if new.focus {
            self.activate(new.id, changes);
        } else {
            self.history.insert(0, new.id);
        }
    }

    fn set_parent(&mut self, id: WindowId, parent: Option<WindowId>, changes: &mut Vec<Change>) {
        let parent = parent.filter(|parent| self.windows.contains_key(parent));
        let above = |id: &WindowId| self.windows.get(id).and_then(|w| w.parent);
        if std::iter::successors(parent, above).any(|ancestor| ancestor == id) {
            return;
        }
        let to = parent.and_then(|parent| self.windows.get(&parent)).map(|parent| parent.workspace);
        let Some(window) = self.windows.get_mut(&id).filter(|w| w.parent != parent) else { return };
        window.parent = parent;
        changes.push(Change::Window(id));
        let (Some(parent), Some(to)) = (parent, to) else { return };
        let from = std::mem::replace(&mut window.workspace, to);
        let place = |list: &Workspace, id| list.windows.iter().position(|w| *w == id);
        let Some(list) = self.workspaces.iter().find(|w| w.id == to) else { return };
        if place(list, id) > place(list, parent) {
            return;
        }
        for list in &mut self.workspaces {
            if list.id == from || list.id == to {
                list.windows.retain(|w| *w != id);
                changes.push(Change::Stacking(list.id));
            }
            if let Some(at) = place(list, parent) {
                list.windows.insert(at + 1, id);
            }
        }
    }

    fn activate(&mut self, id: WindowId, changes: &mut Vec<Change>) {
        let Some(window) = self.windows.get(&id).filter(|_| self.focus() != Some(id)) else { return };
        if let Some(w) = self.workspaces.iter_mut().find(|w| w.id == window.workspace) {
            w.windows.retain(|w| *w != id);
            w.windows.push(id);
            changes.push(Change::Stacking(w.id));
        }
        self.history.retain(|w| *w != id);
        self.history.push(id);
        changes.push(Change::Focus(Some(id)));
    }

    /// An output.
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs.get(&id).map(|(output, _)| output)
    }

    /// All outputs.
    pub fn outputs(&self) -> impl Iterator<Item = &Output> {
        self.outputs.values().map(|(output, _)| output)
    }

    /// The workspace an output shows.
    pub fn active_workspace(&self, output: OutputId) -> Option<WorkspaceId> {
        self.outputs.get(&output).map(|(_, workspace)| *workspace)
    }

    /// The workspaces of an output, in their order.
    pub fn workspaces(&self, output: OutputId) -> impl Iterator<Item = &Workspace> {
        self.workspaces.iter().filter(move |w| w.output == output)
    }

    /// A window.
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    /// All windows, also those in no list, the one in use last at the end. The switcher shows them from there.
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.history.iter().filter_map(|id| self.windows.get(id))
    }

    /// The window that has the focus.
    pub fn focus(&self) -> Option<WindowId> {
        self.history.last().copied()
    }

    /// What windows may cover when they are maximized, on the desktop.
    pub fn work_area(&self, output: OutputId) -> Option<Rect> {
        self.output(output).map(|output| output.rect.inset(output.reserved))
    }

    /// Where everything on an output is in a view. Answers for an output that is gone with nothing.
    pub fn placement(&self, output: OutputId, _view: View) -> Placement {
        let Some(on) = self.output(output) else { return Placement::default() };
        let local = |r: Rect| Rect::new(r.x - on.rect.x, r.y - on.rect.y, r.width, r.height);
        let screen = local(on.rect);
        Placement {
            workspaces: self.workspaces(output).map(|w| (w.id, screen)).collect(),
            windows: self
                .workspaces(output)
                .flat_map(|w| &w.windows)
                .filter_map(|id| self.window(*id))
                .map(|w| (w.id, local(w.rect)))
                .collect(),
            dash: screen.inset(Insets { top: screen.height * 0.84, bottom: 12., ..Default::default() }),
            search: screen.inset(Insets { top: on.reserved.top + 12., ..Default::default() }),
            grid: screen.inset(on.reserved),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Point, Size};

    fn screen() -> (Desktop, WindowId) {
        let mut desktop = Desktop::new();
        desktop.apply(Command::SetOutput(Output {
            id: OutputId::new(1).unwrap(),
            rect: Rect::new(0., 0., 1920., 1080.),
            reserved: Insets { top: 32., ..Default::default() },
            notch: None,
        }));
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
