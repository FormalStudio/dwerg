//! What the user's file says of windows, as the model takes it, and of the windows of an app.

use dwerg_layout::{Command, Count, Level, NewWindow, OutputId, Size, WindowId, WindowState, WorkspaceId};
use dwerg_settings::{Either, RuleState};

use crate::State;

/// The titles that browsers give a video in a window of its own. Nothing else tells it apart.
const PICTURES: [&str; 3] = ["Picture-in-Picture", "Picture in picture", "Picture in Picture"];

fn surface_of(size: Size) -> f64 {
    size.width * size.height
}

fn hides_others(state: WindowState) -> bool {
    state.maximized || state.fullscreen
}

impl State {
    /// There are other settings.
    pub(crate) fn window_rules_changed(&mut self) {
        let mut rules = self.desktop.layout().rules().clone();
        rules.count = match self.settings.workspaces.count {
            Either::This(_) => Count::Dynamic,
            Either::That(count) => Count::Fixed(count),
        };
        rules.uncentred = !self.settings.windows.centre_new;
        rules.detached = !self.settings.windows.attach_dialogs;
        self.apply(Command::SetRules(rules));
    }

    /// Has a new window as the rules of the user want it. Of two that say something else the last one counts.
    pub(crate) fn rule_window(&mut self, new: &mut NewWindow) {
        let info = self.xdg.info(new.id);
        // Any app can say that title, so not one that would lie over all the others.
        let on = new.parent.and_then(|parent| self.window_output(parent)).or(new.output);
        let is_small = !hides_others(new.state) && !self.is_large(new.size, on);
        let mut is_video = PICTURES.contains(&&*info.title) && is_small;
        if is_video {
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
                is_video = false;
            }
            // A dialog is where its window is.
            if new.parent.is_some() {
                continue;
            }
            let output = rule.output.as_deref().and_then(|name| self.output_called(name));
            new.output = output.or(new.output);
            new.workspace = rule.workspace.and_then(|number| self.workspace_numbered(number, output)).or(new.workspace);
            match rule.state {
                Some(RuleState::Maximised) => new.state.maximized = true,
                Some(RuleState::Fullscreen) => new.state.fullscreen = true,
                Some(RuleState::Minimised) => new.state.minimized = true,
                None => {}
            }
        }
        new.output = new.workspace.and_then(|workspace| self.output_with(workspace)).or(new.output);
        self.xdg.set_video(new.id, is_video);
    }

    /// Takes from a video what its title gave it, once it or a dialog of it would lie over all the others.
    pub(crate) fn rule_video(&mut self, command: &mut Command) {
        let (window, state) = match command {
            Command::SetState { window, state } => (*window, state),
            Command::AddWindow(new) => {
                new.parent.into_iter().for_each(|parent| self.end_video(parent));
                (new.id, &mut new.state)
            }
            Command::SetParent { parent: Some(parent), .. } => return self.end_video(*parent),
            Command::SetSize { window, size } => {
                // The user can have it larger.
                let own = self.desktop.layout().window(*window).map(|window| window.rect.size());
                let grows = own.is_some_and(|own| surface_of(*size) > surface_of(own));
                if grows && self.is_large(*size, self.window_output(*window)) {
                    self.end_video(*window);
                }
                return;
            }
            _ => return,
        };
        if hides_others(*state) && self.xdg.set_video(window, false) {
            (state.level, state.sticky) = (Level::Normal, false);
        }
    }

    fn end_video(&mut self, window: WindowId) {
        let Some(state) = self.desktop.layout().window(window).map(|window| window.state) else { return };
        if self.xdg.set_video(window, false) {
            let state = WindowState { level: Level::Normal, sticky: false, ..state };
            self.apply_for_an_app(Command::SetState { window, state });
        }
    }

    /// Whether a window of this size covers more than half of what windows have of an output.
    fn is_large(&self, size: Size, on: Option<OutputId>) -> bool {
        let area = on.and_then(|on| self.desktop.layout().work_area(on));
        area.is_some_and(|area| surface_of(size) > surface_of(area.size()) / 2.)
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

    /// The workspace with this number, of an output or as the keys count them, or the last one where there are fewer.
    fn workspace_numbered(&self, number: u32, on: Option<OutputId>) -> Option<WorkspaceId> {
        let layout = self.desktop.layout();
        match on {
            Some(on) => layout.workspaces(on).take(number as usize).last().map(|workspace| workspace.id),
            None => (1..=number as usize).rev().find_map(|number| layout.numbered(number)),
        }
    }
}
