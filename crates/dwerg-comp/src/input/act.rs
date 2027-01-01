//! Carries out what a key, a gesture, the corner or a click on a title bar stands for. The one place that does.

use dwerg_layout::{Ask, Command, OutputId, Spot, Tile, View, WindowId, WindowState, WorkspaceId};
use dwerg_protocol::server::{dwerg_desktop_v1::WindowAction, dwerg_surface_v1::Reason};
use dwerg_settings::{
    Action,
    keys::{Corner, Cycle, Scope, Side, Works},
};

use crate::{State, lock::Why, output::same_place};

impl State {
    /// Does it to what is in use.
    pub(crate) fn act(&mut self, action: Action) {
        #[cfg(feature = "test-control")]
        self.input.done.push(action.name().to_owned());
        let goes_on = matches!(action, Action::Switch { .. } | Action::ChooseLayout | Action::Displays);
        if !goes_on && action.works() != Works::Always {
            self.end_held(Reason::Key);
        }
        match action {
            Action::Overview => self.show(match self.desktop.view() {
                View::Desktop => View::Windows,
                _ => View::Desktop,
            }),
            Action::Apps => self.show(if self.desktop.view() == View::Apps { View::Desktop } else { View::Apps }),
            Action::OverviewNext => self.show(match self.desktop.view() {
                View::Desktop => View::Windows,
                _ => View::Apps,
            }),
            Action::OverviewPrevious => self.show(match self.desktop.view() {
                View::Apps => View::Windows,
                _ => View::Desktop,
            }),
            Action::Surface(name) => self.toggle_surface(name, Reason::Key),
            Action::Tell(name @ ("screenshot" | "screenshot-window" | "screenshot-screen" | "record")) => {
                self.take_snapshot(name)
            }
            Action::Tell(name) => self.tell_action(name),
            Action::Close => {
                if let Some(window) = self.window_in_use() {
                    self.close_window(window);
                }
            }
            Action::Minimise => self.change_window(|state| state.minimized = true),
            Action::Maximise => self.change_window(|state| state.maximized = true),
            Action::Unmaximise => self.change_window(|state| state.maximized = false),
            Action::ToggleMaximised => self.change_window(|state| state.maximized = !state.maximized),
            Action::Restore => self.restore(),
            Action::Fullscreen => self.change_window(|state| state.fullscreen = !state.fullscreen),
            Action::Tile(Side::Left) => self.tile(Tile::Left),
            Action::Tile(Side::Right) => self.tile(Tile::Right),
            Action::Tile(Side::Up) => self.tile(Tile::Top),
            Action::Tile(Side::Down) => self.tile(Tile::Bottom),
            Action::TileCorner(Corner::TopLeft) => self.tile(Tile::TopLeft),
            Action::TileCorner(Corner::TopRight) => self.tile(Tile::TopRight),
            Action::TileCorner(Corner::BottomLeft) => self.tile(Tile::BottomLeft),
            Action::TileCorner(Corner::BottomRight) => self.tile(Tile::BottomRight),
            Action::Move => self.act_in_use(WindowAction::Move),
            Action::Resize => self.act_in_use(WindowAction::Resize),
            Action::WindowMenu => {
                if let Some(window) = self.window_in_use() {
                    self.open_window_menu(window, None);
                }
            }
            Action::ToDisplay(side) => {
                if let Some(window) = self.window_in_use() {
                    self.send_to_output(window, side);
                }
            }
            Action::Workspace(number) => self.go_to_number(number.into(), Self::go_to),
            Action::WorkspaceNext => self.go_to(self.occupied_beside(1)),
            Action::WorkspacePrevious => self.go_to(self.occupied_beside(-1)),
            Action::WorkspaceFirst => self.go_to(self.occupied_workspaces().first().copied()),
            Action::WorkspaceLast => self.go_to(self.occupied_workspaces().last().copied()),
            Action::ToWorkspace(number) => self.go_to_number(number.into(), Self::take_to),
            Action::ToWorkspaceNext => self.take_to(self.workspace_beside(1)),
            Action::ToWorkspacePrevious => self.take_to(self.workspace_beside(-1)),
            Action::ToWorkspaceFirst => self.take_to(self.workspaces_in_use().first().copied()),
            Action::ToWorkspaceLast => self.take_to(self.workspaces_in_use().last().copied()),
            Action::InputNext if !self.is_locked() && !self.settings.keyboard.input_methods.is_empty() => {
                self.tell_action("source-next");
            }
            Action::InputPrevious if !self.is_locked() && !self.settings.keyboard.input_methods.is_empty() => {
                self.tell_action("source-previous");
            }
            Action::InputNext => self.next_layout(1),
            Action::InputPrevious => self.next_layout(-1),
            Action::Float => self.toggle_floating(),
            Action::Focus(side) => {
                let before = self.desktop.layout().focus();
                self.focus_toward(side);
                if let Some(window) = self.desktop.layout().focus().filter(|id| Some(*id) != before) {
                    if let Some(timer) = self.input.glide.take() {
                        self.cancel(timer);
                    }
                    self.glide_to(window, self.pointer(), self.now());
                }
            }
            Action::MoveTo(side) => self.move_toward(side),
            Action::IntoColumn(side) => self.ask_for_column(side),
            Action::NextSize => self.ask_layout(Ask::NextSize),
            Action::PreviousSize => self.ask_layout(Ask::Turn),
            Action::ChooseLayout => self.choose_layout(),
            Action::Displays => self.choose_displays(),
            Action::Lock => self.lock_slowly(Why::Key),
            Action::RestoreShortcuts => self.restore_shortcuts(),
            Action::StopInputCapture => self.stop_capture(),
            // The record of each says which package it waits for.
            Action::Switch { which: Cycle::Regions | Cycle::RegionsAtOnce, .. } | Action::RotationLock => {
                tracing::info!(action = action.name(), "nothing does this yet")
            }
            Action::Zoom => self.toggle_zoom(),
            Action::ZoomIn => self.zoom_by(1.),
            Action::ZoomOut => self.zoom_by(-1.),
            Action::Switch { which, back } => self.switch(which, back),
        }
    }

    /// What the bindings with a scope are for on the workspace in use.
    pub(crate) fn key_scope(&self) -> Scope {
        let layout = self.desktop.layout();
        let on = self.output_with_keys().and_then(|output| layout.active_workspace(output));
        if on.is_none_or(|on| layout.is_free(on)) { Scope::Free } else { Scope::Tiled }
    }

    fn window_in_use(&self) -> Option<WindowId> {
        self.desktop.layout().focus()
    }

    fn change_window(&mut self, change: impl FnOnce(&mut WindowState)) {
        if let Some(window) = self.window_in_use() {
            self.change_state(window, change);
        }
    }

    /// The user changes the state of a window.
    pub(crate) fn change_state(&mut self, window: WindowId, change: impl FnOnce(&mut WindowState)) {
        let Some(now) = self.desktop.layout().window(window) else { return };
        let (was, listed) = (now.state, now.standing.is_listed());
        let mut state = was;
        change(&mut state);
        // Nothing would bring back one that is in no list.
        state.minimized &= listed || was.minimized;
        self.note_user(window, was, state);
        self.apply(Command::SetState { window, state });
    }

    fn act_in_use(&mut self, action: WindowAction) {
        if let Some(window) = self.window_in_use() {
            self.act_on(window, action);
        }
    }

    /// At an edge, and from there back to its own size.
    fn tile(&mut self, to: Tile) {
        let Some(window) = self.window_in_use() else { return };
        let is_there = self.desktop.layout().tile(window) == Some(to);
        self.put(window, if is_there { Spot::Own } else { Spot::Edge(to) });
        self.offer_room(window);
    }

    fn restore(&mut self) {
        let layout = self.desktop.layout();
        let Some(window) = self.window_in_use().and_then(|id| layout.window(id)) else { return };
        if layout.tile(window.id).is_some() || window.state.maximized && !window.state.fullscreen {
            self.put(window.id, Spot::Own);
        }
    }

    fn put(&mut self, window: WindowId, spot: Spot) {
        let on = self.desktop.layout().window(window).map(|window| window.workspace);
        if let Some(on) = on {
            self.apply(Command::Put { window, on, spot });
        }
    }

    /// The output whose workspaces keys go through: that of the window in use, or the primary one when it has only one.
    fn output_of_keys(&self) -> Option<OutputId> {
        let layout = self.desktop.layout();
        let several = |output: &OutputId| layout.workspaces(*output).count() > 1;
        self.output_with_keys().filter(several).or_else(|| layout.primary_output())
    }

    fn workspaces_in_use(&self) -> Vec<WorkspaceId> {
        let layout = self.desktop.layout();
        self.output_of_keys().into_iter().flat_map(|output| layout.workspaces(output)).map(|of| of.id).collect()
    }

    fn occupied_workspaces(&self) -> Vec<WorkspaceId> {
        self.workspaces_in_use().into_iter().filter(|id| self.desktop.layout().occupied(*id)).collect()
    }

    fn occupied_beside(&self, by: isize) -> Option<WorkspaceId> {
        let layout = self.desktop.layout();
        let active = layout.active_workspace(self.output_of_keys()?)?;
        let all = self.workspaces_in_use();
        let mut at = all.iter().position(|id| *id == active)?;
        loop {
            at = at.checked_add_signed(by)?;
            let id = *all.get(at)?;
            if layout.occupied(id) {
                return Some(id);
            }
        }
    }

    // Use the layout's destination, not the tile's transient position during a scroll.
    // pointer_put updates hover without letting intermediate windows steal keyboard focus.
    fn glide_to(&mut self, id: WindowId, from: dwerg_layout::Point, start: dwerg_anim::Time) {
        use dwerg_layout::Point;
        self.input.glide = None;
        let layout = self.desktop.layout();
        if !self.settings.windows.pointer_follows_focus
            || self.is_locked()
            || self.input.hold.is_some()
            || self.hand_on().is_some()
            || self.desktop.view() != View::Desktop
            || layout.focus() != Some(id)
        {
            return;
        }
        let Some(window) = layout.window(id) else { return };
        let Some(screen) = self.window_output(id).and_then(|output| self.outputs.rect(output)) else { return };
        let rect = window.rect;
        if !screen.meets(rect) {
            return;
        }
        let x = (rect.x.max(screen.x) + (rect.x + rect.width).min(screen.x + screen.width)) / 2.;
        let y = (rect.y.max(screen.y) + (rect.y + rect.height).min(screen.y + screen.height)) / 2.;
        let t = if self.settings.motion.reduced { 1. } else { ((self.now() - start).as_secs_f64() / 0.18).min(1.) };
        let ease = t * t * (3. - 2. * t);
        let at = Point::new(from.x + (x - from.x) * ease, from.y + (y - from.y) * ease);
        if self.is_on_output(at) {
            self.pointer_put(at);
        }
        if t < 1. {
            self.input.glide =
                Some(self.after(std::time::Duration::from_millis(8), move |s| s.glide_to(id, from, start)));
        }
    }

    fn workspace_beside(&self, by: isize) -> Option<WorkspaceId> {
        let active = self.desktop.layout().active_workspace(self.output_of_keys()?)?;
        let all = self.workspaces_in_use();
        let at = all.iter().position(|id| *id == active)?;
        all.get(at.checked_add_signed(by)?).copied()
    }

    fn go_to(&mut self, workspace: Option<WorkspaceId>) {
        if let Some(workspace) = workspace {
            self.apply(Command::ActivateWorkspace(workspace));
        }
    }

    /// Goes to the workspace with a number. Where each display has its own ones that can lead to another display, and the
    /// pointer goes along unless a hand holds something: the next app opens where it is.
    fn go_to_number(&mut self, number: usize, go: fn(&mut Self, Option<WorkspaceId>)) {
        let before = self.output_with_keys();
        go(self, self.desktop.layout().numbered(number));
        let (now, at) = (self.output_with_keys(), self.output_in_use());
        if now == before || now == at || self.hand_on().is_some() || !self.desktop.layout().has_each_number_once() {
            return;
        }
        if let Some((from, to)) = at.and_then(|id| self.outputs.rect(id)).zip(now.and_then(|id| self.outputs.rect(id)))
        {
            self.pointer_put(same_place(self.pointer(), from, to));
        }
    }

    /// Goes there with the window in use, which stays in use.
    fn take_to(&mut self, workspace: Option<WorkspaceId>) {
        let (Some(window), Some(workspace)) = (self.window_in_use(), workspace) else { return };
        self.apply(Command::MoveToWorkspace { window, workspace });
        self.apply(Command::ActivateWorkspace(workspace));
    }
}
