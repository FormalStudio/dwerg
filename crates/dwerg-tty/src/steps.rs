//! Whether a display with a variable rate takes a frame at any moment, or only at steps of half its shortest frame time, and
//! which of those it refuses. No driver says it, so it is learned from when the frames were seen. Of one panel more is known.

use std::{collections::BTreeMap, time::Duration};

use dwerg_comp::{
    latch::{self, MARGIN},
    output::Identity,
};
use dwerg_render::Time;

/// How often something has to be seen before it is believed.
const ENOUGH: u8 = 4;
/// How far from a step a frame can be seen, in steps.
const EXACT: f64 = 0.012;
/// A longer gap can be anywhere, since the shortest frame time is not known that well. In steps.
const LONG: u32 = 40;
/// A step that was refused is tried again after so many frames.
const KEPT: u64 = 256;

/// What was measured on the panel of an M4 laptop, of 120 Hz, with a program that does nothing but flip. No document says it.
///
/// It shows its picture again by itself: after a frame that stays for longer than the one before it, and then again and
/// again, a step later each time, but always at every tenth step. Like any frame that one takes two steps, so a new one has
/// to be there with it, or comes two steps after it.
mod known {
    use super::{Duration, Identity};

    /// It shows its picture again after this many steps in any case. It cannot go below 24 Hz.
    const MOST: u32 = 10;

    /// Whether this is that panel. Those of Apple's other laptops say the same of themselves, and were not measured.
    pub fn is(driver: &str, identity: &Identity) -> bool {
        driver == "apple" && identity.model == "Apple Panel"
    }

    /// What its driver needs before a step. Learned from late frames it would cost some each time.
    pub fn needs(period: Duration) -> Duration {
        period * 27 / 100
    }

    /// The steps after its last frame that it does not take, when it shows that one again after `hold` steps.
    pub fn refused(hold: u32) -> u128 {
        (2..128).filter(|step| !takes(hold, *step)).fold(0, |all, step| all | 1 << step)
    }

    fn takes(mut hold: u32, step: u32) -> bool {
        let mut last = 0;
        while hold + 2 <= MOST {
            if last % MOST + hold + 2 <= MOST {
                last += hold;
                hold += 1;
            } else {
                last = (last / MOST + 1) * MOST;
            }
            if step <= last + 1 {
                return step <= last;
            }
        }
        step % MOST != 1
    }
}

#[derive(Debug)]
pub struct Steps {
    /// When the last frame was seen, if the next one can say something about that.
    last: Option<Time>,
    /// How many steps it came after the one before it.
    gap: u32,
    halves: u8,
    /// Only of the panel that is known: after how many steps it shows the last frame again.
    hold: Option<u32>,
    /// How often in a row a step was refused, and at which frame last. By the gap before it, and the one it would have made.
    refusals: BTreeMap<(u32, u32), (u8, u64)>,
    frames: u64,
}

impl Steps {
    pub fn new(driver: &str, identity: &Identity) -> Self {
        let hold = known::is(driver, identity).then_some(3);
        Self { last: None, gap: 0, halves: 0, hold, refusals: BTreeMap::new(), frames: 0 }
    }

    /// Notes when a frame was seen, on a display with this shortest frame time. `planned` is when it was to be seen, if it was
    /// done early enough for that. Says whether the display has refused it then, and shown it a step later.
    pub fn seen(&mut self, at: Time, planned: Option<Time>, period: Duration) -> bool {
        let Some(last) = self.last.replace(at) else { return false };
        let step = period.as_secs_f64() / 2.;
        let steps = |at: Time| (at - last).as_secs_f64() / step;
        let gap = steps(at).round() as u32;
        self.frames += 1;
        if let Some(hold) = &mut self.hold {
            *hold = (*hold).min(gap) + 1;
        }
        let before = std::mem::replace(&mut self.gap, gap);
        if gap > LONG {
            return false;
        }
        if (steps(at) - f64::from(gap)).abs() > EXACT {
            self.halves = 0;
        } else if gap % 2 == 1 {
            // Whole periods say nothing: a motion has them on every display.
            self.halves = (self.halves + 1).min(ENOUGH);
        }
        let planned = planned.map(|at| steps(at).round() as u32);
        let refused = self.halves == ENOUGH && gap > 3 && planned == Some(gap - 1);
        if refused {
            let (times, frame) = self.refusals.entry((before, gap - 1)).or_default();
            (*times, *frame) = ((*times + 1).min(ENOUGH), self.frames);
        } else {
            self.refusals.remove(&(before, gap));
        }
        refused
    }

    /// The next frame is not to be measured against the last one, which waited for nothing or was on a fixed rate.
    pub fn interrupted(&mut self) {
        self.last = None;
    }

    /// Whether the last frame came two refreshes or more after the one before it, as a video's do. At the full rate a frame
    /// that is late by little is better shown between two refreshes than a whole one later.
    pub fn skips(&self) -> bool {
        self.gap >= 4
    }

    /// Its steps, if it has them.
    pub fn steps(&self, period: Duration) -> Option<latch::Steps> {
        let refused = || match self.hold {
            Some(hold) => known::refused(hold),
            None => {
                let of_gap = self.refusals.range((self.gap, 0)..=(self.gap, LONG));
                let stands = |(times, frame): (u8, u64)| times == ENOUGH && self.frames < frame + KEPT;
                of_gap.filter(|(_, refusal)| stands(**refusal)).fold(0, |all, ((_, step), _)| all | 1 << step)
            }
        };
        (self.halves == ENOUGH).then(|| latch::Steps { length: period / 2, refused: refused() })
    }

    /// What the display needs between the end of a frame's drawing and the moment it takes it.
    pub fn needs(&self, period: Duration) -> Duration {
        if self.hold.is_some() && self.halves == ENOUGH { known::needs(period) } else { MARGIN }
    }
}

#[cfg(test)]
mod tests {
    use dwerg_comp::latch::{self, Busy, Job, Pace};
    use dwerg_render::{DeviceId, OutputId};

    use super::*;

    const PERIOD: Duration = Duration::from_nanos(8_333_333);

    fn laptop() -> Steps {
        Steps::new("apple", &Identity { model: "Apple Panel".into(), ..Identity::default() })
    }

    fn other() -> Steps {
        Steps::new("amdgpu", &Identity { model: "Apple Panel".into(), ..Identity::default() })
    }

    fn after(gaps: &[f64]) -> Option<Duration> {
        let (mut steps, mut at) = (other(), Time::ZERO);
        steps.seen(at, None, PERIOD);
        for ms in gaps {
            at = at + Duration::from_secs_f64(ms / 1000.);
            steps.seen(at, None, PERIOD);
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

    /// What a program that only flips saw on the panel of an M4 laptop, with the same time between all frames before.
    #[test]
    fn the_panel_refuses_the_step_after_the_one_at_which_it_shows_its_picture_again() {
        let refused = |hold, until| (2..=until).filter(|n| known::refused(hold) >> n & 1 == 1).collect::<Vec<_>>();
        assert_eq!(refused(3, 42), [4, 8, 11, 16, 21, 27, 31, 38, 41]);
        assert_eq!(refused(4, 12), [5, 11]);
        assert_eq!(refused(5, 42), [6, 11, 17, 21, 28, 31, 39, 41]);
        assert_eq!(refused(6, 12), [7, 11]);
        assert_eq!(refused(7, 12), [8, 11]);
    }

    /// Learns steps, and then has the same frame refused again and again at the fourth step after one that took three.
    fn refusing(times: usize) -> (Steps, Time) {
        let (mut steps, mut at) = (other(), Time::ZERO);
        let mut gap = |steps: &mut Steps, n: u32, planned: u32| {
            let last = at;
            at = last + PERIOD / 2 * n;
            steps.seen(at, Some(last + PERIOD / 2 * planned), PERIOD)
        };
        (0..6).for_each(|_| assert!(!gap(&mut steps, 3, 3)));
        for _ in 0..times {
            assert!(gap(&mut steps, 5, 4));
            assert!(!gap(&mut steps, 3, 3));
        }
        (steps, at)
    }

    #[test]
    fn a_step_that_is_refused_every_time_is_planned_for_no_more_for_a_while() {
        let takes = |steps: &Steps| steps.steps(PERIOD).unwrap().takes(4);
        assert!(takes(&refusing(3).0), "it can have been the kernel");
        let (mut steps, mut at) = refusing(4);
        assert!(!takes(&steps));
        for _ in 0..KEPT {
            at = at + PERIOD / 2 * 3;
            steps.seen(at, None, PERIOD);
        }
        assert!(takes(&steps), "it may be different now");
        let (mut steps, at) = refusing(4);
        steps.seen(at + PERIOD / 2 * 4, None, PERIOD);
        steps.seen(at + PERIOD / 2 * 7, None, PERIOD);
        assert!(takes(&steps), "it has taken it");
    }

    /// Like the kernel's own late frames, those of a client at the full rate would cost it that rate for good.
    #[test]
    fn a_late_frame_at_the_full_rate_is_no_refusal() {
        let (mut steps, mut at) = refusing(4);
        for _ in 0..20 {
            assert!(!steps.seen(at + PERIOD / 2 * 3, Some(at + PERIOD), PERIOD));
            at = at + PERIOD / 2 * 3;
        }
        assert!(steps.steps(PERIOD).unwrap().takes(2));
    }

    /// A client that draws at 90 on a panel of 120 Hz that does what the laptop's does, planned as
    /// [`Screen`](crate::screen::Screen) does, and how many of 6000 frames were planned for a moment at which the panel takes
    /// none. The last value is the shortest time between the end of a frame that waits and its step.
    fn at_90(mut steps: Steps, ahead: bool) -> (u32, Duration) {
        let (mut last, mut wrong, mut hold, mut shortest) = (Time::ZERO, 0, 3, PERIOD);
        for n in 1..6000_u32 {
            let now = Time::ZERO + Duration::from_nanos(11_111_111) * n;
            let pace = Pace::Variable { from: last + PERIOD, steps: steps.steps(PERIOD) };
            let output = OutputId::new(1).unwrap();
            let (thread, gpu) = (Duration::from_micros(200), Duration::from_micros(400));
            let needs = steps.needs(PERIOD);
            let margin = if ahead { latch::ahead(PERIOD) } else { needs };
            let (device, pending, free, usual, at_once) = (DeviceId(0), None, last, thread + gpu, false);
            let job = Job {
                output,
                device,
                pace,
                pending,
                free,
                thread,
                gpu,
                usual,
                needs,
                margin,
                at_once,
                gives_way: false,
            };
            let plan = latch::plan(now, &Busy::default(), &[job])[0];
            // The panel's own step after the one before.
            let step = PERIOD / 2;
            let done = plan.draw_at + thread + gpu;
            let ready = done + (needs - Duration::from_nanos(10));
            let after = ((ready - last).as_nanos().div_ceil(step.as_nanos()) as u32).max(2);
            let after = after + (known::refused(hold) >> after & 1) as u32;
            let seen = last + step * after;
            hold = hold.min(after) + 1;
            wrong += u32::from(plan.shown_at.max(seen) - plan.shown_at.min(seen) > Duration::from_micros(100));
            if now < plan.draw_at && steps.steps(PERIOD).is_some() {
                shortest = shortest.min(plan.shown_at - done);
            }
            steps.seen(seen, (done + needs.max(step / 2) <= plan.shown_at).then_some(plan.shown_at), PERIOD);
            last = seen;
        }
        (wrong, shortest)
    }

    /// The browser's own clock moves with the moments at which its frames are seen, so one uneven frame makes the next ones.
    #[test]
    fn a_video_is_even_when_its_frames_come_a_little_early_or_late() {
        let (mut steps, step) = (laptop(), PERIOD / 2);
        let (mut last, mut gaps) = (Duration::ZERO, Vec::new());
        steps.seen(Time::ZERO, None, PERIOD);
        for n in 1..600_u32 {
            // Up to 3 ms to either side of what would be the middle between two refreshes.
            let late = Duration::from_micros(u64::from(n * 7919 % 6000));
            let ready = PERIOD * 2 * n + late - Duration::from_micros(7000);
            let known = steps.steps(PERIOD);
            let known = if steps.skips() { Some(latch::Steps::whole(known, PERIOD)) } else { known };
            let mut after = (ready.saturating_sub(last).as_nanos().div_ceil(step.as_nanos()) as u32).max(2);
            while known.is_some_and(|known| !known.takes(after.into())) {
                after += 1;
            }
            last += step * after;
            steps.seen(Time::from_start(last), None, PERIOD);
            gaps.push(after);
        }
        assert!(gaps[8..].iter().all(|gap| *gap == 4), "{gaps:?}");
    }

    #[test]
    fn frames_are_planned_for_the_steps_of_a_panel_that_has_them() {
        for (ahead, margin) in [(false, known::needs(PERIOD)), (true, latch::ahead(PERIOD))] {
            let (wrong, shortest) = at_90(laptop(), ahead);
            assert!(wrong < 20, "{wrong} of 6000 were planned for a moment at which the panel takes none");
            assert_eq!(shortest.as_micros(), margin.as_micros(), "a frame that waits is handed over that long before");
        }
    }

    #[test]
    fn on_a_panel_that_nobody_knows_most_of_what_it_refuses_is_learned() {
        let (wrong, _) = at_90(other(), true);
        assert!(wrong < 600, "{wrong} of 6000 were planned for a moment at which the panel takes none");
    }
}
