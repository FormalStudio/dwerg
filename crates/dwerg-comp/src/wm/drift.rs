//! A strip that goes on under a window in the hand, while that is at the left or right edge.

use dwerg_anim::Time;
use dwerg_layout::{Command, OutputId, Point, Rect, Scroll, WindowId, WorkspaceId};

use crate::State;

/// How near to the edge the hand has to be.
const EDGE: f64 = 48.;

/// The strip is on its way.
pub(super) struct Drift {
    output: OutputId,
    window: WindowId,
    hand: Point,
    /// Where it is, and when it is there. The layout has it on whole pixels.
    view: f64,
    at: Time,
}

/// How far a strip goes in a second with the hand there: up to the width of the area.
fn speed(area: Rect, hand: Point) -> f64 {
    let share = |off: f64| (1. - off / EDGE).clamp(0., 1.);
    (share(area.x + area.width - 1. - hand.x) - share(hand.x - area.x)) * area.width
}

impl State {
    /// The strip that a window in the hand can be put into, and how fast it goes. None when it stands still.
    fn drifts(&self, output: OutputId, window: WindowId, hand: Point) -> Option<(WorkspaceId, &Scroll, f64)> {
        let layout = self.desktop.layout();
        let on = layout.active_workspace(output).filter(|_| self.is_for_a_tile(window))?;
        let strip = layout.strip(on)?;
        let speed = speed(layout.output(output)?.work_area(), hand);
        (speed != 0.).then_some((on, strip, speed))
    }

    /// The hand has a window at this point.
    pub(super) fn drift_from(&mut self, output: OutputId, window: WindowId, hand: Point) {
        let Some((on, view)) = self.drifts(output, window, hand).map(|(on, strip, _)| (on, strip.view)) else {
            self.wm.drift = None;
            return;
        };
        let last = self.wm.drift.take().filter(|drift| drift.output == output).map(|drift| (drift.view, drift.at));
        let (view, at) = last.unwrap_or_else(|| (view - self.strip_left(on), self.now()));
        self.wm.drift = Some(Drift { output, window, hand, view, at });
        self.redraw(output);
    }

    /// How far a strip still has to go to its place.
    pub(super) fn strip_left(&self, on: WorkspaceId) -> f64 {
        self.desktop.strip_offset(on).map_or(0., |offset| offset.at(self.moment()).value)
    }

    /// A frame of an output is about to be drawn, for this time. True when the strip goes on after it.
    pub(crate) fn drift_with_frame(&mut self, output: OutputId, shown_at: Time) -> bool {
        let Some(drift) = self.wm.drift.take_if(|drift| drift.output == output) else { return false };
        let Some((on, strip, speed)) = self.drifts(output, drift.window, drift.hand) else { return false };
        let Some((first, last)) = strip.stops.first().copied().zip(strip.stops.last().copied()) else { return false };
        let view = (drift.view + speed * (shown_at - drift.at).as_secs_f64()).max(first).min(last);
        if view.round() != strip.view {
            // It comes back when the strip stands still.
            self.end_mark();
            self.apply(Command::Drift { workspace: on, to: view.round() });
            self.show_bar(on);
            self.aim(drift.window, drift.hand);
        }
        let goes_on = if speed > 0. { view < last } else { view > first };
        self.wm.drift = goes_on.then_some(Drift { view, at: shown_at, ..drift });
        goes_on
    }
}
