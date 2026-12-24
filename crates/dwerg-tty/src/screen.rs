//! One display that is lit, or about to be: its frames, when they are begun and when they were seen.

use std::time::Duration;

use dwerg_comp::{
    backend::{BackendError, OutputInfo},
    latch::{Costs, Job, Pace, Pending},
};
use dwerg_render::{Counters, Element, Frame, Renderer, Time};
use smithay::{
    backend::{
        drm::compositor::{FrameFlags, PrimaryPlaneElement},
        renderer::utils::CommitCounter,
    },
    reexports::drm::control::{Mode, connector, crtc},
};

use crate::{
    clock::FlipClock,
    monitor,
    work::{Black, Compositor, now},
};

/// A frame that the kernel has, or that is on its way there.
#[derive(Debug)]
pub struct Flight {
    /// When it was to be seen.
    pub shown_at: Time,
    began: Time,
    /// Whether the display had shown nothing new for a while before it.
    rested: bool,
    /// What it cost the thread.
    thread: Duration,
    /// Whether the compositor waits to hear of it. It knows nothing of the one that sets the mode.
    pub asked_for: bool,
}

/// How long after a frame the next one counts as the first after a rest, in refreshes.
const REST: u32 = 4;

/// A display with a mode.
pub struct Screen {
    pub info: OutputInfo,
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
    pub mode: Mode,
    /// Away while another thread hands a frame over.
    pub compositor: Option<Box<Compositor>>,
    pub clock: FlipClock,
    pub costs: Costs,
    /// The frame that was not seen yet. There is one at most: the kernel takes no second one.
    pub flight: Option<Flight>,
    /// A flip that was heard of before the compositor came back from the thread that asked for it.
    pub early: Option<(Time, u64)>,
    /// Its first frame was seen, so it has a picture and takes others.
    pub lit: bool,
    /// The time the last frame shows.
    pub shown_at: Time,
    /// The picture its mode was set with, until another one is seen.
    pub black: Option<Black>,
    /// The number of the last frame.
    pub number: u64,
    /// The last picture that was drawn into the display's own buffers.
    drawn: Option<CommitCounter>,
    /// The last frame, for [`Backend::capture`](dwerg_comp::backend::Backend::capture).
    pub last: Option<Frame>,
}

impl Screen {
    pub fn new(
        info: OutputInfo,
        connector: connector::Handle,
        crtc: crtc::Handle,
        mode: Mode,
        compositor: Compositor,
    ) -> Self {
        let period = Duration::from_nanos(1_000_000_000_000 / monitor::rate(&mode).max(1));
        Self {
            info,
            connector,
            crtc,
            mode,
            compositor: Some(Box::new(compositor)),
            clock: FlipClock::new(period),
            costs: Costs::new(period),
            flight: None,
            early: None,
            lit: false,
            shown_at: Time::ZERO,
            black: None,
            number: 0,
            drawn: None,
            last: None,
        }
    }

    fn rested(&self, now: Time) -> bool {
        now > self.shown_at + self.clock.period() * REST
    }

    /// Its next frame for the plan.
    pub fn job(&self, now: Time) -> Option<Job> {
        if !self.lit {
            return None;
        }
        let pending = self.flight.as_ref().map(|_| Pending::Drawn);
        // One that is late is seen at the next refresh, and the one after it is free then.
        let free = if pending.is_some() {
            self.clock.next(now).map_or(self.shown_at, |at| at.max(self.shown_at))
        } else {
            self.shown_at
        };
        let next = self.clock.next(now.max(free))?;
        let (thread, gpu) = self.costs.expected(self.rested(now));
        Some(Job {
            output: self.info.id,
            device: self.info.device,
            pace: Pace::Fixed { next, period: self.clock.period() },
            pending,
            free,
            thread,
            gpu,
            margin: self.costs.margin(),
        })
    }

    /// Draws a frame and leaves it with the compositor of its planes. Says whether there is something to hand over.
    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        frame: &Frame,
        flags: FrameFlags,
    ) -> Result<(bool, Counters), BackendError> {
        let failed = |error: &dyn std::fmt::Display| BackendError::Unavailable(error.to_string());
        let Some(compositor) = &mut self.compositor else {
            return Err(failed(&"the last frame is still being handed over"));
        };
        let before = renderer.counters();
        let elements: Vec<Element> = renderer.elements(frame)?;
        #[expect(clippy::disallowed_methods, reason = "counted below")]
        let result = compositor
            .render_frame(renderer.gles(), &elements, Renderer::clear_color(frame), flags)
            .map_err(|error| failed(&error))?;
        let mut counters = renderer.counters() - before;
        if let PrimaryPlaneElement::Swapchain(own) = &result.primary_element {
            // The bag of damage says whether anything was drawn into the buffer, which is also there when nothing was.
            let commit = own.damage.current_commit();
            if self.drawn.replace(commit) != Some(commit) {
                counters.passes += 1;
                let damage = own.damage.raw().next().map(|last| last.map(|r| (r.size.w * r.size.h) as u64).sum());
                counters.damaged += damage.unwrap_or(0);
                if result.needs_sync() {
                    own.sync.wait().map_err(|_| failed(&"the wait for the GPU was interrupted"))?;
                }
            }
        }
        Ok((!result.is_empty, counters))
    }

    /// A frame is about to be handed over.
    pub fn takes_off(&mut self, began: Time, shown_at: Time, asked_for: bool) -> u64 {
        self.number += 1;
        let flight = Flight { shown_at, began, rested: self.rested(began), thread: now() - began, asked_for };
        self.flight = Some(flight);
        self.shown_at = shown_at;
        self.number
    }

    /// The frame in flight was seen. Says when.
    pub fn landed(&mut self, at: Time) -> Option<(Flight, Time)> {
        if let Some(compositor) = &mut self.compositor
            && let Err(error) = compositor.frame_submitted()
        {
            tracing::warn!(%error, output = self.info.name, "the next frame was refused");
        }
        let flight = self.flight.take()?;
        // A pipe that was only just switched on stamps its first flip with a refresh of long ago, or with 0.
        let at = if at < flight.began { now() } else { at };
        self.clock.flipped(at);
        let ms = |time: Time| time.since_start().as_secs_f64() * 1000.;
        tracing::trace!(
            output = self.info.name,
            number = self.number,
            began = ms(flight.began),
            thread = ?flight.thread,
            planned = ms(flight.shown_at),
            seen = ms(at),
            told = ms(now()),
            margin = ?self.costs.margin(),
            "a frame was seen"
        );
        if flight.asked_for {
            self.black = None;
            self.costs.note(flight.rested, flight.thread, Duration::ZERO);
            self.costs.seen(at <= flight.shown_at + self.clock.period() / 2);
        }
        Some((flight, at))
    }
}
