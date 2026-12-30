//! The desktop as it is written down at a logout, and what waits for its windows after the next login.
//!
//! A window that is waited for has its workspace, its leaf, its place in every order and its home like one that is
//! minimized, but nobody is told of it: it is in no list and no [`Change`]. The first window that comes back in its place
//! gets all of that. So outputs that are not there after the login, or have another size, are nothing else than outputs
//! that went while windows were open.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    Change, Command, Desktop, Given, NewWindow, Output, OutputId, Rect, Rules, Size, Standing, Window, WindowId,
    WindowState, Workspace, WorkspaceId, desktop::Screen, homes::Homes, laid::Written,
};

/// More than any session opens, and far from where a counter ends.
const MOST: u32 = 1 << 30;

/// More than any output has along a side.
const LONGEST: f64 = 65_535.;

/// A desktop without anything that is only true while a session runs. To be written to a file and read from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    /// The outputs in their order, each with the workspace it shows.
    outputs: Vec<(Output, WorkspaceId)>,
    workspaces: Vec<(WorkspaceId, OutputId)>,
    windows: Vec<Kept>,
    raised: Vec<WindowId>,
    history: Vec<WindowId>,
    current: OutputId,
    led: OutputId,
    unseen: OutputId,
    next_workspace: NonZeroU32,
    opened: u32,
    laid: Vec<(WorkspaceId, Written)>,
    homes: Homes,
}

/// What is kept of a window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Kept {
    id: WindowId,
    workspace: WorkspaceId,
    state: WindowState,
    /// Its own place and size.
    rect: Rect,
    given: Option<Given>,
    floats: Option<bool>,
    loose: bool,
    opened: u32,
}

fn is_same_set(one: &[WindowId], all: &BTreeSet<WindowId>) -> bool {
    one.len() == all.len() && one.iter().copied().collect::<BTreeSet<_>>() == *all
}

impl Memory {
    /// The windows in it, by the numbers they had.
    pub fn windows(&self) -> impl Iterator<Item = WindowId> {
        self.windows.iter().map(|window| window.id)
    }

    /// The outputs that something of it names, also those that were away. Each has to keep its number, or get another one
    /// with [`Memory::renumber`].
    pub fn outputs(&self) -> BTreeSet<OutputId> {
        let given = self.windows.iter().filter_map(|window| Some(window.given?.output));
        let there = self.outputs.iter().map(|(output, _)| output.id);
        there
            .chain(given)
            .chain(self.homes.outputs())
            .chain([self.unseen])
            .filter(|id| *id != OutputId::UNSEEN)
            .collect()
    }

    /// Gives outputs other numbers, as those of a session that numbers its monitors anew.
    pub fn renumber(&mut self, to: impl Fn(OutputId) -> OutputId) {
        let to = |id: &mut OutputId| {
            if *id != OutputId::UNSEEN {
                *id = to(*id);
            }
        };
        self.outputs.iter_mut().for_each(|(output, _)| to(&mut output.id));
        self.workspaces.iter_mut().for_each(|(_, output)| to(output));
        self.windows.iter_mut().filter_map(|window| window.given.as_mut()).for_each(|given| to(&mut given.output));
        [&mut self.current, &mut self.led, &mut self.unseen].into_iter().for_each(&to);
        self.homes.renumber(to);
    }

    /// Whether it says one thing only. A file that was changed by hand can say anything.
    pub fn is_sound(&self) -> bool {
        let outputs: BTreeSet<_> = self.outputs.iter().map(|(output, _)| output.id).collect();
        let workspaces: BTreeMap<_, _> = self.workspaces.iter().copied().collect();
        let windows: BTreeSet<_> = self.windows().collect();
        let is_once = outputs.len() == self.outputs.len()
            && workspaces.len() == self.workspaces.len()
            && windows.len() == self.windows.len();
        let is_low = |number: u32| number < MOST;
        let is_room = |size: Size| [size.width, size.height].iter().all(|side| (0. ..=LONGEST).contains(side));
        is_once
            && self.outputs.iter().all(|(output, _)| is_room(output.rect.size()))
            && self.windows.iter().filter_map(|window| window.given).all(|given| is_room(given.size))
            && self.outputs.iter().all(|(output, active)| workspaces.get(active) == Some(&output.id))
            && workspaces
                .iter()
                .all(|(id, output)| outputs.contains(output) && *id < WorkspaceId::nth(self.next_workspace))
            && self.windows.iter().all(|window| workspaces.contains_key(&window.workspace) && is_low(window.id.raw()))
            && [self.current, self.led].iter().all(|id| outputs.contains(id))
            && is_same_set(&self.raised, &windows)
            && is_same_set(&self.history, &windows)
            && is_low(self.opened)
            && is_low(self.next_workspace.get())
    }

    /// No size that is larger than the output it was on. The file can say any, and an app is to draw it.
    fn fit(&self, kept: &Kept) -> (Rect, Option<Given>) {
        let within = |rect: Rect, room: Size| {
            let (width, height) = (rect.width.clamp(0., room.width), rect.height.clamp(0., room.height));
            Rect { width, height, ..rect }
        };
        let on = self.workspaces.iter().find(|(id, _)| *id == kept.workspace).map(|(_, output)| *output);
        let output = self.outputs.iter().find(|(output, _)| Some(output.id) == on).map(|(output, _)| output);
        let rect = output.map_or(kept.rect, |output| within(kept.rect, output.rect.size()));
        (rect, kept.given.map(|given| Given { place: within(given.place, given.size), ..given }))
    }

    /// The desktop as it was, with nothing but windows that are waited for.
    fn desktop(&self, rules: Rules) -> Desktop {
        let screen =
            |(output, active): &(Output, WorkspaceId)| (output.id, Screen { output: output.clone(), active: *active });
        let workspace =
            |(id, output): &(WorkspaceId, OutputId)| Workspace { id: *id, output: *output, windows: Vec::new() };
        let window = |kept: &Kept| {
            let (rect, given) = self.fit(kept);
            let window = Window {
                id: kept.id,
                workspace: kept.workspace,
                parent: None,
                state: kept.state,
                rect,
                restore: None,
                given,
                over: None,
                min_size: Size::default(),
                max_size: None,
                standing: Standing::Listed,
                floats: kept.floats,
                loose: kept.loose,
                modal: false,
                opened: kept.opened,
            };
            (kept.id, window)
        };
        let mut desktop = Desktop {
            screens: self.outputs.iter().map(screen).collect(),
            order: self.outputs.iter().map(|(output, _)| output.id).collect(),
            workspaces: self.workspaces.iter().map(workspace).collect(),
            windows: self.windows.iter().map(window).collect(),
            raised: self.raised.clone(),
            history: self.history.clone(),
            current: self.current,
            led: self.led,
            unseen: self.unseen,
            next_workspace: self.next_workspace,
            opened: self.opened,
            laid: self.laid.iter().map(|(on, laid)| (*on, Arc::new(laid.clone().into()))).collect(),
            homes: self.homes.clone(),
            awaited: self.windows().collect(),
            rules,
            ..Desktop::new()
        };
        // Every workspace is new to it, so that each is laid out.
        let mut before = desktop.clone();
        before.laid.clear();
        desktop.share_out();
        desktop.settle(&before);
        desktop
    }
}

impl Desktop {
    /// One that goes on where another one stopped, as soon as it is told of outputs or windows. None when the memory
    /// contradicts itself.
    pub fn returning(memory: Memory) -> Option<Self> {
        memory.is_sound().then(|| Self { memory: Some(Arc::new(memory)), ..Self::new() })
    }

    /// All that is to be there after the next login: the windows in lists that are no dialogs, if they are to be kept, and
    /// those that are still waited for. One in the hand is where it goes back to.
    pub fn remember(&self, keep: impl Fn(WindowId) -> bool) -> Memory {
        if let Some(memory) = &self.memory {
            return Memory::clone(memory);
        }
        let mut desktop = Self { imagined: true, ..self.clone() };
        for command in [Command::Hold(None), Command::EndPull, Command::EndPress] {
            desktop.apply(command);
        }
        let stays = |window: &&Window| {
            self.awaited.contains(&window.id)
                || window.parent.is_none() && window.standing.is_listed() && keep(window.id)
        };
        let others: Vec<_> = self.windows.values().filter(|window| !stays(window)).map(|window| window.id).collect();
        for id in others {
            desktop.apply(Command::RemoveWindow(id));
        }
        let kept = |window: &Window| Kept {
            id: window.id,
            workspace: window.workspace,
            state: window.state,
            rect: window.restore.unwrap_or(window.rect),
            given: window.given,
            floats: window.floats,
            loose: window.loose,
            opened: window.opened,
        };
        let shown = |id: &OutputId| desktop.screens.get(id).map(|screen| (screen.output.clone(), screen.active));
        Memory {
            outputs: desktop.order.iter().filter_map(shown).collect(),
            workspaces: desktop.workspaces.iter().map(|w| (w.id, w.output)).collect(),
            windows: desktop.windows.values().map(kept).collect(),
            raised: desktop.raised.clone(),
            history: desktop.history.clone(),
            current: desktop.current,
            led: desktop.led,
            unseen: desktop.unseen,
            next_workspace: desktop.next_workspace,
            opened: desktop.opened,
            laid: desktop.laid.iter().map(|(on, laid)| (*on, Written::from(laid.as_ref().clone()))).collect(),
            homes: desktop.homes.clone(),
        }
    }

    /// The windows that are waited for.
    pub fn awaited(&self) -> impl Iterator<Item = &Window> {
        self.awaited.iter().filter_map(|id| self.windows.get(id))
    }

    /// Whether a window is one that somebody can know of.
    pub(crate) fn is_there(&self, id: WindowId) -> bool {
        !self.awaited.contains(&id)
    }

    /// Takes up what is remembered before the first command that needs it.
    pub(crate) fn go_on(&mut self, memory: &Memory, command: Command) -> Vec<Change> {
        let before = self.clone();
        *self = Self { imagined: self.imagined, ..memory.desktop(self.rules.clone()) };
        if !matches!(command, Command::SetOutputs(_)) {
            self.apply(Command::SetOutputs(Vec::new()));
        }
        self.apply(command);
        self.changes_since(&before)
    }

    pub(crate) fn return_window(&mut self, awaited: WindowId, new: NewWindow) {
        let is_other = new.parent.is_some() || !new.standing.is_listed() || self.windows.contains_key(&new.id);
        if is_other || self.is_there(awaited) {
            return self.add_window(new);
        }
        let id = new.id;
        // One with a place in an arrangement or a state that gives it one came with that size.
        let is_put = self.has_leaf(awaited) && (self.is_free_for(awaited) || !self.floats(awaited));
        let Some(mut window) = self.windows.remove(&awaited) else { return };
        self.awaited.remove(&awaited);
        (window.id, window.min_size, window.max_size) = (id, new.min_size, new.max_size);
        if !is_put && window.restore.is_none() && window.rect.size() != new.size {
            let sized = |rect: Rect| Rect { width: new.size.width, height: new.size.height, ..rect };
            window.rect = sized(window.rect);
            window.given = window.given.map(|given| Given { place: sized(given.place), ..given });
        }
        self.windows.insert(id, window);
        self.raised
            .iter_mut()
            .chain(&mut self.history)
            .filter(|other| **other == awaited)
            .for_each(|other| *other = id);
        self.laid.values_mut().for_each(|laid| Arc::make_mut(laid).rename(awaited, id));
        self.homes.rename(awaited, id);

        let place = |id| self.history.iter().position(|other| *other == id);
        let is_later = self.focus.and_then(place) < place(id);
        if is_later && new.focus && self.is_visible(id) && self.leaves_no_empty(id) {
            self.focus = Some(id);
        }
    }

    /// Whether the user does not look at another output, where no window was at the logout.
    fn leaves_no_empty(&self, id: WindowId) -> bool {
        let active = self.active_workspace(self.current);
        self.focus.is_some()
            || self.is_in_use(id)
            || self.awaited().any(|window| Some(window.workspace) == active && !window.state.minimized)
    }

    fn is_free_for(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|window| self.is_free(window.workspace))
    }

    /// Counts what is there and was used after the window with the focus as used right before it. Until the user goes on
    /// from there the order of the last session stays, for those that are to come.
    pub(crate) fn focus_was_last(&mut self) {
        let Some(at) = self.focus.and_then(|focus| self.history.iter().position(|id| *id == focus)) else { return };
        let (there, awaited): (Vec<_>, Vec<_>) =
            self.history.split_off(at + 1).into_iter().partition(|id| self.is_there(*id));
        self.history.splice(at..at, there);
        self.history.extend(awaited);
    }
}
