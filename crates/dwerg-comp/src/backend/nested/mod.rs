//! A backend that shows its outputs as windows of another compositor, to try things out in a session that is there.
//!
//! It draws with Mesa's software renderer and hands the pictures over in shared memory, so it needs nothing of its host
//! but `xdg-shell`. A window is as large as its output, whatever the host would have it be.

mod host;

use std::time::Duration;

use calloop_wayland_source::WaylandSource;
use dwerg_layout::{OutputId, Point};
use dwerg_render::{DeviceId, Image, Offscreen, Renderer};
use dwerg_scene::{Frame, Time};
use smithay::{
    reexports::{
        calloop::LoopHandle, wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    },
    utils::Transform,
    wayland::presentation::Refresh,
};
use wayland_client::Connection;

use self::host::{Event, Host};
use super::{
    Backend, BackendError, OutputInfo, Schedule, Submission, Submitted, Wanted, Way, headless::HeadlessOutput,
};
use crate::{State, frame::Presented, input::HandEvent, output::Identity};

struct Screen {
    info: OutputInfo,
    target: Offscreen,
    period: Duration,
}

/// Outputs in windows.
pub struct Nested {
    renderer: Renderer,
    screens: Vec<Screen>,
    host: Host,
}

/// Mesa's software renderer.
const DEVICE: DeviceId = DeviceId(0);

/// Connects to the compositor that `WAYLAND_DISPLAY` names, and opens a window there for each of these. Of what an output
/// can be told, a window has a size, a scale, a rate and a notch.
pub fn open(handle: &LoopHandle<'static, State>, outputs: &[HeadlessOutput]) -> Result<Box<dyn Backend>, BackendError> {
    let failed =
        |error: &dyn std::fmt::Display| BackendError::Unavailable(format!("the compositor around it: {error}"));
    let connection = Connection::connect_to_env().map_err(|e| failed(&e))?;
    let (mut host, mut queue) = Host::new(&connection).map_err(|e| failed(&e))?;
    let mut renderer = Renderer::software()?;
    let mut screens = Vec::new();
    for (number, output) in (1..).zip(outputs) {
        let id = OutputId::new(number).ok_or_else(|| failed(&"too many outputs"))?;
        let name = format!("NESTED-{number}");
        host.open(id, &name, output.size);
        let identity = Identity { model: format!("Window {number}"), connector: name.clone(), ..Identity::default() };
        let info = OutputInfo {
            id,
            device: DEVICE,
            name,
            identity,
            size: output.size,
            transform: Transform::Normal,
            millimetres: (0, 0),
            scale: output.scale,
            refresh: output.refresh * 1000,
            builtin: output.notch.is_some(),
            notch: output.notch_rect(),
        };
        let period = Duration::from_nanos(1_000_000_000_000 / info.refresh.max(1) as u64);
        screens.push(Screen { target: renderer.offscreen(output.size)?, info, period });
    }
    while !host.is_configured() {
        queue.blocking_dispatch(&mut host).map_err(|e| failed(&e))?;
    }
    let source = WaylandSource::new(connection, queue);
    let inserted = handle.insert_source(source, |(), queue, state| {
        let Some(nested) = state.backend::<Nested>() else { return Ok(0) };
        let count = queue.dispatch_pending(&mut nested.host)?;
        for event in nested.host.take() {
            state.hear_host(event);
        }
        Ok(count)
    });
    inserted.map_err(|e| failed(&e))?;
    Ok(Box::new(Nested { renderer, screens, host }))
}

impl Nested {
    fn screen(&self, output: OutputId) -> Option<&Screen> {
        self.screens.iter().find(|screen| screen.info.id == output)
    }
}

impl Backend for Nested {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.screens.iter().map(|screen| screen.info.clone()).collect()
    }

    fn devices(&self) -> Vec<DeviceId> {
        vec![DEVICE]
    }

    fn renderer(&mut self, device: DeviceId) -> Option<&mut Renderer> {
        (device == DEVICE).then_some(&mut self.renderer)
    }

    /// At once when the host has asked for the next picture, which is when it has shown the last one.
    fn plan(&mut self, wanted: &[Wanted], now: Time) -> Vec<Schedule> {
        let ready = wanted.iter().map(|wanted| wanted.output).filter(|output| self.host.takes_frame(*output));
        let plan =
            |output: OutputId| Some(Schedule { output, draw_at: now, shown_at: now + self.screen(output)?.period });
        ready.filter_map(plan).collect()
    }

    fn submit(&mut self, frame: &Frame) -> Result<Submitted, BackendError> {
        let screen = self.screens.iter_mut().find(|screen| screen.info.id == frame.output);
        let screen = screen.ok_or(BackendError::NoOutput(frame.output))?;
        let before = self.renderer.counters();
        let drawn = self.renderer.draw(frame, &mut screen.target)?;
        let submission = if drawn.damage.is_empty() {
            Submission::Unchanged
        } else {
            let picture = self.renderer.read(&mut screen.target).map_err(BackendError::from);
            let shown = picture.and_then(|picture| {
                let shown = self.host.show(frame.output, &picture);
                shown.map_err(|error| BackendError::Unavailable(format!("no buffer for a window: {error}")))
            });
            // The same frame is tried again, and is no news to the target.
            shown.inspect_err(|_| screen.target.forget())?;
            Submission::Queued
        };
        Ok(Submitted { submission, counters: self.renderer.counters() - before, way: Way::without_planes(frame) })
    }

    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError> {
        let screen = self.screens.iter_mut().find(|screen| screen.info.id == output);
        Ok(self.renderer.read(&mut screen.ok_or(BackendError::NoOutput(output))?.target)?)
    }

    fn refresh(&self, output: OutputId) -> Refresh {
        self.screen(output).map_or(Refresh::Unknown, |screen| Refresh::fixed(screen.period))
    }
}

impl State {
    fn hear_host(&mut self, event: Event) {
        match event {
            Event::Shown(output) => {
                self.presented(
                    output,
                    Presented { at: self.now(), sequence: 0, kind: Kind::empty(), seen: true, made: None },
                );
            }
            Event::Free => self.replan(),
            Event::Closed(output) => {
                let Some(nested) = self.backend::<Nested>() else { return };
                nested.host.close(output);
                nested.screens.retain(|screen| screen.info.id != output);
                if nested.screens.is_empty() {
                    return self.stop();
                }
                self.set_outputs(self.backend.outputs());
            }
            Event::Pointer(output, x, y) => {
                let scale = self.outputs.info(output).map_or(1., |info| info.scale);
                if let Some(rect) = self.outputs.rect(output) {
                    self.hands_did(HandEvent::PointerTo(Point::new(rect.x + x / scale, rect.y + y / scale)));
                }
            }
            Event::Button(button, pressed) => self.hands_did(HandEvent::Button { button, pressed }),
            Event::Axis(turn) => self.hands_did(HandEvent::Scroll(turn.scroll())),
            Event::Key(key, pressed) => self.hands_did(HandEvent::Key { key, pressed }),
        }
    }
}
