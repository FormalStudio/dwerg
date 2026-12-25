//! Which layout a workspace and a display have by the user's choice, and the key that goes through the layouts.

use dwerg_layout::{Command, OutputId, WorkspaceId};
use dwerg_protocol::server::{dwerg_desktop_v1::DwergDesktopV1, dwerg_surface_v1::Reason};
use smithay::{input::keyboard::ModifiersState, reexports::wayland_server::protocol::wl_surface::WlSurface};

use super::rules::{LAYOUTS, named};
use crate::State;

/// The surface of the shell that shows the layouts.
pub(crate) const NAME: &str = "window-layout";

const ESCAPE: u32 = 1;
const UP: u32 = 103;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const DOWN: u32 = 108;

/// The user goes through the layouts while a key is held.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Choice {
    /// Where it is shown, with the workspace that this one had in front.
    pub output: OutputId,
    workspace: WorkspaceId,
    /// The one that is selected, by its place in [`LAYOUTS`].
    at: usize,
    /// What was held with the key: Super, Ctrl, Alt and Shift.
    held: [bool; 4],
    click: Click,
}

/// What a press on the layouts has to do with the end of a choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
    None,
    /// The keys are up and the button is not. What it is let go over counts.
    Down,
    /// That is up as well, and the shell was asked for a picture. It tells of a click before it has that.
    Up,
}

fn held(modifiers: ModifiersState) -> [bool; 4] {
    [modifiers.logo, modifiers.ctrl, modifiers.alt, modifiers.shift]
}

impl State {
    /// The key that chooses a layout was pressed, for the first time or once more.
    pub(crate) fn choose_layout(&mut self) {
        match self.strips.choice {
            Some(Choice { click: Click::None, .. }) => return self.select_layout(1),
            Some(_) => self.end_choice(false),
            None => {}
        }
        let layout = self.desktop.layout();
        let on = self.output_with_keys().and_then(|output| Some((output, layout.active_workspace(output)?)));
        let Some((output, workspace, now)) = on.and_then(|(output, on)| Some((output, on, layout.layout(on)?))) else {
            return;
        };
        // One of a plugin that is not among them comes before the first.
        let at = LAYOUTS.iter().position(|layout| *layout == now).unwrap_or(LAYOUTS.len() - 1);
        let held = self.seats.keyboard_handle().map(|keyboard| held(keyboard.modifier_state())).unwrap_or_default();
        self.strips.choice = Some(Choice { output, workspace, at, held, click: Click::None });
        self.select_layout(1);
        // With a key that nothing is held with there is no later moment.
        if !held.contains(&true) {
            self.end_choice(true);
        }
    }

    fn select_layout(&mut self, by: usize) {
        let Some(choice) = &mut self.strips.choice else { return };
        choice.at = (choice.at + by) % LAYOUTS.len();
        let (workspace, layout) = (choice.workspace.raw(), LAYOUTS[choice.at].name());
        for to in self.shell_models() {
            to.layout_selected(workspace, layout.to_owned());
        }
        self.show_switcher(NAME);
    }

    /// Whether a key that goes down is for the layouts that are gone through.
    pub(crate) fn choice_takes(&mut self, key: u32) -> bool {
        let Some(choice) = self.strips.choice else { return false };
        match key {
            _ if choice.click != Click::None && key != ESCAPE => return false,
            UP | DOWN => {}
            ESCAPE => self.end_choice(false),
            LEFT => self.select_layout(LAYOUTS.len() - 1),
            RIGHT => self.select_layout(1),
            _ => return false,
        }
        true
    }

    /// A key came up. When it was one that is held for the choice, that is made, unless a click is about to do that.
    pub(crate) fn look_at_held(&mut self) {
        let Some(choice) = self.strips.choice.filter(|choice| choice.click == Click::None) else { return };
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let now = held(keyboard.modifier_state());
        if !choice.held.iter().zip(now).any(|(was, is)| *was && !is) {
            return;
        }
        if self.switcher_surface(NAME).is_some_and(|root| self.is_pressed_on(root)) {
            self.strips.choice = Some(Choice { click: Click::Down, ..choice });
        } else {
            self.end_choice(true);
        }
    }

    /// A button or a finger may be up that was on the layouts.
    pub(crate) fn look_at_click(&mut self) {
        let Some(choice) = self.strips.choice.filter(|choice| choice.click == Click::Down) else { return };
        if self.has_hand_down() {
            return;
        }
        self.strips.choice = Some(Choice { click: Click::Up, ..choice });
        self.ask_switcher(NAME);
    }

    /// The shell has answered with a picture, so it has told of a click before if there was one.
    pub(crate) fn click_was_heard(&mut self, root: &WlSurface) {
        let is_up = self.strips.choice.is_some_and(|choice| choice.click == Click::Up);
        if is_up && self.switcher_surface(NAME) == Some(root) {
            self.end_choice(false);
        }
    }

    /// A choice is for the workspace that is seen, and nobody makes one below a dialog or the lock.
    pub(crate) fn look_at_choice(&mut self) {
        let Some(choice) = self.strips.choice else { return };
        let is_seen = self.desktop.layout().active_workspace(choice.output) == Some(choice.workspace);
        let is_shown = choice.click == Click::None || self.switcher_surface(NAME).is_some();
        if !is_seen || !is_shown || self.is_modal() {
            self.end_choice(false);
        }
    }

    /// The choice is over, and with `makes` the workspace gets the layout that is selected.
    pub(crate) fn end_choice(&mut self, makes: bool) {
        let Some(choice) = self.strips.choice.take() else { return };
        self.hide_switcher(NAME, Reason::Key);
        let layout = LAYOUTS[choice.at];
        if makes && self.desktop.layout().layout(choice.workspace).is_some_and(|now| now != layout) {
            self.apply(Command::SetLayout { workspace: choice.workspace, layout: Some(layout) });
        }
    }

    /// The shell has the user's choice for a workspace, or that it is to be as its display.
    pub(crate) fn set_workspace_layout(&mut self, workspace: WorkspaceId, name: Option<&str>) {
        let layout = name.and_then(named);
        if layout.is_some() || name.is_none() {
            let chosen = self.strips.choice.is_some_and(|choice| choice.workspace == workspace);
            self.end_choice(false);
            // As with the key, the one it has is no choice of its own.
            if chosen && layout.is_some() && self.desktop.layout().layout(workspace) == layout {
                return;
            }
            self.apply(Command::SetLayout { workspace, layout });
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
        Some((layout.layout(workspace)?.name(), layout.has_own_layout(workspace)))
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
