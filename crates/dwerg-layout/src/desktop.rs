use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Arc,
};

use crate::{
    Arrangement, Ask, Displays, Edges, Given, Layout, Level, Memory, NewWindow, Output, OutputId, Over, Place, Point,
    Rect, Rules, Size, Tile, Window, WindowId, WindowState, Workspace, WorkspaceId,
    homes::Homes,
    laid::{Anchor, Held, Laid, Pulling},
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
    /// A window has its first picture and is one of those that are waited for ([`Desktop::returning`]). It gets the
    /// workspace, state, place and turn that one had, and the focus if nothing that was used later has it. When that one is
    /// not waited for any more, or the window is a dialog or in no list, it is a new one.
    ///
    /// The wait for one that does not come ends with [`Command::LetGo`].
    ReturnWindow {
        /// The one that is waited for.
        awaited: WindowId,
        /// The window, with a number of its own.
        window: NewWindow,
    },
    /// A window is gone. Its dialogs stay, without a parent.
    RemoveWindow(WindowId),
    /// A window of the last session is waited for no longer. Changes nothing for one that is there.
    LetGo(WindowId),
    /// Focus and raise a window with its dialogs, and go where it is. It is minimized no longer. Changes nothing for one
    /// that takes no focus.
    ActivateWindow(WindowId),
    /// Give the focus to a window where it lies, or to none until another one is used. Changes nothing for one that
    /// takes none or that nobody sees.
    Focus(Option<WindowId>),
    /// Put a window in front with its dialogs. The focus stays where it is.
    Raise(WindowId),
    /// Put a window with its family back under these, which [`Desktop::above`] said were over it before it came to the front.
    /// Changes nothing when it is under all of them already.
    Lower {
        /// The first window of the family.
        window: WindowId,
        /// What was over it.
        under: Vec<WindowId>,
    },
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
    /// Take a window in the hand, or let go of it.
    ///
    /// One in the hand has its own size and lies over the others, and [`Command::SetRect`] moves it wherever it was and
    /// without another workspace. The room it had stays open. [`Command::Put`] sets it down. Letting go without that puts
    /// everything back.
    Hold(Option<WindowId>),
    /// Put a window with its parent and dialogs somewhere, from the hand or not. It is neither maximized nor fullscreen
    /// any longer.
    Put {
        /// The window.
        window: WindowId,
        /// The workspace.
        on: WorkspaceId,
        /// Where on it.
        spot: Spot,
    },
    /// Give a workspace a layout, or none for that of the settings. Windows go where they were when it was in use here
    /// last.
    SetLayout {
        /// The workspace.
        workspace: WorkspaceId,
        /// The user's choice.
        layout: Option<&'static dyn Layout>,
    },
    /// Let another layout go on where that of a workspace stops, as when a plugin is gone, with the arrangement that is
    /// on the screen. No window moves. It lasts until the workspace is to have another layout, or its own takes over
    /// again in the same way. Changes nothing between free windows and those that are laid out.
    TakeOver {
        /// The workspace.
        workspace: WorkspaceId,
        /// Who goes on.
        layout: &'static dyn Layout,
    },
    /// The late answer of a layout that was asked before. Changes nothing when anything happened since then that it does
    /// not know of.
    Arrange {
        /// The workspace, [`Field::workspace`](crate::Field::workspace).
        workspace: WorkspaceId,
        /// What it answers, [`Field::question`](crate::Field::question).
        question: u32,
        /// The windows' places. Made usable like any answer of a layout.
        arrangement: Arrangement,
        /// The window that gets the focus. It does not while the focus is on another workspace.
        focus: Option<WindowId>,
    },
    /// Say whether a window floats where windows are laid out. While it does its leaf stays, so it can go back.
    SetFloating {
        /// The window.
        window: WindowId,
        /// Whether it does.
        floats: bool,
    },
    /// Ask the layout for something. Changes nothing for a window that floats or lies free.
    Ask {
        /// The window.
        window: WindowId,
        /// What.
        ask: Ask,
    },
    /// Move borders of a window that has a place in an arrangement. [`Desktop::pulled`] says who else changes its size.
    /// Until [`Command::EndPull`] the same place of the pointer always gives the same sizes, whatever was between, and the
    /// edge of a column that is not pulled stays where it is, also where its strip could not rest.
    Pull {
        /// The window.
        window: WindowId,
        /// One of its sides, or two that meet.
        sides: Edges,
        /// Where they are to be on the desktop.
        to: Point,
    },
    /// The user let go of the border. A strip that stands where it cannot rest goes back.
    EndPull,
    /// Use a window because a button or a finger was put down on it. It stays behind those that cover it, and until
    /// [`Command::EndPress`] its strip stays where it is, also when the window is not whole in the picture.
    Press(WindowId),
    /// All buttons and fingers are up.
    EndPress,
    /// Have a strip stand here while a hand is down that has a window over it, also where it cannot rest. The focus stays,
    /// and [`Command::EndPress`] takes the strip back.
    Drift {
        /// The workspace.
        workspace: WorkspaceId,
        /// What [`Scroll::view`](crate::Scroll::view) is to be. It goes no farther than the ends of the strip.
        to: f64,
    },
    /// Move a strip to the resting place nearest to a [`Scroll::view`](crate::Scroll::view). The focus stays with its
    /// window if that is still whole in the picture, and else goes to the nearest column that is.
    Scroll {
        /// The workspace.
        workspace: WorkspaceId,
        /// Where to.
        to: f64,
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
    /// A dialog has to be answered before its parent can be used again, or not any more.
    SetModal {
        /// The dialog.
        window: WindowId,
        /// See [`Window::modal`].
        modal: bool,
    },
}

/// Where a window is put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// Where it lies in the hand, or the place of its own that it had. Where windows are laid out it floats there.
    Own,
    /// At an edge or in a corner, among free windows only.
    Edge(Tile),
    /// Into the arrangement. Among free windows only those beside a tile and in the place of one mean something.
    At(Place),
}

/// What a [`Command`] changed. The new state is read from the [`Desktop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// An output is new or different, or it became the primary one or stopped being that, or its dash has another size.
    Output(OutputId),
    /// An output is gone.
    OutputRemoved(OutputId),
    /// A workspace is new, or has another place or layout, or came to the front or left it.
    Workspace(WorkspaceId),
    /// A workspace is gone.
    WorkspaceRemoved(WorkspaceId),
    /// A window is new, or its state, workspace, parent, limits, [`Desktop::tiled`], [`Desktop::tile`] or
    /// [`Desktop::attached_to`] are different, and maybe its place.
    Window(WindowId),
    /// Nothing but a window's place or size is different, as with every step of a drag.
    Place(WindowId),
    /// A window is gone.
    WindowRemoved(WindowId),
    /// Another window has the focus, or none.
    Focus(Option<WindowId>),
    /// Its windows are in another order, are not the same ones, or one has another [`Desktop::level`] or
    /// [`Desktop::is_over_panel`], or went or came back with the window it is a dialog of. Also when one is over or under
    /// windows of other workspaces only, as [`Desktop::stacked_with`] has them.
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
    pub(crate) history: Vec<WindowId>,
    pub(crate) focus: Option<WindowId>,
    /// The output in use.
    pub(crate) current: OutputId,
    /// The primary output when the workspaces were last shared out.
    pub(crate) led: OutputId,
    pub(crate) rules: Rules,
    pub(crate) next_workspace: NonZeroU32,
    /// How each workspace is laid out, as of the last command.
    pub(crate) laid: BTreeMap<WorkspaceId, Arc<Laid>>,
    pub(crate) held: Option<Held>,
    pub(crate) pulling: Option<Pulling>,
    /// The column that a hand is down on.
    pub(crate) pressing: Option<Anchor>,
    /// The output that [`OutputId::UNSEEN`] stands for.
    pub(crate) unseen: OutputId,
    pub(crate) homes: Homes,
    /// Whether nothing happens in truth, and somebody only wants to know what would be.
    pub(crate) imagined: bool,
    /// How many windows were opened or came to a workspace.
    pub(crate) opened: u32,
    /// Those of the windows that are waited for.
    pub(crate) awaited: BTreeSet<WindowId>,
    /// What this goes on from with the first output or window.
    pub(crate) memory: Option<Arc<Memory>>,
}

impl Default for Desktop {
    fn default() -> Self {
        Self::new()
    }
}

fn sized(rect: Rect, size: Size) -> Rect {
    Rect { width: size.width.max(0.), height: size.height.max(0.), ..rect }
}

impl Desktop {
    /// Without outputs or windows.
    pub fn new() -> Self {
        let unseen = OutputId::UNSEEN;
        let output = Output {
            id: unseen,
            rect: Rect::new(0., 0., 1920., 1080.),
            reserved: Default::default(),
            bar: Default::default(),
            notch: None,
        };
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
            laid: BTreeMap::new(),
            held: None,
            pulling: None,
            pressing: None,
            unseen,
            homes: Homes::default(),
            imagined: false,
            opened: 0,
            awaited: BTreeSet::new(),
            memory: None,
        };
        desktop.share_out();
        desktop.settle(&desktop.clone());
        desktop
    }

    /// Does what the command says and tells what is different. A command that names something that is gone changes
    /// nothing.
    pub fn apply(&mut self, command: Command) -> Vec<Change> {
        if let Some(memory) = self.memory.take_if(|_| !matches!(command, Command::SetRules(_))) {
            return self.go_on(&memory, command);
        }
        // What a window chose in the hand is its size also where it goes back to.
        if let Command::SetSize { window, size } = command
            && let Some(held) = self.held.as_mut().filter(|held| held.window == window)
        {
            held.rect = sized(held.rect, size);
            held.given = held.given.map(|given| Given { place: sized(given.place, size), ..given });
        }
        if let Some((window, rect)) = self.only_place(&command) {
            let moved = self.windows.get(&window).is_some_and(|w| w.restore.is_none() && w.rect != rect);
            let given = self.given_after(&command, window);
            let change = moved.then(|| self.move_to(window, rect, given)).map(|()| Change::Place(window));
            return change.into_iter().collect();
        }
        let before = self.clone();
        // The place that the user gave it is on the desktop, and not in the output it was on.
        let by_hand = match command {
            Command::SetRect { window, .. } => Some(window),
            Command::Put { window, spot: Spot::Own, .. } => Some(window).filter(|id| self.is_held(*id)),
            _ => None,
        };
        let displays = matches!(command, Command::SetOutputs(_));
        match command {
            Command::SetRules(rules) => self.set_rules(rules),
            Command::SetOutputs(outputs) => {
                self.set_outputs(outputs);
                self.workspaces_return(&before);
            }
            Command::SetOutput(output) => {
                if let Some(screen) = self.screens.get_mut(&output.id).filter(|_| output.id != OutputId::UNSEEN) {
                    screen.output = output;
                }
            }
            Command::AddWindow(new) => self.add_window(new),
            Command::ReturnWindow { awaited, window } => self.return_window(awaited, window),
            Command::LetGo(id) if self.is_there(id) => {}
            Command::RemoveWindow(id) | Command::LetGo(id) => {
                self.windows.remove(&id);
                if self.awaited.remove(&id) && self.awaited.is_empty() {
                    self.focus_was_last();
                }
                self.raised.retain(|w| *w != id);
                self.history.retain(|w| *w != id);
                self.held = self.held.take().filter(|held| held.window != id);
                for dialog in self.windows.values_mut().filter(|w| w.parent == Some(id)) {
                    dialog.parent = None;
                }
            }
            Command::ActivateWindow(id) => self.activate(id),
            Command::Focus(None) => {
                self.focus_was_last();
                self.focus = None;
            }
            Command::Focus(Some(id)) => self.use_there(id),
            Command::Raise(id) => self.raise(id),
            Command::Lower { window, under } => self.lower(window, &under),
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
            Command::SetSize { window, size } => {
                if let Some(w) = self.windows.get(&window).filter(|w| w.restore.is_none()) {
                    let rect = sized(w.rect, size);
                    self.move_to(window, rect, self.given_after(&command, window));
                }
            }
            Command::SetState { window, state } => drop(self.windows.entry(window).and_modify(|w| w.state = state)),
            Command::Hold(window) => self.hold(window),
            Command::Put { window, on, spot } => self.put(window, on, spot),
            Command::SetLayout { workspace, layout } => self.choose_layout(workspace, layout),
            Command::TakeOver { workspace, layout } => self.take_over(workspace, layout),
            Command::Arrange { workspace, question, arrangement, focus } => {
                self.answer(workspace, question, arrangement, focus);
            }
            Command::SetFloating { window, floats } => {
                self.windows.entry(window).and_modify(|w| w.floats = Some(floats));
            }
            Command::Ask { window, ask } => self.ask(window, ask),
            Command::Pull { window, sides, to } => self.pull(window, sides, to),
            Command::EndPull => self.pulling = None,
            Command::Press(id) => self.press(id),
            Command::EndPress => self.pressing = None,
            Command::Drift { workspace, to } => self.drift(workspace, to),
            Command::Scroll { workspace, to } => self.scroll(workspace, to),
            Command::SetLimits { window, min_size, max_size } => {
                if let Some(w) = self.windows.get_mut(&window) {
                    (w.min_size, w.max_size) = (min_size, max_size);
                }
            }
            Command::SetParent { window, parent } => self.set_parent(window, parent),
            Command::SetModal { window, modal } => drop(self.windows.entry(window).and_modify(|w| w.modal = modal)),
        }
        self.share_out();
        if displays {
            self.go_home(&before);
            // Those that left may have been the last ones there.
            self.share_out();
        }
        self.follow_outputs(&before, by_hand);
        self.settle(&before);
        self.changes_since(&before)
    }

    /// The new place of a window when a command changes nothing else. One under the pointer moves with every event, so
    /// that is done without a look at the rest of the desktop.
    fn only_place(&self, command: &Command) -> Option<(WindowId, Rect)> {
        let (id, rect, stays) = match *command {
            Command::SetRect { window, rect } => {
                let on = self.output_of(self.windows.get(&window)?.workspace);
                let stays = self.is_held(window) || self.output_at(rect).is_none_or(|output| output == on);
                (window, rect, stays)
            }
            Command::SetSize { window, size } => {
                (window, Rect { width: size.width, height: size.height, ..self.windows.get(&window)?.rect }, true)
            }
            _ => return None,
        };
        let rect = Rect { width: rect.width.max(0.), height: rect.height.max(0.), ..rect };
        // What is attached to it comes along, and it stays in the middle of what it is attached to.
        if self.attached_to(id).is_some() || self.windows.keys().any(|other| self.attached_to(*other) == Some(id)) {
            return None;
        }
        if self.on_an_output(id, rect) != rect {
            return None;
        }
        // A dialog that goes along with a window is not left where nobody sees it.
        let window = self.windows.get(&id)?;
        let seen = || self.beside_shown(window, self.laid_out_parent(id), rect) == rect;
        (stays && (window.over.is_none() || self.is_held(id) || seen())).then_some((id, rect))
    }

    /// Makes everything true again that is always true.
    pub(crate) fn settle(&mut self, before: &Self) {
        let follow: Vec<_> = self.windows.keys().copied().filter(|id| self.is_sticky(*id)).collect();
        for id in follow {
            if let Some(output) = self.windows.get(&id).map(|w| self.output_of(w.workspace)) {
                let active = self.screens[&output].active;
                self.windows.entry(id).and_modify(|w| w.workspace = active);
            }
        }
        // Before the arrangements, where a strip follows the use.
        if self.focus.is_some_and(|focus| !self.is_visible(focus)) {
            self.focus_last();
        }
        if let Some((focus, dialog)) = self.focus.map(|focus| (focus, self.answers_for(focus)))
            && dialog != focus
        {
            self.set_focus(dialog);
        }
        if let Some(window) = self.focus.and_then(|focus| self.windows.get(&focus)) {
            self.current = self.output_of(window.workspace);
        }
        self.lay_out(before);
        let ids: Vec<_> = self.windows.keys().copied().collect();
        // Before any window has its new place. A dialog whose window has no place any more goes with that one first.
        for id in &ids {
            let leaves = |over: Over| self.is_tiled(over.window) && !self.waits(*id, over);
            if let (Some(parent), Some(dialog)) = (self.laid_out_parent(*id), self.windows.get(id))
                && dialog.over.is_none_or(|over| over.window != parent.id && leaves(over))
            {
                let over = Over::new(parent, dialog.restore.unwrap_or(dialog.rect));
                self.windows.entry(*id).and_modify(|dialog| dialog.over = Some(over));
            }
        }
        // In their order, for another primary output has workspaces move as well.
        let rects = |desktop: &Self| desktop.outputs().map(|output| (output.id, output.rect)).collect::<Vec<_>>();
        let same_outputs = rects(before) == rects(self);
        for id in ids.iter().copied() {
            let place = self.place_of(id);
            // Out of an arrangement for as long as it is minimized, it is where it was, and is told no size.
            let waits = place.is_none() && !self.is_shown(id) && self.has_leaf(id);
            let own = self.windows.get(&id).map(|window| window.restore.unwrap_or(window.rect)).unwrap_or_default();
            let (put, own) = (own, self.on_an_output(id, own));
            let on = self.windows.get(&id).map(|window| self.output_of(window.workspace)).unwrap_or(OutputId::UNSEEN);
            let output = self.screens.get(&on).map(|screen| screen.output.rect).filter(|_| put != own && !same_outputs);
            let Some(window) = self.windows.get_mut(&id).filter(|_| !waits) else { continue };
            match place {
                Some(place) => {
                    window.restore.get_or_insert(window.rect);
                    window.rect = place;
                }
                None => {
                    (window.rect, window.restore) = (own, None);
                    if let Some(output) = output {
                        let place = Rect { x: put.x - output.x, y: put.y - output.y, ..put };
                        // The one that nobody sees stands for the last that somebody saw.
                        let output_id = if on == OutputId::UNSEEN { self.unseen } else { on };
                        window.given.get_or_insert(Given { place, output: output_id, size: output.size() });
                    }
                }
            }
        }
        let goes_along = |w: &&Window| w.over.is_some() || self.attached_to(w.id).is_some();
        let mut dialogs: Vec<_> = self.windows.values().filter(goes_along).map(|w| w.id).collect();
        dialogs.sort_by_key(|id| self.lineage(*id).count());
        dialogs.into_iter().for_each(|id| self.go_along(id));
        let stacked: Vec<_> = self.workspaces.iter().map(|w| self.stacked(w.id)).collect();
        for (workspace, windows) in self.workspaces.iter_mut().zip(stacked) {
            workspace.windows = windows;
        }
        self.note_shown();
    }

    /// The window that a dialog goes along with. One that the user keeps in sight goes with none, and neither do its own.
    fn laid_out_parent(&self, id: WindowId) -> Option<&Window> {
        let on = self.windows.get(&id)?.workspace;
        let is_laid = |over: &Window| over.id != id && over.workspace == on && self.is_tiled(over.id);
        let kept = |window: &Window| window.state.sticky || window.state.level != Level::Normal;
        self.lineage(id).find(|window| is_laid(window) || kept(window)).filter(|window| is_laid(window))
    }

    /// The window that a modal dialog lies in the middle of, wherever that one is.
    pub fn attached_to(&self, id: WindowId) -> Option<WindowId> {
        let dialog = self.windows.get(&id).filter(|dialog| dialog.modal && !self.rules.detached)?;
        let parent = self.windows.get(&dialog.parent?)?;
        (parent.standing.is_listed() && parent.workspace == dialog.workspace).then_some(parent.id)
    }

    /// The window that one is a part of: itself, or for a dialog the window that it and all between them are attached to.
    pub fn whole_of(&self, id: WindowId) -> WindowId {
        std::iter::successors(Some(id), |id| self.attached_to(*id)).last().unwrap_or(id)
    }

    /// What a window covers with the dialogs that are attached to it, wherever those reach out of it.
    pub fn extent(&self, id: WindowId) -> Option<Rect> {
        let own = self.windows.get(&id)?.rect;
        let dialogs = self.windows.keys().filter(|other| self.whole_of(**other) == id && self.is_shown(**other));
        Some(dialogs.filter_map(|dialog| self.windows.get(dialog)).fold(own, |all, dialog| all.around(dialog.rect)))
    }

    /// The dialog that has to be answered before a window can be used, or the window.
    fn answers_for(&self, mut id: WindowId) -> WindowId {
        let asks = |other: &WindowId, id| {
            let window = self.windows.get(other).filter(|window| window.modal && window.standing.takes_focus());
            window.is_some_and(|window| window.parent == Some(id)) && self.is_visible(*other)
        };
        // Parents make no circle.
        while let Some(dialog) = self.raised.iter().rfind(|other| asks(other, id)) {
            id = *dialog;
        }
        id
    }

    /// Whether a dialog stays as it is for now, since it or the window it goes along with is not shown or in the hand.
    fn waits(&self, id: WindowId, over: Over) -> bool {
        !self.is_shown(id) || self.is_held(id) || self.is_held(over.window)
    }

    /// The place of a dialog by that of the window it goes along with.
    fn beside(&self, dialog: &Window, over: Over) -> Rect {
        let own = dialog.restore.unwrap_or(dialog.rect);
        let parent = self.windows.get(&over.window).filter(|parent| parent.workspace == dialog.workspace);
        parent.map_or(own, |parent| over.place(parent, own.size()))
    }

    /// The place that a window with its own size has, whoever gives it: one that nobody would see is moved to its output. A
    /// dialog has its place by its window, and without a display they all keep theirs.
    fn on_an_output(&self, id: WindowId, place: Rect) -> Rect {
        let Some(window) = self.windows.get(&id).filter(|window| window.over.is_none()) else { return place };
        let on = self.output_of(window.workspace);
        if on == OutputId::UNSEEN || self.screens.values().any(|screen| screen.output.rect.meets(place)) {
            return place;
        }
        place.moved_into(self.screens[&on].output.work_area())
    }

    /// A place for a window of which something is on its output.
    fn seen_at(&self, window: &Window, place: Rect) -> Rect {
        let output = &self.screens[&self.output_of(window.workspace)].output;
        if place.meets(output.rect) { place } else { place.moved_into(output.work_area()) }
    }

    /// Puts a dialog where it belongs by the place of its parent.
    fn go_along(&mut self, id: WindowId) {
        let Some(dialog) = self.windows.get(&id) else { return };
        if let Some(parent) = self.attached_to(id).and_then(|parent| self.windows.get(&parent)) {
            let size = dialog.restore.unwrap_or(dialog.rect).size();
            let place = parent.rect.centered(size);
            let place = Rect { x: place.x.floor(), y: place.y.floor(), ..place };
            let over = self.laid_out_parent(id).map(|with| Over::new(with, place));
            if let Some(dialog) = self.windows.get_mut(&id) {
                *dialog.own() = place;
                (dialog.given, dialog.over) = (None, over);
            }
            return;
        }
        let Some(over) = dialog.over.filter(|over| !self.waits(id, *over)) else { return };
        let place = self.beside(dialog, over);
        let goes_with = self.laid_out_parent(id);
        let over = goes_with.map(|with| if with.id == over.window { over } else { Over::new(with, place) });
        let place = self.beside_shown(dialog, goes_with, place);
        if let Some(dialog) = self.windows.get_mut(&id) {
            *dialog.own() = place;
            (dialog.given, dialog.over) = (None, over);
        }
    }

    /// A place for a dialog that has it in the picture whenever its window is, and beside that one while a strip has it
    /// elsewhere.
    fn beside_shown(&self, dialog: &Window, goes_with: Option<&Window>, place: Rect) -> Rect {
        let area = self.screens[&self.output_of(dialog.workspace)].output.work_area();
        let by = goes_with.map_or(0., |with| with.rect.x - with.rect.moved_into(area).x);
        let shown = self.seen_at(dialog, Rect { x: place.x - by, ..place });
        Rect { x: shown.x + by, ..shown }
    }

    /// Puts a window somewhere else. A dialog then has another distance to the window it goes along with.
    pub(crate) fn move_to(&mut self, id: WindowId, rect: Rect, given: Option<Given>) {
        let over = |over: Over| self.windows.get(&over.window).map(|window| Over::new(window, rect));
        let over = self.windows.get(&id).and_then(|dialog| dialog.over).and_then(over);
        if let Some(window) = self.windows.get_mut(&id) {
            (window.rect, window.given, window.over) = (rect, given, over);
        }
    }

    /// The place that a window goes back to, after a command that moves it. The user gives it another one, and the window
    /// itself has only another size there.
    fn given_after(&self, command: &Command, id: WindowId) -> Option<Given> {
        let Command::SetSize { size, .. } = *command else { return None };
        let given = self.windows.get(&id)?.given?;
        Some(Given { place: sized(given.place, size), ..given })
    }

    pub(crate) fn changes_since(&self, before: &Self) -> Vec<Change> {
        let mut changes = Vec::new();
        let seen = |id: &OutputId| *id != OutputId::UNSEEN;
        for (id, screen) in self.screens.iter().filter(|(id, _)| seen(id)) {
            let is_primary = |desktop: &Self| desktop.primary() == *id;
            if before.screens.get(id).map(|s| &s.output) != Some(&screen.output)
                || is_primary(before) != is_primary(self)
                || before.rules.dash != self.rules.dash
            {
                changes.push(Change::Output(*id));
            }
        }
        let place = |desktop: &Self, workspace: &Workspace| {
            let mut row = desktop.workspaces.iter().filter(|w| w.output == workspace.output);
            let active = desktop.screens.get(&workspace.output).map(|s| s.active);
            let layout = desktop.layout(workspace.id);
            let at = (row.position(|w| w.id == workspace.id), desktop.called(workspace.id));
            (workspace.output, at, active == Some(workspace.id), layout)
        };
        let old = |id: WorkspaceId| before.workspaces.iter().find(|w| w.id == id);
        for workspace in &self.workspaces {
            if old(workspace.id).map(|old| place(before, old)) != Some(place(self, workspace)) {
                changes.push(Change::Workspace(workspace.id));
            }
        }
        for (id, window) in self.windows.iter().filter(|(id, _)| self.is_there(**id)) {
            let told = |desktop: &Self| (desktop.tiled(*id), desktop.tile(*id), desktop.attached_to(*id));
            match before.windows.get(id).filter(|old| old.is_like(window) && told(self) == told(before)) {
                Some(old) if old == window => {}
                Some(_) => changes.push(Change::Place(*id)),
                None => changes.push(Change::Window(*id)),
            }
        }
        let gone = before.windows.keys().filter(|id| before.is_there(**id) && !self.windows.contains_key(id));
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
        let raised =
            |desktop: &Self| desktop.raised.iter().copied().filter(|id| desktop.is_there(*id)).collect::<Vec<_>>();
        if self.raised != before.raised
            && raised(self) != raised(before)
            && !changes.iter().any(|change| matches!(change, Change::Stacking(_)))
            && let Some(front) = self.raised.iter().rfind(|id| self.is_there(**id)).and_then(|id| self.windows.get(id))
        {
            changes.push(Change::Stacking(front.workspace));
        }
        if changes.iter().all(|change| matches!(change, Change::Place(_)))
            && let Some(window) = self.windows.values().find(|window| {
                self.is_there(window.id)
                    && before.windows.contains_key(&window.id)
                    && self.lies_low(window.id) != before.lies_low(window.id)
            })
        {
            changes.push(Change::Stacking(window.workspace));
        }
        if self.focus != before.focus {
            changes.push(Change::Focus(self.focus));
        }
        changes
    }

    fn set_parent(&mut self, id: WindowId, parent: Option<WindowId>) {
        let parent = parent.filter(|parent| self.windows.contains_key(parent));
        let same = self.windows.get(&id).is_none_or(|window| window.parent == parent);
        if same || parent.is_some_and(|parent| self.descends(parent, id)) {
            return;
        }
        self.windows.entry(id).and_modify(|w| w.parent = parent);
        // It lies where it would be shown now, and to its new parent it lies like that.
        if let Some((window, over)) = self.windows.get(&id).and_then(|w| Some((w, w.over?)))
            && !self.is_held(id)
        {
            let place = self.seen_at(window, self.beside(window, over));
            self.windows.entry(id).and_modify(|w| (*w.own(), w.given) = (place, None));
        }
        self.windows.entry(id).and_modify(|w| w.over = None);
        let Some((parent, workspace)) = parent.and_then(|p| self.windows.get(&p)).map(|p| (p.id, p.workspace)) else {
            return;
        };
        self.windows.entry(id).and_modify(|w| w.loose = true);
        let (dialogs, mut others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.raised).into_iter().partition(|other| self.descends(*other, id));
        for dialog in dialogs.iter().filter(|id| self.windows[*id].workspace != workspace) {
            self.homes.forget(*dialog);
        }
        self.move_windows(&dialogs, workspace);
        let was_behind = |others: &[WindowId]| others.iter().position(|other| *other == parent).map(|at| at + 1);
        // In front of the parent, and of the dialogs it has already.
        let at = was_behind(&others).unwrap_or(others.len());
        let at = others[at..].iter().rposition(|other| self.descends(*other, parent)).map_or(at, |last| at + last + 1);
        others.splice(at..at, dialogs);
        self.raised = others;
    }

    pub(crate) fn activate(&mut self, id: WindowId) {
        if self.takes_focus(id) {
            self.raise(id);
        }
        self.go_to(id);
    }

    /// Uses a window where it is among the others.
    pub(crate) fn go_to(&mut self, id: WindowId) {
        let Some(workspace) = self.windows.get(&id).filter(|_| self.takes_focus(id)).map(|w| w.workspace) else {
            return;
        };
        let lineage: Vec<_> = self.lineage(id).map(|w| w.id).collect();
        for id in lineage {
            self.windows.entry(id).and_modify(|w| w.state.minimized = false);
        }
        self.show(workspace);
        self.set_focus(id);
    }

    /// Uses a window where it lies.
    pub(crate) fn use_there(&mut self, id: WindowId) {
        if self.is_visible(id) && self.takes_focus(id) {
            self.set_focus(id);
        }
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

    /// Counts a window as used right after another one.
    pub(crate) fn use_after(&mut self, id: WindowId, other: WindowId) {
        self.history.retain(|w| *w != id);
        let at = self.history.iter().position(|w| *w == other).map_or(0, |at| at + 1);
        self.history.insert(at, id);
        if self.focus == Some(other) {
            self.focus = Some(id);
        }
    }

    fn takes_focus(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|window| window.standing.takes_focus())
    }

    fn set_focus(&mut self, id: WindowId) {
        if self.focus != Some(id) {
            self.focus_was_last();
        }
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
    pub(crate) fn is_in_use(&self, id: WindowId) -> bool {
        self.rules.displays == Displays::Together
            || self.windows.get(&id).is_some_and(|w| self.output_of(w.workspace) == self.current)
    }

    /// Whether a window is in the picture on the desktop: its workspace is the one its output shows, and neither it nor a
    /// window it is a dialog of is minimized.
    pub fn is_visible(&self, id: WindowId) -> bool {
        let shown = |w: &Window| self.screens.values().any(|screen| screen.active == w.workspace);
        (self.stays(id) || self.windows.get(&id).is_some_and(shown)) && self.is_shown(id)
    }

    /// The output the middle of a rectangle is on.
    pub(crate) fn output_at(&self, rect: Rect) -> Option<OutputId> {
        self.screens.values().find(|screen| screen.output.rect.contains(rect.center())).map(|screen| screen.output.id)
    }

    fn move_to_output(&mut self, id: WindowId, rect: Rect) {
        let rect = Rect { width: rect.width.max(0.), height: rect.height.max(0.), ..rect };
        // One in the hand is on the workspace it was taken from.
        let on = self.output_at(rect).filter(|_| !self.is_held(id));
        let active = on.map(|output| self.screens[&output].active);
        let visible = self.is_visible(id);
        let Some(window) = self.windows.get_mut(&id).filter(|w| w.restore.is_none()) else { return };
        let Some(active) = active else { return self.move_to(id, rect, None) };
        (window.rect, window.given, window.over) = (rect, None, None);
        if visible && window.workspace != active {
            window.workspace = active;
            self.homes.forget(id);
        }
    }

    /// An output.
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs().find(|output| output.id == id)
    }

    /// What was set last with [`Command::SetRules`].
    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// Whether a strip waits for [`Command::EndPress`].
    pub fn is_pressed(&self) -> bool {
        self.pressing.is_some()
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

    /// A relative switch can visit this workspace. Minimized windows still belong to it.
    pub fn occupied(&self, id: WorkspaceId) -> bool {
        let Some(space) = self.workspaces.iter().find(|space| space.id == id) else { return false };
        if !space.windows.is_empty() || self.rules.displays != Displays::Together {
            return !space.windows.is_empty();
        }
        let index = self.workspaces(space.output).take_while(|w| w.id != id).count();
        self.screens.keys().any(|output| {
            *output != space.output && self.workspaces(*output).nth(index).is_some_and(|w| !w.windows.is_empty())
        })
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

    /// Whether each number is a workspace of one output, whichever that is, so that a number alone says where it is.
    pub fn has_each_number_once(&self) -> bool {
        self.rules.displays == Displays::Separate && self.rules.count.fixed().is_some()
    }

    /// What a rule of the user calls a workspace: its [number](Desktop::numbered) where each is there once, else its place
    /// on the output, from 1. None for one without a number that others have.
    pub fn called(&self, workspace: WorkspaceId) -> Option<u32> {
        if self.has_each_number_once() {
            return self.number(workspace);
        }
        let at = self.workspaces(self.output_of(workspace)).position(|w| w.id == workspace);
        at.map(|at| at as u32 + 1)
    }

    /// A window.
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id).filter(|_| self.is_there(id))
    }

    /// Whether the desktop gives a window its size, so that it takes none by itself: it is fullscreen, maximized or tiled.
    pub fn is_placed(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|window| window.restore.is_some())
    }

    /// Where there is no room for all, a window that comes to others gives way to them.
    pub(crate) fn comes_last(&mut self, id: WindowId) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.opened = self.opened;
            self.opened += 1;
        }
    }

    /// The windows in the lists, the one in use last at the end. The switcher shows them from there.
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.used().filter(|window| window.standing.is_listed())
    }

    /// Every window that can have the focus, the one in use last at the end.
    pub fn used(&self) -> impl Iterator<Item = &Window> {
        // One that came back can have the focus before those that were used after it are there.
        let others = self.history.iter().copied().filter(|id| self.focus != Some(*id));
        others.chain(self.focus).filter_map(|id| self.window(id))
    }

    /// Every window that is there, also those in no list, in the order of their numbers.
    pub fn all_windows(&self) -> impl Iterator<Item = &Window> {
        self.windows.values().filter(|window| self.is_there(window.id))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Insets, Point, Standing};

    fn screen() -> (Desktop, WindowId) {
        let mut desktop = Desktop::new();
        desktop.apply(Command::SetOutputs(vec![Output {
            id: OutputId::new(1).unwrap(),
            rect: Rect::new(0., 0., 1920., 1080.),
            reserved: Insets { top: 32., ..Default::default() },
            bar: Default::default(),
            notch: None,
        }]));
        (desktop, WindowId::new(1).unwrap())
    }

    fn window(id: WindowId) -> NewWindow {
        NewWindow {
            id,
            output: None,
            workspace: None,
            place: None,
            parent: None,
            size: Size::new(800., 600.),
            min_size: Size::default(),
            max_size: None,
            state: WindowState::default(),
            focus: true,
            standing: Standing::Listed,
            sized: false,
            floats: None,
            modal: false,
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
        desktop.apply(Command::AddWindow(NewWindow { place, standing: Standing::Drawn, ..window(id) }));
        let window = desktop.window(id).unwrap();
        assert_eq!((window.rect, window.standing), (Rect::new(1600., 1000., 800., 600.), Standing::Drawn));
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
