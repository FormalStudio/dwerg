//! Fingers on the touchpad that move a strip.
//!
//! With workspaces side by side, a fresh outward swipe at a strip end goes to the next workspace.
//! With workspaces stacked vertically, even at the ends the fingers only move the strip.

use dwerg_anim::{Release, Spring, Tracker, TrackerConfig};
use dwerg_layout::{Command, OutputId, Scroll, WorkspaceId};

use crate::{State, desktop::FLING};

/// A strip under the fingers. The tracker counts widths of the work area.
#[derive(Debug)]
pub(crate) struct Swipe {
    pub(crate) output: OutputId,
    workspace: WorkspaceId,
    tracker: Tracker,
    /// How far the fingers go for one width, and how long that is.
    distance: f64,
    width: f64,
    /// The strip as the tracker knows it.
    strip: Scroll,
    /// Between which views the windows have been told to draw.
    woken: Option<(f64, f64)>,
}

/// What a swipe that begins sideways moves.
pub(crate) enum Sideways {
    Strip(Box<Swipe>),
    /// A vertical stack has no sideways neighbour, even on an empty workspace.
    Empty,
    /// The workspaces of this output, or of the one that is used for a swipe between them anywhere.
    Workspaces(Option<OutputId>),
}

impl Swipe {
    fn view(&self) -> f64 {
        self.tracker.value() * self.width
    }

    /// The tracker's value, with how far that is past the end of the strip.
    fn split(&self, vertical: bool) -> (f64, f64) {
        // Keep the rubber band on the strip itself when the workspaces move on the other axis.
        if vertical {
            return (self.view(), 0.);
        }
        let ends = self.strip.stops.first().zip(self.strip.stops.last());
        let (first, last) = ends.map_or((0., 0.), |(first, last)| (*first, *last));
        let view = self.view();
        let inside = view.clamp(first, last);
        (inside, view - inside)
    }
}

impl State {
    /// Fingers go sideways over a display, `ahead` when that is to the next workspace or column.
    pub(crate) fn sideways_taken(&mut self, ahead: bool, distance: f64) -> Sideways {
        let output = self.output_in_use().filter(|_| !self.desktop.has_overview());
        let layout = self.desktop.layout();
        let vertical = self.switch_output(output).or(output).is_some_and(|output| self.desktop.vertical(output));
        let on = output.and_then(|output| Some((output, layout.active_workspace(output)?)));
        let Some((output, workspace, strip)) = on.and_then(|(output, on)| Some((output, on, layout.strip(on)?))) else {
            return if vertical { Sideways::Empty } else { Sideways::Workspaces(None) };
        };
        // Where it is going to rest, and not where it is.
        let end = if ahead { strip.stops.last() } else { strip.stops.first() };
        let is_there = end.is_none_or(|end| (strip.view - end).abs() < 0.5);
        if !vertical && is_there && layout.workspaces(output).count() > 1 {
            return Sideways::Workspaces(Some(output));
        }
        let config = TrackerConfig { stops: Vec::new(), distance, fling: FLING, long: true };
        let swipe = Swipe {
            output,
            workspace,
            tracker: Tracker::new(config, self.hand_time(), 0.),
            distance,
            width: 1.,
            strip: strip.clone(),
            woken: None,
        };
        let shown = self.strip_seen(workspace).unwrap_or(strip.view);
        let Some(mut swipe) = self.swipe_from(swipe, shown) else { return Sideways::Empty };
        self.show_swipe(&mut swipe);
        Sideways::Strip(Box::new(swipe))
    }

    /// Where the view of a strip is seen now.
    fn strip_seen(&self, workspace: WorkspaceId) -> Option<f64> {
        let now = self.moment();
        Some(self.desktop.layout().strip(workspace)?.view - self.desktop.strip_offset(workspace)?.at(now).value)
    }

    /// The swipe goes on with the strip as it is now, from a view that is shown.
    fn swipe_from(&self, swipe: Swipe, shown: f64) -> Option<Swipe> {
        let layout = self.desktop.layout();
        let strip = layout.strip(swipe.workspace)?.clone();
        let width = layout.output(swipe.output)?.work_area().width.max(1.);
        let stops = strip.stops.iter().map(|stop| stop / width).collect();
        let config = TrackerConfig { stops, distance: swipe.distance, fling: FLING, long: true };
        let tracker = Tracker::new(config, self.hand_time(), shown / width);
        Some(Swipe { tracker, width, strip, ..swipe })
    }

    pub(crate) fn strip_swiped(&mut self, mut swipe: Swipe, by: f64) -> Option<Swipe> {
        swipe = self.swipe_with_changes(swipe)?;
        swipe.tracker.update(self.hand_time(), by);
        self.show_swipe(&mut swipe);
        Some(swipe)
    }

    /// Columns came, went or changed under the fingers, or the strip did.
    pub(crate) fn swipe_with_changes(&mut self, swipe: Swipe) -> Option<Swipe> {
        let layout = self.desktop.layout();
        let in_front = layout.active_workspace(swipe.output) == Some(swipe.workspace);
        let Some(now) = layout.strip(swipe.workspace).filter(|_| in_front) else {
            self.leave_swipe(swipe.output, swipe.workspace);
            return None;
        };
        if now.columns == swipe.strip.columns && now.stops == swipe.strip.stops {
            return Some(swipe);
        }
        // With reduced motion it is not under the fingers.
        let seen = self.strip_seen(swipe.workspace).filter(|_| !self.settings.motion.reduced);
        let view = seen.map_or_else(|| swipe.view(), |seen| seen + swipe.split(self.desktop.vertical(swipe.output)).1);
        self.swipe_from(swipe, view)
    }

    /// With horizontal workspaces, pulling past the end reveals the neighbour.
    pub(crate) fn show_swipe(&mut self, swipe: &mut Swipe) {
        if self.settings.motion.reduced {
            // Until now it may have been.
            if self.desktop.strip_offset(swipe.workspace).is_some_and(|offset| offset.is_held()) {
                self.leave_swipe(swipe.output, swipe.workspace);
            }
            return;
        }
        let (view, past) = swipe.split(self.desktop.vertical(swipe.output));
        let ahead = (view - swipe.width, view + swipe.width);
        let woken = swipe.woken.unwrap_or((f64::INFINITY, f64::NEG_INFINITY));
        if ahead.0 < woken.0 || ahead.1 > woken.1 {
            self.wake_strip(swipe.workspace, ahead, swipe.woken);
            swipe.woken = Some((ahead.0.min(woken.0), ahead.1.max(woken.1)));
        }
        self.desktop.hold_strip(&mut self.scene, swipe.workspace, view);
        self.show_bar(swipe.workspace);
        self.push_workspaces(swipe.output, past);
        self.redraw_all();
    }

    /// The fingers were lifted. The focus changes now, and not when the strip rests, and not at all when the swipe was taken
    /// away.
    pub(crate) fn strip_let_go(&mut self, swipe: Swipe, cancelled: bool) {
        let now = self.hand_time();
        let Some(swipe) = self.swipe_with_changes(swipe) else { return };
        let (_, past) = swipe.split(self.desktop.vertical(swipe.output));
        let Swipe { output, workspace, tracker, width, .. } = swipe;
        // The spring of a cancelled one is for the place where it began, and the strip may have been on its way then.
        let release =
            if cancelled { Release { spring: Spring::MOVE, ..tracker.cancel(now) } } else { tracker.release(now) };
        // One of the two has the speed, or their sum would be twice that of the fingers.
        let speed = release.speed * width;
        let (strip, workspaces) = if past == 0. { (speed, 0.) } else { (0., speed) };
        self.desktop.let_strip_go(workspace, self.moment(), Release { target: 0., speed: strip, ..release });
        self.let_workspaces_go(output, Some(Release { speed: workspaces, ..release }));
        if !cancelled {
            self.apply(Command::Scroll { workspace, to: release.target * width });
        }
        self.arrange();
        self.redraw_all();
    }

    /// Strip and workspaces go to their places, whatever the fingers do.
    fn leave_swipe(&mut self, output: OutputId, workspace: WorkspaceId) {
        let release = Release { target: 0., speed: 0., spring: Spring::MOVE };
        self.desktop.let_strip_go(workspace, self.moment(), release);
        self.let_workspaces_go(output, None);
        self.arrange();
    }
}
