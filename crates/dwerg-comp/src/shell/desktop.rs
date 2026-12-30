//! `dwerg_desktop_v1`: the layout told to the shell, and the shell's commands.

use std::time::Duration;

use dwerg_layout::{Change, Command, Level, OutputId, Point, Rect, View, WindowId, WorkspaceId};
use dwerg_protocol::server::{
    dwerg_desktop_v1::{Answer, DwergDesktopV1, Error, OutputFlags, OverviewState, Request, WindowState},
    dwerg_input_method_v1::Modifiers,
    dwerg_surface_v1::Reason,
};
use smithay::{
    input::keyboard::LedState,
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, Resource, WEnum, backend::ClientId, protocol::wl_surface::WlSurface,
    },
    wayland::Dispatch2,
};

use crate::{State, protocols::Of};

pub struct Object;

fn overview_state(view: View) -> OverviewState {
    match view {
        View::Desktop => OverviewState::Closed,
        View::Windows => OverviewState::Windows,
        View::Apps => OverviewState::Apps,
    }
}

impl State {
    /// The whole model, for a shell that has just come.
    pub(super) fn send_model(&self, to: &DwergDesktopV1) {
        let layout = self.desktop.layout();
        for output in layout.outputs() {
            self.send_output(to, output.id);
            for workspace in layout.workspaces(output.id) {
                self.send_workspace(to, workspace.id);
                self.send_workspace_layout(to, workspace.id);
            }
        }
        layout.windows().for_each(|window| self.send_window(to, window.id));
        to.focus(self.listed(layout.focus()));
        let state = overview_state(self.desktop.view());
        if self.desktop.overview_moves() {
            to.overview(state)
        } else {
            to.overview_settled(state)
        }
        self.send_layouts(to);
        to.awake(self.awake_for());
        to.lock_keys(self.shell.lock_keys);
        to.locked(self.is_locked().into());
        self.send_brightness(to);
        self.send_night_light(to);
        self.send_a11y(to);
        if to.version() >= 11 {
            to.x11(self.x11_runs());
        }
        to.done();
        self.send_shares(to);
        self.send_question(to);
    }

    /// Those that follow.
    pub(crate) fn shell_desktops(&self) -> impl Iterator<Item = &DwergDesktopV1> {
        self.shell.desktops.iter()
    }

    /// What is different, for a shell that follows.
    pub(crate) fn tell_shell(&mut self, changes: &[Change]) {
        let mut gone = Vec::new();
        for change in changes {
            match change {
                Change::Window(id) if self.listed(Some(*id)) != 0 => _ = self.shell.listed.insert(*id),
                Change::WindowRemoved(id) => {
                    self.stop_asking(*id);
                    gone.extend(self.shell.listed.take(id));
                }
                _ => {}
            }
        }
        let focused = changes.iter().find_map(|change| if let Change::Focus(id) = change { *id } else { None });
        let answered = focused.filter(|id| self.stop_asking(*id));
        self.list_windows(changes);
        self.feedback_changed(changes);
        // It is told nothing of places, which change with every step of a drag.
        let is_news = |change: &Change| !matches!(change, Change::Place(_) | Change::Stacking(_));
        if changes.iter().any(is_news) {
            self.tell_menu();
        }
        let other_layouts = self.other_layouts();
        let is_told = changes.iter().any(is_news) || !other_layouts.is_empty();
        for to in self.shell.desktops.iter().filter(|_| is_told) {
            for change in changes {
                match change {
                    Change::Output(id) => self.send_output(to, *id),
                    Change::OutputRemoved(id) => to.output_removed(id.raw()),
                    Change::Workspace(id) => self.send_workspace(to, *id),
                    Change::WorkspaceRemoved(id) => to.workspace_removed(id.raw()),
                    Change::Window(id) => self.send_window(to, *id),
                    Change::WindowRemoved(id) if gone.contains(id) => to.window_removed(id.raw()),
                    Change::Focus(id) => {
                        answered.iter().for_each(|id| self.send_window(to, *id));
                        to.focus(self.listed(*id));
                    }
                    Change::WindowRemoved(_) | Change::Place(_) | Change::Stacking(_) => {}
                }
            }
            other_layouts.iter().for_each(|id| self.send_workspace_layout(to, *id));
            to.done();
        }
        self.place_window_dialogs();
        let moves = |change: &Change| !matches!(change, Change::Focus(_));
        let moved = changes.iter().any(moves);
        if moved && self.desktop.has_overview() {
            self.lay_labels();
        }
        for change in changes {
            if let Change::WindowRemoved(id) = change {
                self.drop_hover(*id);
            }
        }
    }

    /// The number of a window the shell knows, or 0 for one that is in no list.
    fn listed(&self, window: Option<WindowId>) -> u32 {
        let window = window.and_then(|id| self.desktop.layout().window(id));
        window.filter(|window| window.standing.is_listed()).map_or(0, |window| window.id.raw())
    }

    /// A window calls itself something else.
    pub(crate) fn window_changed(&mut self, surface: &WlSurface) {
        let window = self.xdg.window(surface);
        self.shell.renamed.extend(window);
        // Its title bar has the title.
        if let Some(id) = window.filter(|id| self.bar_height(*id) > 0.) {
            self.frame_window(id);
        }
    }

    /// The user says something else of apps, which can make a game of a window or none.
    pub(crate) fn apps_changed(&mut self) {
        self.shell.renamed.extend(self.desktop.layout().windows().map(|window| window.id));
    }

    /// Tells those that follow of new names, ten times a second at most. An app can change its title without an end, and a
    /// client that has too much to read is ended.
    pub(crate) fn tell_names(&mut self) {
        if self.shell.told_names {
            return;
        }
        let mut renamed = std::mem::take(&mut self.shell.renamed);
        renamed.retain(|id| self.desktop.layout().window(*id).is_some());
        if !renamed.is_empty() {
            self.shell.told_names = true;
            self.after(Duration::from_millis(100), |state| {
                state.shell.told_names = false;
                state.tell_names();
            });
            self.tell_shell(&renamed.into_iter().map(Change::Window).collect::<Vec<_>>());
        }
    }

    /// The connections that follow the model.
    pub(crate) fn shell_models(&self) -> &[DwergDesktopV1] {
        &self.shell.desktops
    }

    /// A key of the shell's was pressed.
    pub(crate) fn tell_action(&self, name: &str) {
        let local = matches!(name, "brightness-up-here" | "brightness-down-here");
        for to in &self.shell.desktops {
            if local
                && to.version() >= 8
                && let Some(output) = self.output_in_use()
            {
                to.action_on(name.to_owned(), output.raw());
            } else {
                to.action(name.to_owned());
            }
        }
    }

    /// Another keyboard layout is in use, or there are other ones.
    pub(crate) fn tell_layouts(&self, others: bool) {
        for to in &self.shell.desktops {
            if others {
                self.send_layouts(to);
            } else {
                to.active_layout(self.layout_in_use());
            }
        }
        self.tell_lock_of_layouts(others);
    }

    /// The lights of the keyboard are others.
    pub(crate) fn tell_lock_keys(&mut self, lights: LedState) {
        let mut on = Modifiers::empty();
        on.set(Modifiers::CapsLock, lights.caps == Some(true));
        on.set(Modifiers::NumLock, lights.num == Some(true));
        if std::mem::replace(&mut self.shell.lock_keys, on) != on {
            self.shell.desktops.iter().for_each(|to| to.lock_keys(on));
        }
    }

    pub(crate) fn tell_awake(&self) {
        self.shell.desktops.iter().for_each(|to| to.awake(self.awake_for()));
    }

    pub(crate) fn tell_locked(&self) {
        self.shell_desktops().for_each(|to| to.locked(self.is_locked().into()));
    }

    pub(super) fn tell_overview(&self) {
        let state = overview_state(self.desktop.view());
        for to in &self.shell.desktops {
            to.overview(state);
        }
    }

    pub(super) fn tell_overview_settled(&self) {
        let state = overview_state(self.desktop.view());
        self.shell.desktops.iter().for_each(|to| to.overview_settled(state));
    }

    fn send_output(&self, to: &DwergDesktopV1, id: OutputId) {
        let (Some(info), Some(rect)) = (self.outputs.info(id), self.outputs.rect(id)) else { return };
        let mut flags = OutputFlags::empty();
        flags.set(OutputFlags::Builtin, info.builtin);
        flags.set(OutputFlags::Primary, self.desktop.layout().primary_output() == Some(id));
        let (x, y, width, height) = (rect.x as i32, rect.y as i32, rect.width as i32, rect.height as i32);
        to.output(id.raw(), info.name.clone(), info.identity.label(), x, y, width, height, info.scale, flags);
        if to.version() >= 11 {
            let [maker, model, serial] =
                [&info.identity.maker, &info.identity.model, &info.identity.serial].map(ToOwned::to_owned);
            to.monitor(id.raw(), maker, model, serial);
            self.send_zoom(to, id);
        }
    }

    fn send_workspace(&self, to: &DwergDesktopV1, id: WorkspaceId) {
        let layout = self.desktop.layout();
        for output in layout.outputs() {
            if let Some(index) = layout.workspaces(output.id).position(|workspace| workspace.id == id) {
                let active = layout.active_workspace(output.id) == Some(id);
                let called = layout.called(id).unwrap_or(0);
                to.workspace(id.raw(), output.id.raw(), index as u32, called, active.into());
            }
        }
    }

    fn send_window(&self, to: &DwergDesktopV1, id: WindowId) {
        let Some(window) = self.desktop.layout().window(id).filter(|window| window.standing.is_listed()) else {
            return;
        };
        let info = self.xdg.info(id);
        let mut state = WindowState::empty();
        state.set(WindowState::Minimized, window.state.minimized);
        state.set(WindowState::Maximized, window.state.maximized);
        state.set(WindowState::Fullscreen, window.state.fullscreen);
        state.set(WindowState::Above, window.state.level != Level::Normal);
        state.set(WindowState::Sticky, window.state.sticky);
        state.set(WindowState::Urgent, self.asks(id));
        state.set(WindowState::Hanging, self.hangs(id));
        state.set(WindowState::Attached, self.desktop.layout().attached_to(id).is_some());
        state.set(WindowState::Game, self.xdg.surface(id).is_some_and(|root| self.is_game(root)));
        to.window(id.raw(), window.workspace.raw(), self.listed(window.parent), info.app_id, info.title, state);
    }
}

impl Dispatch2<DwergDesktopV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergDesktopV1,
        request: Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        match request {
            Request::LayoutProvider { id } => state.layout_provider(object, id),
            Request::LayoutAnswer { serial, tree } => state.layout_answer(object, serial, &tree),
            Request::RecordingSource { output, window, source } => {
                use smithay::wayland::image_capture_source::{ImageCaptureSource, ImageCaptureSourceData};
                let image = ImageCaptureSource::new();
                image.add_instance(&init.init(source, ImageCaptureSourceData { source: image.clone() }));
                image.user_data().insert_if_missing_threadsafe(|| crate::protocols::Recording);
                if state.is_locked() {
                    return;
                }
                let target = match WindowId::new(window) {
                    Some(id) if state.desktop.layout().is_visible(id) && state.listed(Some(id)) != 0 => Of::Window(id),
                    None if let Some(id) = OutputId::new(output) => Of::Output(id),
                    _ => return,
                };
                image.user_data().insert_if_missing_threadsafe(|| target);
            }
            Request::CaptureFrozen { serial, source } => {
                use smithay::wayland::image_capture_source::{ImageCaptureSource, ImageCaptureSourceData};
                let image = ImageCaptureSource::new();
                image.add_instance(&init.init(source, ImageCaptureSourceData { source: image.clone() }));
                state.frozen_source(serial, &image);
            }
            Request::CaptureWindow { window, source } => {
                use smithay::wayland::image_capture_source::{ImageCaptureSource, ImageCaptureSourceData};
                let image = ImageCaptureSource::new();
                image.add_instance(&init.init(source, ImageCaptureSourceData { source: image.clone() }));
                let layout = state.desktop.layout();
                if !state.is_locked()
                    && let Some(id) = WindowId::new(window)
                    && layout.is_visible(id)
                    && state.listed(Some(id)) != 0
                {
                    image.user_data().insert_if_missing_threadsafe(|| Of::Window(id));
                }
            }
            Request::CaptureTargets { output } => {
                let layout = state.desktop.layout();
                if !state.is_locked()
                    && let Some(area) = OutputId::new(output).and_then(|id| state.outputs.rect(id))
                {
                    let visible = |w: &dwerg_layout::Window| {
                        w.standing.is_listed() && layout.is_visible(w.id) && w.rect.meets(area)
                    };
                    for id in layout.stacked_among(visible).into_iter().rev() {
                        if let Some(w) = layout.window(id) {
                            let r = w.rect;
                            object.capture_target(id.raw(), r.x - area.x, r.y - area.y, r.width, r.height);
                        }
                    }
                }
                object.capture_ready(output);
            }
            Request::ActivateWindow { window } => {
                if let Some(window) = WindowId::new(window).filter(|window| !state.switch_goes_to(*window)) {
                    state.show(View::Desktop);
                    state.apply(Command::ActivateWindow(window));
                }
            }
            Request::SelectWindow { window } => {
                WindowId::new(window).into_iter().for_each(|window| state.select_in_switch(window));
            }
            Request::CloseWindow { window } => {
                if let Some(window) = WindowId::new(window) {
                    state.close_window(window);
                }
            }
            Request::WaitForWindow { window } => {
                WindowId::new(window).into_iter().for_each(|window| state.wait_for_window(window));
            }
            Request::EndWindow { window } => {
                WindowId::new(window).into_iter().for_each(|window| state.end_window(window));
            }
            Request::SetWindowState { window, state: which, on } => {
                let window = WindowId::new(window).and_then(|id| state.desktop.layout().window(id));
                let Some((id, mut now)) = window.map(|window| (window.id, window.state)) else { return };
                let on = on != 0;
                match which {
                    WEnum::Value(WindowState::Minimized) => now.minimized = on,
                    WEnum::Value(WindowState::Maximized) => now.maximized = on,
                    WEnum::Value(WindowState::Fullscreen) => now.fullscreen = on,
                    WEnum::Value(WindowState::Above) => now.level = if on { Level::Above } else { Level::Normal },
                    WEnum::Value(WindowState::Sticky) => now.sticky = on,
                    _ => return object.post_error(Error::InvalidState, "not one state the shell can set"),
                }
                state.change_state(id, |state| *state = now);
            }
            Request::MoveWindow { window, workspace } => {
                if let (Some(window), Some(workspace)) = (WindowId::new(window), WorkspaceId::new(workspace)) {
                    state.apply(Command::MoveToWorkspace { window, workspace });
                }
            }
            Request::ActOnWindow { window, action } => match action {
                WEnum::Value(action) if action.bits().count_ones() == 1 => {
                    WindowId::new(window).into_iter().for_each(|window| state.act_on(window, action));
                }
                _ => object.post_error(Error::InvalidState, "not one thing to do with a window"),
            },
            Request::ActivateWorkspace { workspace } => {
                if let Some(workspace) = WorkspaceId::new(workspace) {
                    state.apply(Command::ActivateWorkspace(workspace));
                }
            }
            Request::ShowOverview { state: view } => match view {
                WEnum::Value(OverviewState::Closed) => state.show(View::Desktop),
                WEnum::Value(OverviewState::Windows) => state.show(View::Windows),
                WEnum::Value(OverviewState::Apps) => state.show(View::Apps),
                _ => object.post_error(Error::InvalidState, "not a state of the overview"),
            },
            Request::KeepAwake { seconds } => state.keep_awake(match seconds {
                0 => None,
                u32::MAX => Some(None),
                seconds => Some(Some(seconds)),
            }),
            Request::SetExtraBrightness { enabled } => state.boost_panel(enabled != 0),
            Request::SetPlace { latitude, longitude } => state.set_place(latitude, longitude),
            Request::SkipNightLight { skip } => state.skip_night(skip != 0),
            Request::SetRoomLight { kelvin } => state.set_room_light((kelvin != 0).then_some(kelvin)),
            Request::OfferColourProfile { output, path } => {
                if let Some(output) = OutputId::new(output) {
                    state.offer_profile(output, path.map(Into::into));
                }
            }
            Request::PlaceX11 { panel, x, y } => {
                let surface = state.shell.of(&panel).map(|panel| (panel.surface.clone(), panel.on));
                let at = surface.and_then(|(root, on)| Some((state.shell_part(&root, Rect::new(x, y, 0., 0.))?, on)));
                let (x, y) = at.map_or((0, 0), |(at, on)| state.hang_x11_menus(Point::new(at.x, at.y), on));
                object.x11_place(x, y);
            }
            Request::VisualAlert => state.flash(),
            Request::Lock => state.lock_slowly(),
            Request::SetLayout { index } => state.set_layout(index),
            Request::SetWorkspaceLayout { workspace, layout } => {
                if let Some(workspace) = WorkspaceId::new(workspace) {
                    state.set_workspace_layout(workspace, layout.as_deref());
                }
            }
            Request::SetOutputLayout { output, layout } => {
                if let Some(output) = OutputId::new(output) {
                    state.set_output_layout(output, layout.as_deref());
                }
            }
            Request::SetDisplays { arrangement } => match arrangement {
                WEnum::Value(way) => state.set_displays(way),
                WEnum::Unknown(_) => object.post_error(Error::InvalidState, "not a way to use the displays"),
            },
            Request::SetDirection { rtl } => state.shell.is_rtl = rtl != 0,
            Request::Answer { serial, answer } => state.answered(serial, answer.into_result().unwrap_or(Answer::Deny)),
            Request::EndSession { how } => match how {
                WEnum::Value(how) => {
                    #[cfg(feature = "test-control")]
                    state.input.done.push(format!("end {how:?}"));
                    state.end_session(how);
                }
                WEnum::Unknown(_) => object.post_error(Error::InvalidState, "not a way to end the session"),
            },
            Request::ChooseDisplay { serial, output } => {
                OutputId::new(output).into_iter().for_each(|id| state.choose_to_share(serial, Of::Output(id)));
            }
            Request::ChooseWindow { serial, window } => {
                WindowId::new(window).into_iter().for_each(|id| state.choose_to_share(serial, Of::Window(id)));
            }
            Request::ChooseArea { serial, output, x, y, width, height } => {
                if let Some(output) = OutputId::new(output) {
                    state.choose_area(serial, output, [x, y, width, height]);
                }
            }
            Request::Remember { serial } => state.remember_share(serial),
            Request::EndShare { share } => state.end_share(share),
            Request::ToggleSurface { name } => state.toggle_surface(&name, Reason::Request),
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergDesktopV1) {
        state.layout_provider(object, String::new());
        state.shell.desktops.retain(|desktop| desktop != object);
        if state.shell.desktops.is_empty() {
            state.boost_panel(false);
        }
        state.forget_chosen();
    }
}
