//! What the user's file says of windows, as the model takes it, and of the windows of an app.

use dwerg_layout::{
    Command, Count, Displays, Level, NewWindow, OutputId, Pin, Size, WindowId, WindowState, WorkspaceId,
};
use dwerg_settings::{Either, RuleState, Workspread};

use crate::{State, surface::tree_size};

/// The titles that browsers give a video in a window of its own, in every language. Nothing else tells it apart.
const PICTURES: &str = include_str!("video-titles.txt");

fn is_picture(title: &str) -> bool {
    PICTURES.lines().any(|line| !line.starts_with('#') && line.eq_ignore_ascii_case(title))
}

/// What the title of a video gives its window, as far as neither a rule nor the user says something else of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Video {
    /// A place over the others.
    on_top: bool,
    /// One on every workspace.
    everywhere: bool,
    /// Any app can say such a title, so not while it would lie over all the others.
    suspended: bool,
}

impl Video {
    fn give(&self, state: WindowState) -> WindowState {
        let level = if self.suspended { Level::Normal } else { Level::OverFullscreen };
        WindowState {
            level: if self.on_top { level } else { state.level },
            sticky: if self.everywhere { !self.suspended } else { state.sticky },
            ..state
        }
    }
}

fn surface_of(size: Size) -> f64 {
    size.width * size.height
}

impl State {
    /// There are other settings.
    pub(crate) fn window_rules_changed(&mut self) {
        let mut rules = self.desktop.layout().rules().clone();
        rules.count = match self.settings.workspaces.count {
            Either::This(_) => Count::Dynamic,
            Either::That(count) => Count::Fixed(count),
        };
        rules.displays = match self.settings.workspaces.displays {
            Workspread::Primary => Displays::Primary,
            Workspread::Together => Displays::Together,
            Workspread::Separate => Displays::Separate,
        };
        rules.pins = self.pins();
        rules.uncentred = !self.settings.windows.centre_new;
        rules.detached = !self.settings.windows.attach_dialogs;
        self.apply(Command::SetRules(rules));
    }

    /// The displays that the user's file has for workspaces, also those that are gone. A name can be that of several, of
    /// which the model takes one that is there.
    fn pins(&self) -> Vec<Pin> {
        let said = self.settings.workspaces.pin.iter().filter_map(|pin| Some((pin.workspace?, pin.output.as_deref()?)));
        let of = |(workspace, name): (u32, &str)| {
            let called = self.strips.monitors.iter().filter(move |(_, monitor)| monitor.is_called(name));
            called.map(move |(output, _)| Pin { workspace, output: *output }).collect::<Vec<_>>()
        };
        said.flat_map(of).collect()
    }

    /// The last matching placement wins each time the app maps the window. Repeating other rules could, for
    /// example, minimise a window just as the user brings it back from the tray.
    pub(crate) fn rule_window(&mut self, new: &mut NewWindow) {
        let first = !self.xdg.is_ruled(new.id);
        let info = self.xdg.info(new.id);
        let mut video = if first {
            is_picture(&info.title).then_some(Video { on_top: true, everywhere: true, suspended: false })
        } else {
            self.xdg.video(new.id)
        };
        let mut size = [None; 2];
        let mut maximise_by_rule = false;
        // A dialog is where its window is, and as large as it wants.
        let rules = self.settings.windows.rules_for(&info.app_id, &info.title).filter(|_| new.parent.is_none());
        for rule in rules {
            let output = rule.output.as_deref().and_then(|name| self.output_called(name));
            let workspace = rule.workspace.and_then(|number| self.workspace_numbered(number, output));
            if output.or(workspace.and_then(|workspace| self.output_with(workspace))).is_some() {
                (new.output, new.workspace) = (output, workspace);
            }
            if first {
                size = [rule.width.or(size[0]), rule.height.or(size[1])];
                new.floats = rule.floating.or(new.floats);
                if let Some(on_top) = rule.on_top {
                    new.state.level = if on_top { Level::Above } else { Level::Normal };
                    video.iter_mut().for_each(|video| video.on_top = false);
                }
                if let Some(everywhere) = rule.every_workspace {
                    new.state.sticky = everywhere;
                    video.iter_mut().for_each(|video| video.everywhere = false);
                }
                match rule.state {
                    Some(RuleState::Maximised) => maximise_by_rule = true,
                    Some(RuleState::Fullscreen) => new.state.fullscreen = true,
                    Some(RuleState::Minimised) => new.state.minimized = true,
                    None => {}
                }
            }
        }
        new.output = new.workspace.and_then(|workspace| self.output_with(workspace)).or(new.output);
        if first {
            if maximise_by_rule {
                new.state.maximized = true;
            } else if new.state.maximized
                && !new.state.fullscreen
                && video.is_none()
                && self.desktop.layout().opens_tiled(new)
            {
                new.state.maximized = false;
            }
        }
        self.xdg.size_by_rule(new, size.map(|side| side.map(|side| side.max(1).into())));
        if let Some(video) = &mut video {
            video.suspended = self.hides_others(new.id, new.state, new.output);
            new.state = video.give(new.state);
            new.floats = new.floats.or((!video.suspended).then_some(true));
        }
        self.xdg.set_video(new.id, video);
    }

    /// What the user says of the place of a video counts from then on.
    pub(crate) fn note_user(&mut self, window: WindowId, was: WindowState, is: WindowState) {
        if let Some(video) = self.xdg.video(window) {
            let (on_top, everywhere) =
                (video.on_top && is.level == was.level, video.everywhere && is.sticky == was.sticky);
            self.xdg.set_video(window, Some(Video { on_top, everywhere, ..video }));
        }
    }

    /// Whoever sets the state of a video may have read it before that was suspended, and changes nothing of it by that.
    pub(crate) fn keep_video(&self, command: &mut Command) {
        if let Command::SetState { window, state } = command
            && let Some(video) = self.xdg.video(*window)
        {
            *state = video.give(*state);
        }
    }

    /// Takes from the videos what their titles gave them for as long as they or a dialog of theirs would lie over all the
    /// others.
    pub(crate) fn fit_videos(&mut self) {
        for (window, video) in self.xdg.videos() {
            let layout = self.desktop.layout();
            let Some(state) = layout.window(window).map(|window| window.state) else { continue };
            let has_dialog = layout.all_windows().any(|other| other.parent == Some(window));
            let suspended = has_dialog || self.hides_others(window, state, self.window_output(window));
            if suspended != video.suspended {
                self.xdg.set_video(window, Some(Video { suspended, ..video }));
                self.apply_for_an_app(Command::SetState { window, state });
            }
            self.fit_player(window, suspended);
        }
    }

    /// Whether a window has its place from the desktop or covers more than half of what windows have of an output. All of
    /// its surfaces count, whatever it says that its own part of them is.
    fn hides_others(&self, window: WindowId, state: WindowState, on: Option<OutputId>) -> bool {
        let area = || self.desktop.layout().work_area(on?);
        let covers = || Some(surface_of(tree_size(self.xdg.surface(window)?)) > surface_of(area()?.size()) / 2.);
        // One that has a tile goes back to it, so it does not leave it because that is small.
        let is_placed = state.maximized || state.fullscreen || self.desktop.layout().is_placed(window);
        is_placed || covers().unwrap_or(false)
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

    /// The workspace with this number, or the last one where there are fewer. On the display that is named, if the number
    /// does not say which one it is on.
    fn workspace_numbered(&self, number: u32, on: Option<OutputId>) -> Option<WorkspaceId> {
        let layout = self.desktop.layout();
        let numbered = (1..=number as usize).rev().find_map(|number| layout.numbered(number));
        let on = on.filter(|_| !layout.has_each_number_once());
        let Some(on) = on.filter(|on| numbered.is_none_or(|found| self.output_with(found) != Some(*on))) else {
            return numbered;
        };
        layout.workspaces(on).take(number as usize).last().map(|workspace| workspace.id)
    }
}
