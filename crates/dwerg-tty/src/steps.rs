//! Whether a display with a variable rate takes a frame at any moment, or only at steps of half its shortest frame time. No
//! driver says it, so it is learned from when the frames were seen.

use std::time::Duration;

use dwerg_comp::latch;
use dwerg_render::Time;

/// What the driver of the one panel that is known to have them needs before a step. Learned from late frames it would cost
/// some each time.
pub const NEEDS: Duration = Duration::from_micros(2200);
/// How many gaps between two frames have to say it.
const ENOUGH: u8 = 4;
const EXACT: f64 = 0.000_05;
/// A longer gap can be anywhere, since the shortest frame time is not known that well.
const LONG: f64 = 20.;

#[derive(Debug)]
pub struct Steps {
    /// When the last frame was seen, if the next one can say something about that.
    last: Option<Time>,
    halves: u8,
    /// After how many of them the panel shows the last frame again: [`latch::Steps::hold`].
    hold: u32,
}

impl Default for Steps {
    fn default() -> Self {
        Self { last: None, halves: 0, hold: 3 }
    }
}

impl Steps {
    /// Notes when a frame was seen, on a display with this shortest frame time.
    pub fn seen(&mut self, at: Time, period: Duration) {
        let Some(last) = self.last.replace(at) else { return };
        let (gap, step) = ((at - last).as_secs_f64(), period.as_secs_f64() / 2.);
        let steps = (gap / step).round();
        self.hold = self.hold.min(steps as u32) + 1;
        if steps > 2. * LONG {
            return;
        }
        if (gap - steps * step).abs() > EXACT {
            self.halves = 0;
        } else if steps % 2. == 1. {
            // Whole periods say nothing: a motion has them on every display.
            self.halves = (self.halves + 1).min(ENOUGH);
        }
    }

    /// The next frame is not to be measured against the last one, which waited for nothing or was on a fixed rate.
    pub fn interrupted(&mut self) {
        self.last = None;
    }

    /// Its steps, if it has them.
    pub fn steps(&self, period: Duration) -> Option<latch::Steps> {
        (self.halves == ENOUGH).then_some(latch::Steps { length: period / 2, hold: self.hold })
    }
}

#[cfg(test)]
mod tests {
    use dwerg_comp::backend::Motion;
    use dwerg_comp::latch::{self, Busy, Job, MARGIN, Pace};
    use dwerg_render::{DeviceId, OutputId};

    use super::*;

    const PERIOD: Duration = Duration::from_nanos(8_333_333);

    fn after(gaps: &[f64]) -> Option<Duration> {
        let (mut steps, mut at) = (Steps::default(), Time::ZERO);
        steps.seen(at, PERIOD);
        for ms in gaps {
            at = at + Duration::from_secs_f64(ms / 1000.);
            steps.seen(at, PERIOD);
        }
        steps.steps(PERIOD).map(|steps| steps.length)
    }

    #[test]
    fn steps_are_learned_from_frames_between_two_periods() {
        assert_eq!(after(&[12.5, 8.333, 12.5, 16.667, 20.833, 441.667, 12.499]), Some(PERIOD / 2));
        assert_eq!(after(&[8.333; 50]), None);
    }

    #[test]
    fn one_frame_beside_them_says_that_there_are_none() {
        assert_eq!(after(&[12.5, 12.5, 12.5, 12.5, 14.1]), None);
    }

    /// A client that draws at 90 on a panel of 120 Hz, planned as [`Screen`](crate::screen::Screen) does, and how many of
    /// 6000 frames were planned for a moment at which the panel takes none. The last value is the shortest time between a
    /// hand-over and its step.
    fn at_90(motion: Motion) -> (u32, Duration) {
        let (mut steps, mut last, mut wrong) = (Steps::default(), Time::ZERO, 0);
        let (mut hold, mut shortest) = (3, PERIOD);
        for n in 1..6000_u32 {
            let now = Time::ZERO + Duration::from_nanos(11_111_111) * n;
            let pace = Pace::Variable { from: last + PERIOD, steps: steps.steps(PERIOD) };
            let output = OutputId::new(1).unwrap();
            let (thread, gpu, needs) = (Duration::from_micros(200), Duration::from_micros(400), MARGIN);
            let job = Job {
                output,
                device: DeviceId(0),
                pace,
                pending: None,
                free: last,
                thread,
                gpu,
                needs,
                margin: needs,
                motion,
            };
            let plan = latch::plan(now, &Busy::default(), &[job])[0];
            // The panel's own step after the one before.
            let half = PERIOD.as_nanos() / 2;
            let ready = plan.draw_at + thread + gpu + (needs - Duration::from_nanos(10));
            let after = (ready - last).as_nanos().div_ceil(half).max(2);
            let panel = latch::Steps { length: PERIOD / 2, hold };
            let after = after as u32 + u32::from(!panel.takes(after as i64));
            let seen = last + PERIOD / 2 * after;
            hold = hold.min(after) + 1;
            wrong += u32::from(plan.shown_at.max(seen) - plan.shown_at.min(seen) > Duration::from_micros(100));
            if now < plan.draw_at && steps.steps(PERIOD).is_some() {
                shortest = shortest.min(plan.shown_at - (plan.draw_at + thread + gpu));
            }
            steps.seen(seen, PERIOD);
            last = seen;
        }
        (wrong, shortest)
    }

    #[test]
    fn frames_are_planned_for_the_steps_of_a_panel_that_has_them() {
        for (motion, margin) in [(Motion::None, MARGIN), (Motion::Watched { due: None }, Duration::from_millis(5))] {
            let (wrong, shortest) = at_90(motion);
            assert!(wrong < 20, "{wrong} of 6000 were planned for a moment at which the panel takes none");
            assert_eq!(shortest.as_micros(), margin.as_micros(), "a frame that waits is handed over that long before");
        }
    }
}
