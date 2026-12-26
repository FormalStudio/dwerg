//! Which layout a workspace and a display have by the user's choice, and the key that goes through the layouts.

use dwerg_layout::{Command, Layout, OutputId, WorkspaceId};
use dwerg_protocol::server::{dwerg_desktop_v1::DwergDesktopV1, dwerg_surface_v1::Reason};

use super::rules::{LAYOUTS, named};
use crate::{State, wm::held::Held};

/// The surface of the shell that shows the layouts.
pub(crate) const NAME: &str = "window-layout";

const ESCAPE: u32 = 1;
const UP: u32 = 103;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const DOWN: u32 = 108;

/// The user goes through the layouts while a key is held.
#[derive(Debug)]
pub(crate) struct Choice {
    pub held: Held,
    /// The one that is selected, by its place in [`LAYOUTS`].
    at: usize,
}

impl State {
    /// The key that chooses a layout was pressed, for the first time or once more.
    pub(crate) fn choose_layout(&mut self) {
        if self.strips.choice.is_some() {
            return self.select_layout(1);
        }
        let Some(held) = self.begin_held() else { return };
        let Some(now) = self.desktop.layout().layout(held.workspace) else { return };
        // One of a plugin that is not among them comes before the first.
        let at = LAYOUTS.iter().position(|layout| *layout == now).unwrap_or(LAYOUTS.len() - 1);
        let is_by_keys = held.is_by_keys();
        self.strips.choice = Some(Choice { held, at });
        self.select_layout(1);
        // With a key that nothing is held with there is no later moment.
        if !is_by_keys {
            self.finish_choice();
        }
    }

    fn select_layout(&mut self, by: usize) {
        let Some(choice) = &mut self.strips.choice else { return };
        choice.at = (choice.at + by) % LAYOUTS.len();
        let (workspace, layout) = (choice.held.workspace.raw(), LAYOUTS[choice.at].name());
        for to in self.shell_models() {
            to.layout_selected(workspace, layout.to_owned());
        }
        self.show_switcher(NAME);
    }

    /// Whether a key that goes down is for the layouts that are gone through.
    pub(crate) fn key_chooses(&mut self, key: u32) -> bool {
        if self.strips.choice.is_none() {
            return false;
        }
        match key {
            UP | DOWN => {}
            ESCAPE => _ = self.cancel_choice(Reason::Key),
            LEFT | RIGHT if (key == RIGHT) == self.shell.is_rtl => self.select_layout(LAYOUTS.len() - 1),
            LEFT | RIGHT => self.select_layout(1),
            _ => return false,
        }
        true
    }

    fn take_choice(&mut self, reason: Reason) -> Option<Choice> {
        let choice = self.strips.choice.take()?;
        self.hide_switcher(NAME, reason);
        Some(choice)
    }

    /// The workspace gets the layout that is selected.
    pub(crate) fn finish_choice(&mut self) {
        let Some(Choice { held, at }) = self.take_choice(Reason::Key) else { return };
        let (workspace, layout) = (held.workspace, LAYOUTS[at]);
        if self.desktop.layout().layout(workspace).is_some_and(|now| now != layout) {
            self.lay_out(workspace, Some(layout));
        }
    }

    /// The user's choice for a workspace. One with a number that stays is told to the shell, which writes it into the
    /// settings.
    fn lay_out(&mut self, workspace: WorkspaceId, layout: Option<&'static dyn Layout>) {
        let own = |state: &Self| state.desktop.layout().own_layout(workspace);
        let before = own(self);
        self.apply(Command::SetLayout { workspace, layout });
        if let Some(number) = self.desktop.layout().number(workspace).filter(|_| own(self) != before) {
            for to in self.shell_models() {
                to.save_workspace_layout(number, layout.map(|layout| layout.name().to_owned()));
            }
        }
    }

    /// The choice is over, and the workspace stays as it is. False when there is none.
    pub(crate) fn cancel_choice(&mut self, reason: Reason) -> bool {
        self.take_choice(reason).is_some()
    }

    /// The shell has the user's choice for a workspace, or that it is to be as its display.
    pub(crate) fn set_workspace_layout(&mut self, workspace: WorkspaceId, name: Option<&str>) {
        let layout = name.and_then(named);
        if layout.is_some() || name.is_none() {
            let chosen = self.strips.choice.as_ref().is_some_and(|choice| choice.held.workspace == workspace);
            self.cancel_choice(Reason::Desktop);
            // As with the key, the one it has is no choice of its own.
            if chosen && layout.is_some() && self.desktop.layout().layout(workspace) == layout {
                return;
            }
            self.lay_out(workspace, layout);
        }
    }

    /// The same for a display and all workspaces on it that have no choice of their own.
    pub(crate) fn set_output_layout(&mut self, output: OutputId, name: Option<&str>) {
        match name.map(named) {
            Some(Some(layout)) => drop(self.strips.of_outputs.insert(output, layout)),
            Some(None) => return,
            None => drop(self.strips.of_outputs.remove(&output)),
        }
        self.rules_changed();
    }

    /// The layout of a workspace, and whether it is the user's choice for this one.
    fn layout_of(&self, workspace: WorkspaceId) -> Option<(&'static str, bool)> {
        let layout = self.desktop.layout();
        Some((layout.layout(workspace)?.name(), layout.own_layout(workspace).is_some()))
    }

    pub(crate) fn send_workspace_layout(&self, to: &DwergDesktopV1, workspace: WorkspaceId) {
        if let Some((name, own)) = self.layout_of(workspace) {
            to.workspace_layout(workspace.raw(), name.to_owned(), own.into());
        }
    }

    /// The workspaces that have another layout than the shell was told, or are new.
    pub(crate) fn other_layouts(&mut self) -> Vec<WorkspaceId> {
        let layout = self.desktop.layout();
        let all = layout.outputs().flat_map(|output| layout.workspaces(output.id)).map(|workspace| workspace.id);
        let now = all.filter_map(|id| Some((id, self.layout_of(id)?))).collect();
        let before = std::mem::replace(&mut self.strips.told, now);
        let news = self.strips.told.iter().filter(|(id, now)| before.get(id) != Some(now));
        news.map(|(id, _)| *id).collect()
    }
}
