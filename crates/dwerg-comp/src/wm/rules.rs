//! What the user's file says of windows, as the model takes it, and of the windows of an app.

use dwerg_layout::{Command, Count, Level, NewWindow, OutputId, Size, WorkspaceId};
use dwerg_settings::{Either, RuleState};

use crate::State;

/// The titles that browsers give a video in a window of its own. Nothing else tells it apart.
const PICTURES: [&str; 3] = ["Picture-in-Picture", "Picture in picture", "Picture in Picture"];

impl State {
    /// There are other settings.
    pub(crate) fn window_rules_changed(&mut self) {
        let mut rules = self.desktop.layout().rules().clone();
        rules.count = match self.settings.workspaces.count {
            Either::This(_) => Count::Dynamic,
            Either::That(count) => Count::Fixed(count),
        };
        rules.uncentred = !self.settings.windows.centre_new;
        self.apply(Command::SetRules(rules));
    }

    /// Has a new window as the rules of the user want it. Of two that say something else the last one counts.
    pub(crate) fn rule_window(&self, new: &mut NewWindow) {
        let info = self.xdg.info(new.id);
        if PICTURES.contains(&&*info.title) {
            (new.state.level, new.state.sticky, new.floats) = (Level::Above, true, Some(true));
        }
        // Once it has a picture, that has the size the app chose.
        let is_asked = new.size == Size::default();
        for rule in self.settings.windows.rules_for(&info.app_id, &info.title) {
            if is_asked {
                let of = |own: Option<u32>, before: f64| own.map_or(before, |own| own.max(1).into());
                new.size = Size::new(of(rule.width, new.size.width), of(rule.height, new.size.height));
            }
            new.floats = rule.floating.or(new.floats);
            if let Some(on_top) = rule.on_top {
                new.state.level = if on_top { Level::Above } else { Level::Normal };
            }
            // A dialog is where its window is.
            if new.parent.is_some() {
                continue;
            }
            new.output = rule.output.as_deref().and_then(|name| self.output_called(name)).or(new.output);
            new.workspace = rule.workspace.and_then(|number| self.workspace_numbered(number)).or(new.workspace);
            match rule.state {
                Some(RuleState::Maximised) => new.state.maximized = true,
                Some(RuleState::Fullscreen) => new.state.fullscreen = true,
                Some(RuleState::Minimised) => new.state.minimized = true,
                None => {}
            }
        }
        new.output = new.workspace.and_then(|workspace| self.output_with(workspace)).or(new.output);
    }

    /// The output that a workspace is on.
    pub(crate) fn output_with(&self, workspace: WorkspaceId) -> Option<OutputId> {
        let layout = self.desktop.layout();
        layout.outputs().map(|output| output.id).find(|id| layout.workspaces(*id).any(|other| other.id == workspace))
    }

    /// Whether a workspace is one that no display shows.
    pub(crate) fn is_out_of_sight(&self, workspace: WorkspaceId) -> bool {
        let layout = self.desktop.layout();
        layout.outputs().all(|output| layout.active_workspace(output.id) != Some(workspace))
    }

    /// The display at this connector, or the one of this maker and model.
    fn output_called(&self, name: &str) -> Option<OutputId> {
        let is = |id: &OutputId| {
            self.outputs.info(*id).is_some_and(|info| info.name == name || info.identity.label() == name)
        };
        self.outputs.ids().into_iter().find(is)
    }

    /// The workspace with this number, or the last one where there are fewer.
    fn workspace_numbered(&self, number: u32) -> Option<WorkspaceId> {
        (1..=number as usize).rev().find_map(|number| self.desktop.layout().numbered(number))
    }
}
