//! Whether a display with a variable rate takes a frame at any moment, or only at steps of half its shortest frame time. No
//! driver says it, so it is learned from when the frames were seen.

use std::time::Duration;

/// How many gaps between two frames have to say it.
const ENOUGH: u8 = 4;
const EXACT: f64 = 0.000_05;
/// A longer gap can be anywhere, since the shortest frame time is not known that well.
const LONG: f64 = 20.;

#[derive(Debug, Default)]
pub struct Steps {
    halves: u8,
}

impl Steps {
    /// Notes the time from one frame to the next one, on a display with this shortest frame time.
    pub fn seen(&mut self, gap: Duration, period: Duration) {
        let (gap, step) = (gap.as_secs_f64(), period.as_secs_f64() / 2.);
        let steps = (gap / step).round();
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

    /// From one step to the next, if it has them.
    pub fn step(&self, period: Duration) -> Option<Duration> {
        (self.halves == ENOUGH).then_some(period / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: Duration = Duration::from_nanos(8_333_333);

    fn after(gaps: &[f64]) -> Option<Duration> {
        let mut steps = Steps::default();
        gaps.iter().for_each(|ms| steps.seen(Duration::from_secs_f64(ms / 1000.), PERIOD));
        steps.step(PERIOD)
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
}
