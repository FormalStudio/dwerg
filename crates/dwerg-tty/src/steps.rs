//! Whether a display with a variable rate takes a frame at any moment, or only at steps of half its shortest frame time, and
//! which of those it refuses. No driver says it, so it is learned from when the frames were seen. Of one panel more is known.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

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
/// The frames that say whether a program plays a video, and those for one that is as slow as a film. Over fewer, a single
/// early frame makes 25 a second look like 24.
const LOOKED_AT: usize = 8;
const LOOKED_AT_SLOW: usize = 16;
/// One that comes every so many refreshes is that slow.
const SLOW: u32 = 5;
/// By how much the time that those took can differ from the even one, in steps: when each came whole refreshes after the last,
/// when they came at any step soon after a late one, and when they did otherwise. Then more is another rate.
const UNEVEN: (u32, u32, u32) = (3, 2, 1);
/// A frame that comes later than this many steps after the last is not of the same video any more. A film's are ten apart.
const PLAYS: u32 = 12;
/// For how many frames none of a video is wanted a refresh early after a late one, at first and at most.
const CALM: (u32, u32) = (8, 32);
/// After so many frames of a video some are held to nothing. Each time it is another number, by these steps and below that
/// many more, or a client that repeats itself could be asked at its slowest each time.
const ASKS: u32 = 240;
const ASKS_LATER: (u32, u32) = (29, 64);
/// How many those are: the first make up for what was late before, and the others are measured.
const SETTLES: u32 = 4;
const MEASURED: u32 = 8;
/// For how many frames one is held to nothing after it was faster when it was asked.
const FREE: u32 = 1004;
/// How much a frame that a hand asked for counts against one that the program did, and at most. One now and then changes
/// nothing, and some in a row are a scroll.
const HAND: (u32, u32) = (4, 32);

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

    /// After how many steps it shows a frame again that came so many after the last, which it showed again after `hold`.
    pub fn next(hold: u32, gap: u32) -> u32 {
        let (mut last, mut again) = (0, hold);
        while last < gap && last + again + 2 <= MOST {
            last += again;
            again += 1;
        }
        // One that comes together with the picture that is shown again counts from the time before that.
        if last == gap { again } else { hold.min(gap) + 1 }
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

/// Whether the last frames are those of a video, which come every so many whole refreshes.
#[derive(Debug, Default)]
struct Video {
    /// How many steps each came after the one before it, the last one at the end.
    gaps: VecDeque<u32>,
    /// For how many frames more none is wanted sooner than `least` steps after the one before, and for how many the last time.
    calm: u32,
    calmed: u32,
    least: u32,
    /// For how many frames it plays.
    long: u32,
    /// How much of the last frames was the work of a hand.
    hand: u32,
    /// While it is held to nothing to see how fast it is.
    asked: Option<Asked>,
    /// How often it was.
    times: u32,
    /// For how many frames more it is held to nothing, because it was faster then.
    free: u32,
}

#[derive(Debug, Default)]
struct Asked {
    /// The steps from one frame to the next until then.
    every: u32,
    frames: u32,
    /// How many steps they took, and those of them that are measured.
    took: u32,
    measured: u32,
}

impl Video {
    /// `plays` says that the frame was planned as one of a video.
    fn seen(&mut self, gap: u32, plays: bool) {
        if gap > PLAYS {
            *self = Self::default();
            return;
        }
        let mut counts = gap;
        self.calm = self.calm.saturating_sub(1);
        if let Some(every) = self.every().filter(|every| gap > *every) {
            if self.calm == 0 {
                // Those after it come as much later, so it changes nothing of how often they come.
                counts = every;
            }
            self.calmed = (self.calmed * 2).clamp(CALM.0, CALM.1);
            (self.calm, self.least) = (self.calmed, every);
        } else if self.gaps.back() == Some(&gap) && gap + 2 == self.least {
            (self.calm, self.calmed) = (0, 0);
        }
        if self.gaps.len() == LOOKED_AT_SLOW {
            self.gaps.pop_front();
        }
        self.gaps.push_back(counts);
        self.free = self.free.saturating_sub(1);
        let every = self.every();
        self.long = if every.is_some() { self.long + 1 } else { 0 };
        self.hand = if plays { self.hand.saturating_sub(1) } else { (self.hand + HAND.0).min(HAND.1) };
        if self.hand + HAND.0 > HAND.1 {
            // What a hand does says nothing of the program, and what comes after it can be another.
            (self.asked, self.free, self.long) = (None, 0, 0);
        } else if plays {
            self.ask(gap, every);
        } else if self.asked.take().is_some() {
            // One of its frames came sooner than the program's do.
            self.long = 0;
        }
    }

    /// Now and then sees how fast the program is when nothing holds it.
    fn ask(&mut self, gap: u32, every: Option<u32>) {
        if let Some(asked) = &mut self.asked {
            asked.frames += 1;
            asked.took += gap;
            asked.measured += if asked.frames > SETTLES { gap } else { 0 };
            if asked.frames == SETTLES + MEASURED {
                // An early frame of a video is made up for by a late one, so all of them together say it. When only the
                // measured ones are early, that was for one that was late just before.
                let is_faster = |took: u32, frames: u32| took <= asked.every * (frames - 1);
                if is_faster(asked.measured, MEASURED) && is_faster(asked.took, asked.frames) {
                    self.free = FREE;
                }
                (self.asked, self.long) = (None, 0);
            }
        } else if let Some(every) = every
            && self.long >= ASKS + self.times * ASKS_LATER.0 % ASKS_LATER.1
        {
            self.asked = Some(Asked { every, ..Asked::default() });
            self.times = (self.times + 1) % ASKS_LATER.1;
        }
    }

    /// The steps that the last so many frames took, once there are that many.
    fn took(&self, frames: usize) -> Option<u32> {
        Some(self.gaps.range(self.gaps.len().checked_sub(frames)?..).sum())
    }

    /// The steps from one to the next, if they took as long as with the same whole number of refreshes between all, and that
    /// is not a single one.
    fn every(&self) -> Option<u32> {
        let even = |refreshes: u32, frames: usize| 2 * refreshes * frames as u32;
        let refreshes = (self.took(LOOKED_AT)? + even(1, LOOKED_AT) / 2) / even(1, LOOKED_AT);
        let frames = if refreshes < SLOW { LOOKED_AT } else { LOOKED_AT_SLOW };
        let took = self.took(frames)?;
        let uneven = match self.gaps.range(self.gaps.len() - frames..).all(|gap| gap % 2 == 0) {
            true => UNEVEN.0,
            false if self.calm > 0 => UNEVEN.1,
            false => UNEVEN.2,
        };
        (refreshes >= 2 && took.abs_diff(even(refreshes, frames)) <= uneven).then_some(refreshes * 2)
    }

    /// The least steps from the last frame to the next, when that has to come whole refreshes after it.
    ///
    /// A client that draws after its last frame was seen comes at whole refreshes because it is held to them, also when it
    /// could be faster. So now and then a few are not held, which shows it. One whose times swing as widely as 3 and
    /// 14 ms can still be held back, by two fifths at worst.
    fn holds(&self) -> Option<u32> {
        let every = self.every().filter(|_| self.free == 0 && self.asked.is_none())?;
        Some(if self.calm > 0 && self.least == every { every } else { 2 })
    }
}

#[derive(Debug)]
pub struct Steps {
    /// When the last frame was seen, if the next one can say something about that.
    last: Option<Time>,
    /// How many steps it came after the one before it.
    gap: u32,
    video: Video,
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
        Self { last: None, gap: 0, video: Video::default(), halves: 0, hold, refusals: BTreeMap::new(), frames: 0 }
    }

    /// Notes when a frame was seen, on a display with this shortest frame time. `planned` is when it was to be seen, if it was
    /// done early enough for that. Says whether the display has refused it then, and shown it a step later.
    /// `plays` is what [`Self::next`] was told of it as `video`.
    pub fn seen(&mut self, at: Time, planned: Option<Time>, period: Duration, plays: bool) -> bool {
        let Some(last) = self.last.replace(at) else { return false };
        let step = period.as_secs_f64() / 2.;
        let steps = |at: Time| (at - last).as_secs_f64() / step;
        let gap = steps(at).round() as u32;
        self.frames += 1;
        if let Some(hold) = &mut self.hold {
            *hold = known::next(*hold, gap);
        }
        let before = std::mem::replace(&mut self.gap, gap);
        self.video.seen(gap, plays);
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
        self.video = Video::default();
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

    /// Its steps for the next frame, and how long before one that is to be done when it may be done
    /// [ahead](dwerg_comp::backend::Begins::Ahead). `video` says that it [can be one of a
    /// video](dwerg_comp::backend::Wanted::video).
    ///
    /// A browser counts its own refreshes from the moments its frames were seen at. With one between two of them its clock is
    /// moved, and the pictures of a video come at uneven times. So a video is held to whole refreshes. The display would take
    /// the step between them, so a frame must not be there for that.
    ///
    /// One that just misses its refresh is seen at the next, and the one behind it is early by as much. A small unevenness of
    /// the client is enough for that to go on for good. After two frames a single refresh apart, the panel that is known does
    /// not even take the next one two refreshes later. With the early one shown a refresh later they are even, and have time
    /// to spare. What draws faster looks the same meanwhile, so an early one is soon let through again.
    pub fn next(&self, period: Duration, video: bool) -> (Option<latch::Steps>, Duration) {
        let steps = self.steps(period);
        match (steps, self.video.holds().filter(|_| video)) {
            (Some(steps), Some(least)) => {
                let mut steps = steps.whole();
                steps.refused |= (1 << least) - 1;
                (Some(steps), period * 2 / 5)
            }
            _ => (steps, latch::ahead(period)),
        }
    }

    /// What the display needs between the end of a frame's drawing and the moment it takes it.
    pub fn needs(&self, period: Duration) -> Duration {
        if self.hold.is_some() && self.halves == ENOUGH { known::needs(period) } else { MARGIN }
    }
}

#[cfg(test)]
mod tests {
    use dwerg_comp::{
        backend::Begins,
        latch::{self, Busy, Job, Pace},
    };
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
        steps.seen(at, None, PERIOD, true);
        for ms in gaps {
            at = at + Duration::from_secs_f64(ms / 1000.);
            steps.seen(at, None, PERIOD, true);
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

    /// From a video in a browser on that panel: all but 2 of 10,107 frames, and the 6 that were refused.
    #[test]
    fn a_frame_together_with_the_picture_that_is_shown_again_has_the_next_ones_count_on() {
        let after = |gaps: &[u32]| gaps.iter().fold(3, |hold, gap| known::next(hold, *gap));
        assert_eq!([after(&[2]), after(&[2, 3]), after(&[2, 5]), after(&[2, 6]), after(&[4, 4])], [3, 4, 4, 4, 5]);
        assert_eq!(after(&[2, 7]), 5);
        assert!(known::refused(after(&[2, 7])) >> 6 & 1 == 1);
    }

    /// Learns steps, and then has the same frame refused again and again at the fourth step after one that took three.
    fn refusing(times: usize) -> (Steps, Time) {
        let (mut steps, mut at) = (other(), Time::ZERO);
        let mut gap = |steps: &mut Steps, n: u32, planned: u32| {
            let last = at;
            at = last + PERIOD / 2 * n;
            steps.seen(at, Some(last + PERIOD / 2 * planned), PERIOD, true)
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
            steps.seen(at, None, PERIOD, true);
        }
        assert!(takes(&steps), "it may be different now");
        let (mut steps, at) = refusing(4);
        steps.seen(at + PERIOD / 2 * 4, None, PERIOD, true);
        steps.seen(at + PERIOD / 2 * 7, None, PERIOD, true);
        assert!(takes(&steps), "it has taken it");
    }

    /// Like the kernel's own late frames, those of a client at the full rate would cost it that rate for good.
    #[test]
    fn a_late_frame_at_the_full_rate_is_no_refusal() {
        let (mut steps, mut at) = refusing(4);
        for _ in 0..20 {
            assert!(!steps.seen(at + PERIOD / 2 * 3, Some(at + PERIOD), PERIOD, true));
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
                since: now,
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
            hold = known::next(hold, after);
            wrong += u32::from(plan.shown_at.max(seen) - plan.shown_at.min(seen) > Duration::from_micros(100));
            if now < plan.draw_at && steps.steps(PERIOD).is_some() {
                shortest = shortest.min(plan.shown_at - done);
            }
            steps.seen(seen, (done + needs.max(step / 2) <= plan.shown_at).then_some(plan.shown_at), PERIOD, true);
            last = seen;
        }
        (wrong, shortest)
    }

    /// Frames of a client on that panel, planned as [`Screen`](crate::screen::Screen) does.
    struct Played {
        steps: Steps,
        last: Duration,
        /// After how many steps it shows its picture again.
        hold: u32,
        /// How many steps each was seen after the one before.
        gaps: Vec<u32>,
        /// How many were seen at another moment than planned.
        wrong: u32,
    }

    impl Played {
        fn new() -> Self {
            let mut played = Self { steps: laptop(), last: Duration::ZERO, hold: 3, gaps: Vec::new(), wrong: 0 };
            played.steps.seen(Time::ZERO, None, PERIOD, true);
            // They make its steps known.
            (0..6).for_each(|_| played.see(3));
            played
        }

        fn see(&mut self, gap: u32) {
            self.saw(gap, true);
        }

        fn saw(&mut self, gap: u32, plays: bool) {
            self.last += PERIOD / 2 * gap;
            self.steps.seen(Time::from_start(self.last), None, PERIOD, plays);
            self.hold = known::next(self.hold, gap);
            self.gaps.push(gap);
        }

        /// One that the client has committed then. It costs less than is expected, and the panel takes it at the first step that
        /// it can, whatever was planned.
        fn frame(&mut self, committed: Duration, begins: Begins) {
            let free = begins == Begins::Ahead;
            let (steps, ahead) = self.steps.next(PERIOD, free);
            let (output, device) = (OutputId::new(1).unwrap(), DeviceId(0));
            let (thread, gpu, needs) =
                (Duration::from_micros(300), Duration::from_micros(1200), self.steps.needs(PERIOD));
            let job = Job {
                output,
                device,
                pace: Pace::Variable { from: Time::from_start(self.last + PERIOD), steps },
                since: Time::from_start(committed),
                pending: None,
                free: Time::from_start(self.last),
                thread,
                gpu,
                usual: thread + gpu,
                needs,
                margin: if free { ahead } else { needs },
                at_once: begins == Begins::AtOnce,
                gives_way: false,
            };
            let plan = latch::plan(Time::from_start(committed.max(self.last)), &Busy::default(), &[job])[0];
            let taken = plan.draw_at.since_start() + (thread + gpu) / 2 + Duration::from_micros(1600);
            let step = PERIOD / 2;
            let mut gap = ((taken - self.last).as_nanos().div_ceil(step.as_nanos()) as u32).max(2);
            gap += (known::refused(self.hold) >> gap & 1) as u32;
            let seen = self.last + step * gap;
            self.wrong += u32::from(plan.shown_at.since_start().abs_diff(seen) > Duration::from_micros(100));
            self.saw(gap, free);
        }

        /// So many frames of a program that has one ready after each of these times, whatever is seen of it, from a moment on.
        fn client(&mut self, frames: u32, every: Duration, from: Duration) {
            let begun = self.last + from;
            (0..frames).for_each(|n| self.frame(begun + every * n, Begins::Ahead));
        }
    }

    const VIDEO: Duration = Duration::from_nanos(16_666_666);

    /// Wherever between two refreshes its frames are ready, and when every other one or every other two are a little late.
    #[test]
    fn a_video_is_even() {
        let lates = [(0, 1), (1, 1), (2, 1), (1, 2), (2, 2), (1, 3)];
        for (refreshes, (late, those), from) in [2, 4, 5].into_iter().flat_map(|refreshes| {
            lates.into_iter().flat_map(move |late| (0..42).map(move |from| (refreshes, late, from)))
        }) {
            let mut played = Played::new();
            let begun = played.last + Duration::from_millis(from);
            for n in 0..1000 {
                played.frame(
                    begun + PERIOD * refreshes * n + Duration::from_millis(late) * (n / those % 2),
                    Begins::Ahead,
                );
            }
            let uneven = played.gaps[100..].iter().filter(|gap| **gap != refreshes * 2).count();
            let gaps = &played.gaps[100..160];
            assert!(
                uneven <= 90,
                "{uneven} of 906, every {refreshes}, {those} {late} ms late, from {from} ms: {gaps:?}"
            );
        }
    }

    /// The worst of 4000 rows of random times. A frame of these came after twice the time, for the refresh that the panel did not
    /// take, and the ones that made up for it looked like the full rate.
    #[test]
    fn a_video_with_any_small_unevenness_is_even() {
        let rows: [&[u64]; 2] = [&[1380, 1160, 1040, 2140], &[760, 1280, 30, 1420, 1930, 1310, 670]];
        for (row, from) in rows.into_iter().flat_map(|row| (0..42).map(move |from| (row, from))) {
            let mut played = Played::new();
            let begun = played.last + Duration::from_millis(from);
            for n in 0..1000_u32 {
                let late = Duration::from_micros(row[n as usize % row.len()]);
                played.frame(begun + PERIOD * 2 * n + late, Begins::Ahead);
            }
            let uneven = played.gaps[100..].iter().filter(|gap| **gap != 4).count();
            assert!(uneven <= 90, "{uneven} of 906, {row:?} from {from} ms: {:?}", &played.gaps[100..160]);
        }
    }

    /// It draws again only after its last frame was seen, so it is as slow as it is held.
    #[test]
    fn a_client_that_can_be_faster_is_soon() {
        for (takes, steps) in [([7, 7, 10], 10), ([7, 11, 11], 11)] {
            let mut played = Played::new();
            (0..LOOKED_AT).for_each(|_| played.see(4));
            for n in 0..1000 {
                played.frame(played.last + Duration::from_millis(takes[n % 3]), Begins::Ahead);
            }
            let held = played.gaps[14..].iter().take_while(|gap| **gap == 4).count();
            assert!(held <= (ASKS + SETTLES + MEASURED) as usize, "{held} at 60 with {takes:?}");
            let after = &played.gaps[14 + held..][..600];
            assert_eq!(after.iter().sum::<u32>() / 200, steps, "{takes:?}: {:?}", &after[..60]);
        }
    }

    /// Eight of its frames in a row look like a video, over and over.
    #[test]
    fn a_client_with_slow_stretches_is_not_held_again_after_each() {
        let mut played = Played::new();
        (0..LOOKED_AT).for_each(|_| played.see(4));
        for n in 0..4096 {
            let slow = (22..30).contains(&(n % 32));
            played.frame(played.last + Duration::from_micros(if slow { 9000 } else { 8500 }), Begins::Ahead);
        }
        let took: u32 = played.gaps[1000..].iter().sum();
        let rate = 240 * played.gaps[1000..].len() as u32 / took;
        assert!(rate >= 68, "{rate} a second, and it could do 73");
    }

    /// The eight frames for which it is held to nothing bring a late one of before in time again, over and over at the same place.
    #[test]
    fn a_video_of_59_94_is_not_taken_for_a_client_that_can_be_faster() {
        for from in 0..42 {
            let mut played = Played::new();
            let begun = played.last + Duration::from_millis(from);
            for n in 0..4000 {
                let late = Duration::from_millis(2) * (n % 2);
                played.frame(begun + Duration::from_nanos(16_683_333) * n + late, Begins::Ahead);
                assert_eq!(played.steps.video.free, 0, "frame {n}, from {from} ms");
            }
        }
    }

    /// The frames of a hand come at every refresh, which says nothing of the video under it.
    #[test]
    fn a_video_is_even_after_a_scroll() {
        let mut worst = 0;
        for (from, at) in (0..42).step_by(3).flat_map(|from| (236..256).map(move |at| (from, at))) {
            let mut played = Played::new();
            let begun = played.last + Duration::from_millis(from);
            let ready = |n: u32| begun + VIDEO * n + Duration::from_millis(2) * (n % 2);
            (0..at).for_each(|n| played.frame(ready(n), Begins::Ahead));
            (0..120).for_each(|_| played.frame(played.last + Duration::from_micros(500), Begins::Late));
            let (seen, next) = (played.gaps.len(), (played.last - begun).as_nanos().div_ceil(VIDEO.as_nanos()) as u32);
            (next..next + 1000).for_each(|n| played.frame(ready(n), Begins::Ahead));
            worst = worst.max(played.gaps[seen..].iter().filter(|gap| **gap != 4).count());
        }
        assert!(worst <= 60, "{worst} of 1000 are uneven");
    }

    /// What makes up for it is no speed. It comes shortly before the frames that are held to nothing, or among them.
    #[test]
    fn a_video_that_misses_a_frame_is_even_again() {
        for (from, missed, late) in (0..42)
            .step_by(6)
            .flat_map(|from| (196..228).flat_map(move |n| [5, 7, 10].map(move |late| (from, n, late))))
        {
            let mut played = Played::new();
            let begun = played.last + Duration::from_millis(from);
            for n in 0..600 {
                if n == missed {
                    played.see(late);
                } else {
                    played.frame(begun + VIDEO * n + Duration::from_millis(2) * (n % 2), Begins::Ahead);
                }
                assert_eq!(played.steps.video.free, 0, "{late} at {missed}, frame {n}, from {from} ms");
            }
        }
    }

    /// It repeats itself after 36 frames, and 252 are seven times that.
    #[test]
    fn a_client_is_not_asked_at_its_slowest_each_time() {
        for (slow, all) in [(8, 36), (10, 32), (6, 12)] {
            let run = |held: bool| {
                let mut played = Played::new();
                (0..LOOKED_AT).for_each(|_| played.see(4));
                for n in 0..4096 {
                    let takes = Duration::from_micros(if n % all < all - slow { 8500 } else { 9000 });
                    if !held {
                        played.steps.video = Video::default();
                    }
                    played.frame(played.last + takes, Begins::Ahead);
                }
                played.gaps[1000..].iter().sum::<u32>()
            };
            let (held, free) = (run(true), run(false));
            assert!(held * 100 <= free * 110, "{slow} of {all}: {held} steps, and {free} when nothing holds it");
        }
    }

    /// A click or a pointer that moves a little says nothing of the program.
    #[test]
    fn a_hand_now_and_then_does_not_hold_a_client_that_can_be_faster() {
        for each in [60, 30] {
            let mut played = Played::new();
            (0..LOOKED_AT).for_each(|_| played.see(4));
            for n in 0..8000 {
                let takes = Duration::from_micros(if n % 32 < 24 { 8500 } else { 9000 });
                let begins = if n % each == each - 1 { Begins::Late } else { Begins::Ahead };
                played.frame(played.last + takes, begins);
            }
            let took: u32 = played.gaps[1000..].iter().sum();
            let rate = 240 * played.gaps[1000..].len() as u32 / took;
            assert!(rate >= 68, "{rate} a second with one of {each}, and it could do 73");
        }
    }

    /// They come as evenly as a video, and are none.
    #[test]
    fn a_video_after_a_slow_hand_is_not_asked_at_once() {
        for from in (0..42).step_by(3) {
            let mut played = Played::new();
            (0..320).for_each(|_| played.frame(played.last + Duration::from_millis(28), Begins::Late));
            let (seen, begun) = (played.gaps.len(), played.last + Duration::from_millis(from));
            (0..1000).for_each(|n| played.frame(begun + VIDEO * n + Duration::from_millis(2) * (n % 2), Begins::Ahead));
            let uneven = played.gaps[seen + 50..].iter().filter(|gap| **gap != 4).count();
            assert!(uneven <= 60, "{uneven} of 950, from {from} ms");
        }
    }

    #[test]
    fn a_video_with_a_click_while_it_is_asked_is_even() {
        for (late, from, at) in [1, 2, 3, 5]
            .into_iter()
            .flat_map(|late| (0..42).step_by(6).flat_map(move |from| (236..266).map(move |at| (late, from, at))))
        {
            let mut played = Played::new();
            let begun = played.last + Duration::from_millis(from);
            let ready = |n: u32| begun + VIDEO * n + Duration::from_millis(2) * (n % 2);
            (0..at).for_each(|n| played.frame(ready(n), Begins::Ahead));
            (0..late).for_each(|_| played.frame(played.last + Duration::from_micros(500), Begins::Late));
            let next = (played.last - begun).as_nanos().div_ceil(VIDEO.as_nanos()) as u32;
            for n in next..next + 40 {
                played.frame(ready(n), Begins::Ahead);
                assert_eq!(played.steps.video.free, 0, "{late} at {at}, frame {n}, from {from} ms");
            }
        }
    }

    #[test]
    fn a_video_after_a_scroll_is_not_as_free_as_what_was_there_before() {
        let mut played = Played::new();
        (0..LOOKED_AT).for_each(|_| played.see(4));
        for n in 0..(ASKS + SETTLES + MEASURED) as usize + 8 {
            played.frame(played.last + Duration::from_millis([7, 7, 10][n % 3]), Begins::Ahead);
        }
        assert!(played.steps.video.free > 0);
        (0..120).for_each(|_| played.frame(played.last + Duration::from_micros(500), Begins::Late));
        let (seen, begun) = (played.gaps.len(), played.last + Duration::from_millis(3));
        (0..1000).for_each(|n| played.frame(begun + VIDEO * n + Duration::from_millis(2) * (n % 2), Begins::Ahead));
        let uneven = played.gaps[seen..].iter().filter(|gap| **gap != 4).count();
        assert!(uneven <= 80, "{uneven} of 1000");
    }

    #[test]
    fn a_video_of_25_is_not_taken_for_a_film() {
        let mut played = Played::new();
        let begun = played.last + Duration::from_millis(7);
        for n in 0..1000 {
            let late = [0, 1, 1, 0, 0][n % 5];
            played.frame(begun + Duration::from_millis(40 * n as u64 + late), Begins::Ahead);
        }
        assert!(played.gaps[30..].iter().all(|gap| [9, 10].contains(gap)), "{:?}", &played.gaps[30..90]);
    }

    /// Seen in a browser on that panel: one refresh and three in turn, for as long as the video ran.
    #[test]
    fn a_video_does_not_stay_at_one_refresh_and_three() {
        let mut played = Played::new();
        [6, 2, 6, 2, 6, 2, 6, 2].into_iter().for_each(|gap| played.see(gap));
        played.client(1000, VIDEO, PERIOD + Duration::from_millis(5));
        let gaps = &played.gaps[14..];
        let uneven = gaps.iter().filter(|gap| **gap != 4).count();
        assert!(uneven <= 80, "{uneven} of 1000: {:?}", &gaps[..100]);
        assert!(played.wrong <= 10, "{} were seen at another moment than planned", played.wrong);
    }

    /// Right after the longest time for which a video is kept from single refreshes.
    #[test]
    fn what_draws_at_the_full_rate_after_a_video_has_it_in_half_a_second() {
        let mut played = Played::new();
        (0..7).for_each(|_| [6, 2].into_iter().for_each(|gap| played.see(gap)));
        played.see(6);
        assert_eq!(played.steps.video.calm, CALM.1);
        for _ in 0..100 {
            played.frame(played.last + Duration::from_millis(1), Begins::Ahead);
        }
        let held = played.gaps[21..].iter().take_while(|gap| **gap != 2).count();
        assert!(held <= CALM.1 as usize, "{held} at half the rate");
        assert!(played.gaps[21 + held..].iter().all(|gap| *gap == 2), "{:?}", played.gaps);
    }

    #[test]
    fn a_hand_that_waits_and_a_motion_of_ours_have_the_full_rate_at_once() {
        for begins in [Begins::Late, Begins::AtOnce] {
            let mut played = Played::new();
            [6, 2, 6, 2, 6, 2, 6, 2, 6].into_iter().for_each(|gap| played.see(gap));
            for _ in 0..20 {
                played.frame(played.last + Duration::from_micros(500), begins);
            }
            assert_eq!(played.gaps[15..], [2; 20], "{begins:?}");
            assert_eq!(played.wrong, 0, "{begins:?}");
        }
    }

    #[test]
    fn only_what_comes_every_few_whole_refreshes_is_a_video() {
        // What came before counts for so long, or a few frames less.
        const SEEN: u32 = LOOKED_AT_SLOW as u32 + 4;
        let plays = |rate: u32| {
            let mut played = Played::new();
            played.client(100, VIDEO, PERIOD);
            assert!(played.steps.video.every().is_some());
            let (every, mut plays) = (Duration::from_secs(1) / rate, 0);
            let begun = played.last + every;
            for n in 0..1000 + SEEN {
                played.frame(begun + every * n, Begins::Ahead);
                plays += u32::from(n >= SEEN && played.steps.video.every().is_some());
            }
            plays
        };
        assert_eq!([24, 30, 60].map(plays), [1000; 3]);
        let others = [25, 48, 50, 72, 90, 120].map(plays);
        // Once, when the video ends, and never again.
        assert!(others.iter().all(|plays| *plays <= 2 * CALM.0), "{others:?} of 1000");
    }

    #[test]
    fn after_a_rest_or_a_fixed_rate_nothing_is_left_of_a_video() {
        for rests in [false, true] {
            let mut played = Played::new();
            [6, 2, 6, 2, 6, 2, 6, 2, 6].into_iter().for_each(|gap| played.see(gap));
            assert!(played.steps.video.every().is_some() && played.steps.video.calm > 0);
            if rests {
                played.see(PLAYS + 1);
            } else {
                played.steps.interrupted();
            }
            assert!(!played.steps.video.every().is_some() && played.steps.video.calm == 0);
        }
    }

    #[test]
    fn a_display_that_takes_a_frame_at_any_moment_is_not_held_to_refreshes() {
        let (mut steps, mut at) = (other(), Time::ZERO);
        for _ in 0..20 {
            steps.seen(at, None, PERIOD, true);
            at = at + VIDEO;
        }
        assert!(steps.video.every().is_some());
        assert_eq!(steps.next(PERIOD, true), (None, latch::ahead(PERIOD)));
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
