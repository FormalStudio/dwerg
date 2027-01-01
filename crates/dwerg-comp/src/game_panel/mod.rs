//! A popup borrows the keyboard and leaves the game's window and pointer constraint alone.
mod history;

use std::time::Duration;

use dwerg_layout::{OutputId, Point, WindowId};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_render::DeviceId;
use smithay::{
    input::pointer::{MotionEvent, PointerTarget},
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
    wayland::presentation::Refresh,
};

use crate::{State, TimerId, ring::nanos, scanout::Scanout};

#[derive(Default)]
pub(crate) struct Panel {
    owner: Option<WindowId>,
    pointer: Option<Point>,
    over: Option<WlSurface>,
    next: Option<TimerId>,
    updates: history::Updates,
}

impl Panel {
    pub fn active(&self) -> bool {
        self.owner.is_some()
    }
}

impl State {
    pub(crate) fn game_in_front(&self) -> Option<WindowId> {
        let id = self.desktop.layout().focus()?;
        let root = self.xdg.surface(id)?;
        (self.keyboard_focus().as_ref() == Some(root) && self.is_game(root)).then_some(id)
    }

    pub(crate) fn game_opened(&mut self, output: OutputId) {
        let Some(id) = self.game_in_front() else { return };
        tracing::info!("game panel opened");
        self.swallow_buttons();
        self.game_panel.owner = Some(id);
        self.game_panel.pointer = Some(self.pointer());
        self.release_game_keys();
        if let Some(rect) = self.outputs.rect(output) {
            self.pointer_put(Point::new(rect.x + rect.width / 2., rect.y + rect.height / 2.));
        }
        self.place_cursor();
        self.send_game_frames();
    }

    pub(crate) fn game_closed(&mut self) {
        if self.game_panel.active() {
            self.swallow_buttons();
            self.panel_motion(None);
        }
        let panel = std::mem::take(&mut self.game_panel);
        if let Some(timer) = panel.next {
            self.cancel(timer);
        }
        if let Some(at) = panel.pointer {
            tracing::info!("game panel closed");
            self.pointer_put(at);
            self.place_cursor();
        }
        // The frames that they held are still in what the next one tells.
        self.game_panel.updates = panel.updates;
    }

    pub(crate) fn game_focus_changed(&mut self) {
        if let Some(id) = self.game_panel.owner
            && self.game_in_front() != Some(id)
        {
            self.toggle_surface("game", Reason::Desktop);
        }
    }

    pub(crate) fn borrows_pointer(&self) -> bool {
        self.game_panel.active() && self.pointer_holder().is_some()
    }

    // A seat leave would deactivate the game's constraint, including a one-shot lock.
    pub(crate) fn panel_motion(&mut self, under: Option<(WlSurface, Point)>) {
        let seat = self.seats.seat().clone();
        let serial = SERIAL_COUNTER.next_serial();
        let time = self.input_time();
        let changed = self.game_panel.over.as_ref() != under.as_ref().map(|(on, _)| on);
        if changed && let Some(old) = self.game_panel.over.take().filter(Resource::is_alive) {
            PointerTarget::leave(&old, &seat, self, serial, time);
            PointerTarget::frame(&old, &seat, self);
        }
        if let Some((on, at)) = under {
            let event = MotionEvent { location: (at.x, at.y).into(), serial, time };
            if changed {
                PointerTarget::enter(&on, &seat, self, &event);
            } else {
                PointerTarget::motion(&on, &seat, self, &event);
            }
            PointerTarget::frame(&on, &seat, self);
            self.game_panel.over = Some(on);
        }
    }

    pub(crate) fn panel_button(&mut self, event: &smithay::input::pointer::ButtonEvent) {
        if let Some(on) = self.game_panel.over.clone() {
            let seat = self.seats.seat().clone();
            PointerTarget::button(&on, &seat, self, event);
            PointerTarget::frame(&on, &seat, self);
        }
    }

    /// Notes a new picture of the panel, when it holds up the game: a flip that changes another plane cannot tear.
    pub(crate) fn note_panel(&mut self, root: &WlSurface) {
        if !self.game_panel.active() || self.shell_popup() != Some(root) {
            return;
        }
        if self.shell_output(root).is_some_and(|output| self.game_display(output, None).2) {
            let now = nanos(self.now());
            self.game_panel.updates.push(now);
        }
    }

    fn game_display(&self, output: OutputId, drawn_on: Option<DeviceId>) -> (String, String, bool) {
        let (driver, card, tears) = self.backend.game_display(output, drawn_on);
        (driver, card, tears || self.surfaces.faults.tears)
    }

    pub(crate) fn waits_for_game(&self, root: &WlSurface) -> bool {
        self.game_panel.active()
            && self.shell_popup() == Some(root)
            && self
                .shell_output(root)
                .is_some_and(|output| matches!(self.backend.refresh(output), Refresh::Variable(_)))
    }

    fn send_game_frames(&mut self) {
        let Some(id) = self.game_panel.owner else { return };
        let Some(output) = self.window_output(id) else { return };
        let now = nanos(self.now());
        let Some(root) = self.xdg.surface(id) else { return };
        let refresh = self.backend.refresh(output);
        let (driver, card, tearing) = self.game_display(output, self.drawn_on(root));
        let (records, since) = self.frames.game_history(output, root);
        let sample = history::summarize(records, since, now, &self.game_panel.updates, refresh);
        let variable = matches!(refresh, Refresh::Variable(_));
        let can_vary = variable || self.backend.offers().iter().any(|o| o.id == output && o.can_vary == Some(true));
        let flags = u32::from(can_vary)
            | u32::from(variable) << 1
            | u32::from(tearing) << 2
            | u32::from(self.xdg.x11_window(id).is_some()) << 3;
        let reason = match sample.scanout {
            Scanout::Shown => "Straight to the screen",
            Scanout::Desktop => "Windowed",
            Scanout::Overlay => "An overlay is open",
            Scanout::Cursor => "The pointer needs drawing",
            Scanout::Asked => "A desktop control is open",
            Scanout::Size => "The picture needs scaling",
            Scanout::Buffer => "The graphics card declined the buffer",
            Scanout::Several => "The game has several surfaces",
            Scanout::Busy => "The display is changing modes",
            Scanout::Unlisted => "Another surface is visible",
        };
        for model in self.shell_models().iter().filter(|d| d.version() >= 12) {
            model.game_frames(
                id.raw(),
                output.raw(),
                flags,
                sample.fps,
                sample.average,
                sample.p99,
                sample.worst,
                sample.hitches,
                sample.click,
                reason.to_owned(),
                driver.clone(),
                card.clone(),
                sample.graph.clone(),
            );
        }
        self.game_panel.next = Some(self.after(Duration::from_millis(100), |state| {
            #[cfg(feature = "test-control")]
            if let Some(log) = &mut state.frames.log {
                log.game_wakeups += 1;
            }
            state.game_panel.next = None;
            state.send_game_frames();
        }));
    }
}
