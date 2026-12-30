//! Where windows and workspaces belong while their display is away, and how they go back when it returns.
//!
//! A workspace that went to another output whole takes everything in it back, and one that ended there takes back what it
//! had. Nothing here is a change by itself: it happens within the command that brings the displays.

use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    Desktop, Displays, OutputId, WindowId, Workspace, WorkspaceId,
    laid::{Laid, Written},
};

/// What belongs somewhere else than where it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Homes {
    windows: BTreeMap<WindowId, Home>,
    /// Workspaces that are on another output than their own.
    workspaces: BTreeMap<WorkspaceId, OutputId>,
    /// The last workspace of its own that each output showed, on whichever output that was.
    shown: BTreeMap<OutputId, WorkspaceId>,
    ended: Vec<Ended>,
}

/// How many workspaces that ended are remembered. A display that never returns would keep all of its for the session.
const MOST_ENDED: usize = 64;

/// Where a window belongs.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Home {
    output: OutputId,
    workspace: WorkspaceId,
    /// Whether the user gave it another place among free windows since.
    placed: bool,
}

/// A workspace whose windows are on others now.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Ended {
    id: WorkspaceId,
    output: OutputId,
    /// Its place among those of the output.
    index: usize,
    #[serde(serialize_with = "write", deserialize_with = "read")]
    laid: Arc<Laid>,
}

impl PartialEq for Ended {
    fn eq(&self, other: &Self) -> bool {
        let laid = |ended: &Self| Written::from(ended.laid.as_ref().clone());
        (self.id, self.output, self.index) == (other.id, other.output, other.index) && laid(self) == laid(other)
    }
}

fn write<S: Serializer>(laid: &Arc<Laid>, to: S) -> Result<S::Ok, S::Error> {
    Written::from(laid.as_ref().clone()).serialize(to)
}

fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<Laid>, D::Error> {
    Written::deserialize(from).map(|written| Arc::new(written.into()))
}

impl Homes {
    /// The user put a window on another workspace, and it belongs there from now on.
    pub(crate) fn forget(&mut self, window: WindowId) {
        self.windows.remove(&window);
    }

    /// The user put a window somewhere else among free windows.
    pub(crate) fn placed(&mut self, window: WindowId) {
        self.windows.entry(window).and_modify(|home| home.placed = true);
    }

    /// The outputs that something belongs to.
    pub(crate) fn outputs(&self) -> impl Iterator<Item = OutputId> {
        let windows = self.windows.values().map(|home| home.output);
        let ended = self.ended.iter().map(|ended| ended.output);
        windows.chain(self.workspaces.values().copied()).chain(ended).chain(self.shown.keys().copied())
    }

    /// Gives outputs other numbers.
    pub(crate) fn renumber(&mut self, to: impl Fn(&mut OutputId)) {
        self.windows.values_mut().for_each(|home| to(&mut home.output));
        self.workspaces.values_mut().for_each(&to);
        self.ended.iter_mut().for_each(|ended| to(&mut ended.output));
        for (mut output, shown) in std::mem::take(&mut self.shown) {
            to(&mut output);
            self.shown.insert(output, shown);
        }
    }

    /// Gives a window the home of another one.
    pub(crate) fn rename(&mut self, from: WindowId, to: WindowId) {
        if let Some(home) = self.windows.remove(&from) {
            self.windows.insert(to, home);
        }
        self.ended.iter_mut().for_each(|ended| Arc::make_mut(&mut ended.laid).rename(from, to));
    }
}

impl Desktop {
    /// The last workspace of its own that an output showed, if it has that one.
    pub(crate) fn shown_last(&self, output: OutputId) -> Option<WorkspaceId> {
        self.homes.shown.get(&output).copied().filter(|id| self.workspaces(output).any(|w| w.id == *id))
    }

    /// Notes what each output shows.
    pub(crate) fn note_shown(&mut self) {
        for (output, screen) in &self.screens {
            let owner = self.homes.workspaces.get(&screen.active).unwrap_or(output);
            self.homes.shown.insert(*owner, screen.active);
        }
    }

    /// Whether a workspace goes to another output as it is when its own is gone, and comes back like that.
    fn stays_whole(&self, workspace: &Workspace) -> bool {
        match (self.rules.displays, self.rules.count.fixed()) {
            (Displays::Primary, _) => workspace.output == self.primary(),
            (Displays::Together, _) => false,
            (Displays::Separate, None) => true,
            (Displays::Separate, Some(count)) => self.workspaces.iter().take(count).any(|w| w.id == workspace.id),
        }
    }

    /// The workspaces that an output has of its own, which are none while it has the numbered ones in place of them.
    fn own_row(&self, output: OutputId) -> Vec<WorkspaceId> {
        let numbered = self.rules.displays == Displays::Primary || self.rules.count.fixed().is_some();
        let row = self.workspaces(output).filter(|w| !numbered || !self.stays_whole(w));
        row.map(|w| w.id).collect()
    }

    /// Sends whole workspaces back to the outputs that are new. Those with a number go by that.
    pub(crate) fn workspaces_return(&mut self, before: &Self) {
        if self.rules.displays != Displays::Separate || self.rules.count.fixed().is_some() {
            return;
        }
        let new: Vec<_> = self.screens.keys().copied().filter(|id| !before.screens.contains_key(id)).collect();
        for output in new {
            let active = self.screens[&output].active;
            for workspace in &mut self.workspaces {
                if self.homes.workspaces.get(&workspace.id) == Some(&output) {
                    workspace.output = output;
                }
            }
            if before.workspaces.iter().all(|w| w.id != active) {
                self.workspaces.sort_by_key(|w| w.id == active);
            }
            // Where somebody works stays in the picture.
            let in_use = self.current == output && self.row(output).contains(&active);
            if let Some(shown) = self.shown_last(output).filter(|_| !in_use) {
                self.screens.entry(output).and_modify(|screen| screen.active = shown);
            }
        }
    }

    /// Notes what lost its output, and brings back what belongs to one that is there. After the workspaces were shared out.
    pub(crate) fn go_home(&mut self, before: &Self) {
        self.note_homes(before);
        for output in self.screens.keys().copied().collect::<Vec<_>>() {
            let row = self.own_row(output);
            if !row.is_empty() {
                self.windows_return(output, &row, before);
                self.homes.windows.retain(|_, home| home.output != output);
                self.homes.ended.retain(|ended| ended.output != output);
            }
        }
        self.homes.workspaces.retain(|_, home| !self.screens.contains_key(home));
        self.homes.windows.retain(|id, _| self.windows.contains_key(id));
    }

    fn note_homes(&mut self, before: &Self) {
        for was in before.workspaces.iter().filter(|w| w.output != OutputId::UNSEEN) {
            let owner = before.homes.workspaces.get(&was.id).copied().unwrap_or(was.output);
            let ends = self.workspaces.iter().all(|w| w.id != was.id);
            let lost = !self.screens.contains_key(&was.output);
            if !ends && lost && before.stays_whole(was) {
                self.homes.workspaces.insert(was.id, owner);
            }
            if !ends && (!lost || before.stays_whole(was)) {
                continue;
            }
            let windows = before.on(was.id);
            for id in &windows {
                let home = Home { output: owner, workspace: was.id, placed: false };
                self.homes.windows.entry(*id).or_insert(home);
            }
            let index = before.row(was.output).iter().position(|id| *id == was.id).unwrap_or(0);
            if let Some(laid) = before.laid.get(&was.id).filter(|laid| !windows.is_empty() || laid.is_chosen()) {
                self.homes.ended.push(Ended { id: was.id, output: owner, index, laid: laid.clone() });
                let most = self.homes.ended.len().saturating_sub(MOST_ENDED);
                self.homes.ended.drain(..most);
            }
        }
    }

    /// Brings the windows that belong to an output to the workspaces it has now.
    fn windows_return(&mut self, output: OutputId, row: &[WorkspaceId], before: &Self) {
        let shown = Some(self.screens[&output].active).filter(|id| row.contains(id)).unwrap_or(row[0]);
        // What a window is a dialog of has the say.
        let belongs = |id: &WindowId| self.family(*id) == Some(*id);
        let homes = self.homes.windows.iter().filter(|(id, home)| home.output == output && belongs(id));
        let homes: Vec<_> = homes.map(|(id, home)| (*id, home.workspace)).collect();
        let mut from = BTreeMap::new();
        for (id, ended) in homes {
            let on = self.windows[&id].workspace;
            let other = self.output_of(on);
            if other == output {
                continue;
            }
            let number = self.row(other).iter().position(|w| *w == on).unwrap_or(0);
            let together = self.rules.displays == Displays::Together;
            let to = row.get(number).copied().filter(|_| together).unwrap_or(shown);
            let family: Vec<_> = self.windows.keys().copied().filter(|w| self.family(*w) == Some(id)).collect();
            self.move_windows(&family, to);
            from.entry(to).or_insert(ended);
        }
        for (index, on) in row.iter().enumerate().filter(|(_, on)| before.workspaces.iter().all(|w| w.id != **on)) {
            let mut ended = self.homes.ended.iter().filter(|ended| ended.output == output);
            let ended = match from.get(on) {
                Some(id) => ended.find(|ended| ended.id == *id),
                None => ended.find(|ended| ended.index == index && from.values().all(|id| *id != ended.id)),
            };
            let Some(mut laid) = ended.map(|ended| ended.laid.clone()) else { continue };
            let back = Arc::make_mut(&mut laid);
            back.ask_again();
            for (id, _) in self.homes.windows.iter().filter(|(_, home)| home.placed) {
                back.take_out(*id);
            }
            self.laid.insert(*on, laid);
        }
    }
}
