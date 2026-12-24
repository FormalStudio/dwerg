//! When each output is drawn, and what clients hear of it.

use std::collections::{BTreeMap, BTreeSet};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_render::Counters;
use dwerg_scene::NodeId;
use smithay::{
    desktop::utils::{OutputPresentationFeedback, send_frames_surface_tree, take_presentation_feedback_surface_tree},
    reexports::{
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::Monotonic,
    wayland::presentation::Refresh,
};

use crate::{State, backend::Submission};

/// A frame that was seen.
#[derive(Clone, Copy, Debug)]
pub struct Presented {
    /// When.
    pub at: Time,
    /// The display's own count, or 0 without one.
    pub sequence: u64,
    /// What `wp_presentation` tells clients about it.
    pub kind: Kind,
}

/// What a frame was and cost, for tests and for the report.
#[derive(Clone, Copy, Debug)]
pub struct FrameRecord {
    /// Where.
    pub output: OutputId,
    /// The time it shows.
    pub shown_at: Time,
    /// Whether it was different from the one before.
    pub changed: bool,
    /// What it cost.
    pub counters: Counters,
}

#[derive(Default)]
struct Schedule {
    /// A frame is on its way: it waits for its time to be drawn, or to be seen.
    busy: bool,
    /// Something is different since the last frame was drawn.
    dirty: bool,
    /// The last frame said that the next one looks different.
    moving: bool,
    feedback: Option<OutputPresentationFeedback>,
    /// The nodes in the last frame.
    shown: BTreeSet<NodeId>,
}

/// The frames of all outputs.
#[derive(Default)]
pub(crate) struct Frames {
    outputs: BTreeMap<OutputId, Schedule>,
    /// Kept only while the control socket is open.
    pub(crate) log: Option<Vec<FrameRecord>>,
}

impl Frames {
    pub(crate) fn remove(&mut self, output: OutputId) {
        self.outputs.remove(&output);
    }

    fn shows(&self, node: NodeId) -> bool {
        self.outputs.values().any(|schedule| schedule.shown.contains(&node))
    }
}

/// How often a surface that is not seen may draw.
const HIDDEN: std::time::Duration = std::time::Duration::from_millis(100);

impl State {
    /// Has an output drawn again. Call it after every change of the scene; several before the same frame are one.
    pub fn redraw(&mut self, output: OutputId) {
        let schedule = self.frames.outputs.entry(output).or_default();
        schedule.dirty = true;
        if !schedule.busy {
            self.schedule(output);
        }
    }

    /// Has all outputs drawn again.
    pub fn redraw_all(&mut self) {
        self.outputs.ids().into_iter().for_each(|output| self.redraw(output));
    }

    fn schedule(&mut self, output: OutputId) {
        let now = self.now();
        let next = self.backend.schedule(output, now);
        let Some(schedule) = self.frames.outputs.get_mut(&output) else { return };
        schedule.busy = true;
        // Always through a timer: what asked for the frame may be in the middle of a change.
        self.at(next.draw_at, move |state| state.draw(output, next.shown_at));
    }

    fn draw(&mut self, output: OutputId, shown_at: Time) {
        let Some(schedule) = self.frames.outputs.get_mut(&output) else { return };
        schedule.dirty = false;
        let Some(frame) = self.scene.sample(output, shown_at) else { return };
        schedule.moving = frame.moving;
        schedule.shown = frame.quads.iter().map(|quad| quad.node).collect();
        let (submission, counters) = match self.backend.submit(&frame) {
            Ok(done) => done,
            Err(error) => {
                tracing::error!(%error, ?output, "a frame was not drawn");
                (Submission::Unchanged, Counters::default())
            }
        };
        let changed = submission != Submission::Unchanged;
        if let Some(log) = &mut self.frames.log {
            log.push(FrameRecord { output, shown_at, changed, counters });
        }
        if changed {
            self.take_feedback(output);
        }
        if submission != Submission::Queued {
            let presented = Presented { at: shown_at, sequence: 0, kind: Kind::Vsync };
            self.at(shown_at, move |state| state.presented(output, presented));
        }
    }

    fn take_feedback(&mut self, output: OutputId) {
        let (Some(on), Some(schedule)) = (self.outputs.output(output), self.frames.outputs.get_mut(&output)) else {
            return;
        };
        let mut feedback = OutputPresentationFeedback::new(on);
        for (surface, _) in self.surfaces.trees().filter(|(_, node)| schedule.shown.contains(node)) {
            take_presentation_feedback_surface_tree(
                surface,
                &mut feedback,
                |_, _| Some(on.clone()),
                |_, _| Kind::Vsync,
            );
        }
        schedule.feedback = Some(feedback);
    }

    /// The last submitted frame of an output is seen now. For the backend, when it answered
    /// [`Submission::Queued`]. Clients may draw their next picture.
    pub fn presented(&mut self, output: OutputId, presented: Presented) {
        let period = self.backend.period(output);
        let (Some(on), Some(schedule)) = (self.outputs.output(output), self.frames.outputs.get_mut(&output)) else {
            return;
        };
        schedule.busy = false;
        let at = presented.at.since_start();
        if let Some(mut feedback) = schedule.feedback.take() {
            feedback.presented::<_, Monotonic>(at, Refresh::fixed(period), presented.sequence, presented.kind);
        }
        for (surface, _) in self.surfaces.trees().filter(|(_, node)| schedule.shown.contains(node)) {
            send_frames_surface_tree(surface, on, at, None, |_, _| Some(on.clone()));
        }
        if schedule.dirty || schedule.moving {
            self.schedule(output);
        }
    }

    /// Lets a surface draw that is in no frame, a while after it committed. Without it a client that asked for a frame
    /// would wait until it is seen again, and show an old picture then.
    pub(crate) fn frame_unseen(&mut self, surface: &WlSurface, node: NodeId, at_once: bool) {
        if self.frames.shows(node) {
            return;
        }
        let surface = surface.clone();
        let wait = if at_once { std::time::Duration::ZERO } else { HIDDEN };
        self.after(wait, move |state| {
            if state.frames.shows(node) {
                return;
            }
            let Some(on) = state.outputs.ids().first().and_then(|id| state.outputs.output(*id)) else { return };
            let now = state.now().since_start();
            send_frames_surface_tree(&surface, on, now, None, |_, _| Some(on.clone()));
        });
    }
}
