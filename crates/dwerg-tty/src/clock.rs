//! When an output refreshes: the grid its flips lie on, and how long it really is from one to the next.
//!
//! From ShojiWM's `backend/tty.rs`, copyright (c) 2026 bea4dev, under the MIT licence.

use std::{collections::VecDeque, time::Duration};

use dwerg_render::Time;

/// The flips the phase is taken from.
const HISTORY: usize = 32;
/// How late a driver may stamp a flip. NVIDIA's stamps are taken when its thread gets to it, not at the vblank.
const PROMPT: f64 = 0.001;
/// The flips after which the fitted period replaces the mode's.
const FIT_AFTER: u32 = 120;
/// How far a panel's rate can be from its mode's. A fit further off has counted the refreshes wrong.
const FIT_WITHIN: f64 = 0.005;

/// The recent flips of an output, and the refreshes they say there are.
#[derive(Debug)]
pub struct FlipClock {
    /// What the mode says.
    nominal: Duration,
    fit: PeriodFit,
    fitted: Option<Duration>,
    flips: VecDeque<Duration>,
    /// The refresh the last flip was at.
    last: Option<Duration>,
}

impl FlipClock {
    /// Of a mode with this time from one refresh to the next.
    pub fn new(nominal: Duration) -> Self {
        let (fit, flips) = (PeriodFit::default(), VecDeque::with_capacity(HISTORY));
        Self { nominal: nominal.max(Duration::from_micros(100)), fit, fitted: None, flips, last: None }
    }

    /// From one refresh to the next, as the last flips have it.
    pub fn period(&self) -> Duration {
        self.fitted.unwrap_or(self.nominal)
    }

    /// Notes when a frame was seen.
    pub fn flipped(&mut self, at: Time) {
        let at = at.since_start();
        self.fit.add(at, self.period());
        if let Some(fitted) = self.fit.period() {
            if (fitted.as_secs_f64() / self.nominal.as_secs_f64() - 1.).abs() <= FIT_WITHIN {
                self.fitted = Some(fitted);
            } else {
                self.fit = PeriodFit::default();
            }
        }
        if self.flips.len() == HISTORY {
            self.flips.pop_front();
        }
        self.flips.push_back(at);
        self.last = Some(self.on_grid(at));
    }

    /// The first refresh after a moment, or `None` before the first flip.
    pub fn next(&self, after: Time) -> Option<Time> {
        let (last, period, after) = (self.last?.as_nanos(), self.period().as_nanos(), after.since_start().as_nanos());
        let next = if last > after {
            last - (last - after - 1) / period * period
        } else {
            last + ((after - last) / period + 1) * period
        };
        Some(Time::from_start(Duration::from_nanos(next as u64)))
    }

    /// Forgets where the refreshes are. The output was off, or had another mode.
    pub fn forget(&mut self) {
        *self = Self::new(self.nominal);
    }

    /// Notes when a frame was seen that waited for no refresh. The next ones, if there are any, are counted from it.
    pub fn restarted(&mut self, at: Time) {
        self.forget();
        self.flipped(at);
    }

    /// The refresh a flip belongs to. No stamp is earlier than its refresh, but one can be late, so the phase is that of
    /// the flip which the others follow most closely.
    fn on_grid(&self, at: Duration) -> Duration {
        let period = self.period().as_secs_f64();
        let late = |time: Duration, phase: Duration| (time.as_secs_f64() - phase.as_secs_f64()).rem_euclid(period);
        let fits = |phase: Duration| {
            self.flips
                .iter()
                .map(|flip| late(*flip, phase))
                .fold((0., 0.), |(prompt, total), late| (prompt + (1. - late / PROMPT).max(0.), total - late))
        };
        let better = |a: &(f64, f64), b: &(f64, f64)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1));
        let phase = self.flips.iter().map(|flip| (fits(*flip), *flip)).max_by(|(a, _), (b, _)| better(a, b));
        let late = phase.map_or(0., |(_, phase)| late(at, phase));
        if period - late <= PROMPT {
            // Stamped a little earlier than the phase, which is late itself: this is the next refresh, not the last.
            at + Duration::from_secs_f64(period - late)
        } else {
            at.saturating_sub(Duration::from_secs_f64(late))
        }
    }
}

/// The straight line through the flips, each at its number of refreshes since the first. A panel runs a little off its
/// mode's rate, 0.1 % for example, and without this its grid would drift away within a second at rest.
#[derive(Debug, Default)]
struct PeriodFit {
    first: Duration,
    last: Option<(Duration, u64)>,
    flips: u32,
    mean_count: f64,
    mean_ms: f64,
    count_moment: f64,
    cross_moment: f64,
}

impl PeriodFit {
    /// A gap that is no whole number of refreshes cannot be counted, and the fit begins anew.
    fn add(&mut self, at: Duration, period: Duration) {
        let counted = self.last.and_then(|(last, count)| {
            let gap = at.checked_sub(last)?.as_secs_f64() / period.as_secs_f64();
            let whole = gap.round();
            (whole >= 1. && (gap - whole).abs() <= 0.25).then(|| count + whole as u64)
        });
        let count = counted.unwrap_or_else(|| {
            *self = Self { first: at, ..Self::default() };
            0
        });
        self.last = Some((at, count));
        self.flips += 1;
        let (x, y) = (count as f64, (at - self.first).as_secs_f64() * 1000.);
        let n = f64::from(self.flips);
        let dx = x - self.mean_count;
        self.mean_count += dx / n;
        self.mean_ms += (y - self.mean_ms) / n;
        self.count_moment += dx * (x - self.mean_count);
        self.cross_moment += dx * (y - self.mean_ms);
    }

    fn period(&self) -> Option<Duration> {
        let known = self.flips >= FIT_AFTER && self.count_moment > 0.;
        known.then(|| Duration::try_from_secs_f64(self.cross_moment / self.count_moment / 1000.).ok()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: f64) -> Time {
        Time::from_start(Duration::from_secs_f64(ms / 1000.))
    }

    fn ms(time: Time) -> f64 {
        time.since_start().as_secs_f64() * 1000.
    }

    #[test]
    fn the_next_refresh_is_on_the_grid_of_the_last_flip() {
        let mut clock = FlipClock::new(Duration::from_millis(10));
        assert_eq!(clock.next(at(0.)), None);
        clock.flipped(at(103.));
        for (after, next) in [(103., 113.), (112.9, 113.), (113., 123.), (250., 253.), (90., 93.)] {
            assert!((ms(clock.next(at(after)).unwrap()) - next).abs() < 1e-6, "{after}");
        }
    }

    #[test]
    fn a_flip_that_is_stamped_late_does_not_move_the_grid() {
        let mut clock = FlipClock::new(Duration::from_millis(10));
        (0..20).for_each(|n| clock.flipped(at(100. + 10. * f64::from(n))));
        clock.flipped(at(300.7));
        assert!((ms(clock.next(at(301.)).unwrap()) - 310.).abs() < 1e-6);
    }

    #[test]
    fn a_panel_off_its_rate_is_still_met_after_a_rest() {
        let real = 1000. / 239.731;
        let mut clock = FlipClock::new(Duration::from_secs_f64(1. / 240.));
        (0..200).for_each(|n| clock.flipped(at(1000. + real * f64::from(n))));
        // Four seconds later, where the mode's own period is more than a whole refresh off.
        let next = ms(clock.next(at(1000. + real * 1199.5)).unwrap());
        assert!((next - (1000. + real * 1200.)).abs() < 0.05, "{next}");
    }

    #[test]
    fn flips_that_do_not_fit_the_mode_do_not_change_its_period() {
        let mut clock = FlipClock::new(Duration::from_millis(10));
        (0..500).for_each(|n| clock.flipped(at(100. + 10.2 * f64::from(n))));
        assert_eq!(clock.period(), Duration::from_millis(10));
    }
}
