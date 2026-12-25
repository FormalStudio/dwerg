//! When each output's next frame is begun. All outputs are planned together, because they share one thread and often one
//! GPU. Must never know a display or a clock: a backend describes the frames, and gets moments back.
//!
//! An output with a fixed rate has a deadline. A frame that is late there is seen a whole refresh later. A display with a
//! variable rate has none: it takes a frame at any moment once its shortest frame time has passed. So the fixed ones are
//! planned first, backwards from their deadlines, and the variable ones get what is left.
//!
//! What a frame costs is not known before it is drawn. [`Costs`] expects the slowest of the last ones.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_render::DeviceId;

use crate::backend::Schedule;

/// Kept free between the end of a frame's drawing and the moment the display takes it, at least.
pub const MARGIN: Duration = Duration::from_millis(1);

/// How many deadlines of an output with a fixed rate the others have to leave room for.
const AHEAD: u32 = 3;

/// When a display can take the next frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// At its refreshes and at no other moment.
    Fixed {
        /// The first one the frame could still be ready for.
        next: Time,
        /// The time from one to the next.
        period: Duration,
    },
    /// At any moment from this one on, which is its last flip and its shortest frame time.
    Variable {
        /// The moment. Past after a rest.
        from: Time,
        /// When it takes one only at steps counted from there: the time from one to the next. The panel of an M4 laptop, of
        /// 120 Hz, has 240 of them in a second.
        step: Option<Duration>,
    },
}

/// The last frame of an output that was not seen yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    /// Its GPU still draws it. No room is kept for the next one, since nobody knows when that can begin: with it in the
    /// plan, a frame that never ends would hold up every other output.
    Drawing,
    /// It is drawn and waits for its refresh. Room is kept for the next one, which begins after that.
    Drawn,
}

/// The next frame of an output that has something new to show.
#[derive(Clone, Copy, Debug)]
pub struct Job {
    /// Where.
    pub output: OutputId,
    /// What draws it.
    pub device: DeviceId,
    /// When it can be shown.
    pub pace: Pace,
    /// The frame before it, when that was not seen yet. Then this one is not in the answer.
    pub pending: Option<Pending>,
    /// When there is a buffer to draw into: its last flip.
    pub free: Time,
    /// What the frame costs the compositor's thread, before the GPU gets it.
    pub thread: Duration,
    /// What it costs the GPU after that.
    pub gpu: Duration,
    /// What is kept free after that, [`MARGIN`] or more.
    pub margin: Duration,
}

/// The frames [`Costs`] looks back at.
const REMEMBERED: usize = 32;

/// How much of what [`Costs`] adds to the margin after a frame that came late goes with each one that does not.
const FORGIVEN: u32 = 64;

/// What the frames of an output cost, learned from the last ones.
///
/// The first frame after a rest is kept apart. Its GPU has to wake up and can take five times as long, and with one record
/// for both every frame of a motion would begin that much too early.
#[derive(Clone, Debug)]
pub struct Costs {
    moving: VecDeque<(Duration, Duration)>,
    rested: VecDeque<(Duration, Duration)>,
    extra: Duration,
    most: Duration,
}

impl Costs {
    /// Of an output with this time from one refresh to the next.
    pub fn new(period: Duration) -> Self {
        let empty = || VecDeque::with_capacity(REMEMBERED);
        Self { moving: empty(), rested: empty(), extra: Duration::ZERO, most: period / 2 }
    }

    /// What the next frame costs the thread and the GPU, by the slowest of the last ones. Before the first one it is a
    /// guess, and a low one: with a whole refresh for it, a new output would drive the others' frames from theirs.
    pub fn expected(&self, rested: bool) -> (Duration, Duration) {
        let slowest = |frames: &VecDeque<(Duration, Duration)>| {
            let thread = frames.iter().map(|(thread, _)| *thread).max()?;
            Some((thread, frames.iter().map(|(_, gpu)| *gpu).max()?))
        };
        let (first, second) = if rested { (&self.rested, &self.moving) } else { (&self.moving, &self.rested) };
        let (thread, gpu) = slowest(first).or_else(|| slowest(second)).unwrap_or((self.most / 4, self.most / 2));
        // More than a refresh is late in any case, and room for it would be taken from the others for nothing.
        (thread.min(self.most), gpu.min(self.most))
    }

    /// Notes what a frame cost. One for which the GPU drew nothing, since only the pointer has moved or a game's own buffer is
    /// shown, says nothing of the next one that is drawn, and is not noted.
    pub fn note(&mut self, rested: bool, thread: Duration, gpu: Option<Duration>) {
        let Some(gpu) = gpu else { return };
        let frames = if rested { &mut self.rested } else { &mut self.moving };
        if frames.len() == REMEMBERED {
            frames.pop_front();
        }
        frames.push_back((thread, gpu));
    }

    /// What the next frame's [`Job::margin`] is.
    pub fn margin(&self) -> Duration {
        MARGIN + self.extra
    }

    /// Notes whether a frame was seen when it was to be. The margin grows at once and shrinks slowly.
    pub fn seen(&mut self, in_time: bool) {
        self.extra =
            if in_time { self.extra - self.extra / FORGIVEN } else { (self.extra * 2 + MARGIN / 2).min(self.most) };
    }
}

/// Until when frames that were begun keep the thread and the GPUs.
#[derive(Clone, Debug, Default)]
pub struct Busy {
    /// The compositor's thread.
    pub thread: Time,
    /// The GPUs. One without an entry is free.
    pub devices: BTreeMap<DeviceId, Time>,
}

/// The latest safe moment to begin each of these frames, and when it is seen. No two of them want the thread or a GPU at
/// the same time.
///
/// A frame for a variable display that does not fit where it wants to be is drawn earlier, and still shown on time. When
/// there is no room before it either, it is drawn and shown later. It never moves a frame of a fixed display.
///
/// A frame that costs more than a whole refresh gets the first deadline that it could meet alone, however far that is.
/// What it costs is only learned again by drawing it, so without a plan its output would stand still for good.
///
/// One whose last frame is [`Pending`] has no plan.
pub fn plan(now: Time, busy: &Busy, jobs: &[Job]) -> Vec<Schedule> {
    let now = nanoseconds(now);
    let jobs: Vec<_> = jobs.iter().filter(|job| job.pending != Some(Pending::Drawing)).collect();
    // Two frames that are due at almost the same moment have room for both margins or for one after the other. A smaller
    // margin may lose a frame, and no room does.
    let (mut taken, mut plans, mut all) = fixed(now, busy, &jobs, 2);
    for halves in [1, 0] {
        if !all {
            (taken, plans, all) = fixed(now, busy, &jobs, halves);
        }
    }

    let mut variable: Vec<(i64, Option<i64>, &Job)> = Vec::new();
    for job in &jobs {
        if let Pace::Variable { from, step } = job.pace {
            variable.push((nanoseconds(from), step.map(length).filter(|step| *step > 0), job));
        }
    }
    variable.sort_by_key(|(from, ..)| *from);
    for (from, step, job) in variable {
        let work = Work::of(job);
        let earliest = now.max(nanoseconds(job.free));
        let wanted = from - length(job.margin) - work.all();
        let mut draw_at =
            taken.before(work, wanted, earliest).unwrap_or_else(|| taken.after(work, wanted.max(earliest)));
        let ready = |draw_at: i64| draw_at + work.all() + length(job.margin);
        let mut shown_at = from.max(ready(draw_at));
        if let Some(step) = step {
            shown_at = from + (shown_at - from + step - 1) / step * step;
            // It would only wait for the step.
            draw_at = taken.before(work, draw_at + shown_at - ready(draw_at), draw_at).unwrap_or(draw_at);
        }
        taken.add(work, draw_at);
        plans.insert(job.output, (draw_at, shown_at));
    }

    plans.retain(|output, _| !jobs.iter().any(|job| job.output == *output && job.pending.is_some()));
    plans
        .into_iter()
        .map(|(output, (draw_at, shown_at))| Schedule { output, draw_at: time(draw_at), shown_at: time(shown_at) })
        .collect()
}

/// What is given away, when the frames are begun and seen, and whether each has the first deadline it could meet alone.
type Fixed = (Taken, BTreeMap<OutputId, (i64, i64)>, bool);

/// Plans the outputs with a fixed rate, with this many halves of their margins.
fn fixed(now: i64, busy: &Busy, jobs: &[&Job], halves: i64) -> Fixed {
    let (mut taken, mut plans, mut all) = (Taken::new(busy), BTreeMap::new(), true);
    let mut deadlines: Vec<(i64, i64, bool, &Job)> = Vec::new();
    for job in jobs {
        let Pace::Fixed { next, period } = job.pace else { continue };
        let (work, next, period) = (Work::of(job), nanoseconds(next), length(period).max(1));
        let free = now.max(nanoseconds(job.free));
        let ready = taken.after(work, free) + work.all();
        let first = next + ((ready - next).max(0) + period - 1) / period * period;
        deadlines.push((first, free, true, job));
        deadlines.extend((1..i64::from(AHEAD)).map(|n| {
            let at = first + n * period;
            (at, free.max(at - period), false, *job)
        }));
    }

    deadlines.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    for (deadline, earliest, first, job) in deadlines {
        let work = Work::of(job);
        let in_time = |at: &i64| at + work.all() <= deadline;
        let draw_at = taken
            .before(work, deadline - length(job.margin) * halves / 2 - work.all(), earliest)
            .or_else(|| Some(taken.after(work, earliest)).filter(in_time));
        // The first one comes last and is the answer, unless it is lost: then the one behind it stands.
        if let Some(draw_at) = draw_at {
            taken.add(work, draw_at);
            plans.insert(job.output, (draw_at, deadline));
        } else {
            all &= !first;
        }
    }
    (taken, plans, all)
}

/// A job's time on the thread and then on its GPU, without a gap.
#[derive(Clone, Copy)]
struct Work {
    device: DeviceId,
    thread: i64,
    gpu: i64,
}

impl Work {
    fn of(job: &Job) -> Self {
        Self { device: job.device, thread: length(job.thread), gpu: length(job.gpu) }
    }

    fn all(self) -> i64 {
        self.thread + self.gpu
    }
}

/// What is given away of the thread and of each GPU, as starts and ends.
#[derive(Default)]
struct Taken {
    thread: Vec<(i64, i64)>,
    devices: BTreeMap<DeviceId, Vec<(i64, i64)>>,
}

impl Taken {
    fn new(busy: &Busy) -> Self {
        let until = |end: Time| vec![(i64::MIN / 2, nanoseconds(end))];
        Self {
            thread: until(busy.thread),
            devices: busy.devices.iter().map(|(device, end)| (*device, until(*end))).collect(),
        }
    }

    fn add(&mut self, work: Work, at: i64) {
        self.thread.push((at, at + work.thread));
        self.devices.entry(work.device).or_default().push((at + work.thread, at + work.all()));
    }

    /// Something that is in the way of work begun at a moment: the last beginning before it, and the first after it.
    fn clash(&self, work: Work, at: i64) -> Option<(i64, i64)> {
        let device = self.devices.get(&work.device).map_or(&[][..], Vec::as_slice);
        [(self.thread.as_slice(), 0, work.thread), (device, work.thread, work.gpu)].into_iter().find_map(
            |(taken, offset, length)| {
                let (start, end) = taken.iter().find(|(s, e)| *s < at + offset + length && at + offset < *e)?;
                Some((start - length - offset, end - offset))
            },
        )
    }

    /// The last free beginning not after `wanted` and not before `earliest`.
    fn before(&self, work: Work, wanted: i64, earliest: i64) -> Option<i64> {
        let mut at = wanted;
        while at >= earliest {
            let Some((before, _)) = self.clash(work, at) else { return Some(at) };
            at = before;
        }
        None
    }

    /// The first free beginning from `at` on.
    fn after(&self, work: Work, mut at: i64) -> i64 {
        while let Some((_, after)) = self.clash(work, at) {
            at = after;
        }
        at
    }
}

fn length(of: Duration) -> i64 {
    of.as_nanos() as i64
}

fn nanoseconds(at: Time) -> i64 {
    length(at.since_start())
}

fn time(nanoseconds: i64) -> Time {
    Time::from_start(Duration::from_nanos(nanoseconds.max(0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU: DeviceId = DeviceId(0);
    const OTHER: DeviceId = DeviceId(1);

    fn ms(value: f64) -> Duration {
        Duration::from_secs_f64(value / 1000.)
    }

    fn at(value: f64) -> Time {
        Time::from_start(ms(value))
    }

    /// One millisecond of the thread and two of the GPU.
    fn job(output: u32, device: DeviceId, pace: Pace) -> Job {
        let output = OutputId::new(output).unwrap();
        Job { output, device, pace, pending: None, free: Time::ZERO, thread: ms(1.), gpu: ms(2.), margin: MARGIN }
    }

    fn fixed(next: f64) -> Pace {
        Pace::Fixed { next: at(next), period: ms(8.) }
    }

    fn variable(from: f64) -> Pace {
        Pace::Variable { from: at(from), step: None }
    }

    /// Beginnings and moments shown, by output.
    fn planned(now: f64, busy: &Busy, jobs: &[Job]) -> Vec<(f64, f64)> {
        let ms = |time: Time| time.since_start().as_micros() as f64 / 1000.;
        plan(at(now), busy, jobs).iter().map(|s| (ms(s.draw_at), ms(s.shown_at))).collect()
    }

    #[test]
    fn a_later_deadline_moves_the_earlier_beginning_when_they_share_a_gpu() {
        let apart = [job(1, GPU, fixed(16.)), job(2, OTHER, fixed(16.5))];
        let together = [apart[0], job(2, GPU, fixed(16.5))];
        assert_eq!(planned(8., &Busy::default(), &together), [(10.5, 16.), (12.5, 16.5)]);
        // Only the thread is in the way: 12 to 13 would touch 12.5 to 13.5.
        assert_eq!(planned(8., &Busy::default(), &apart), [(11.5, 16.), (12.5, 16.5)]);
    }

    #[test]
    fn a_variable_display_at_its_shortest_frame_time_is_shown_on_time() {
        assert_eq!(planned(8., &Busy::default(), &[job(1, GPU, variable(16.))]), [(12., 16.)]);
    }

    #[test]
    fn a_variable_display_after_a_rest_is_drawn_at_once() {
        assert_eq!(planned(100., &Busy::default(), &[job(1, GPU, variable(16.))]), [(100., 104.)]);
    }

    #[test]
    fn a_variable_display_with_steps_is_drawn_for_the_next_one_it_can_meet() {
        let steps = |from| job(1, GPU, Pace::Variable { from: at(from), step: Some(ms(4.)) });
        assert_eq!(planned(8., &Busy::default(), &[steps(16.)]), [(12., 16.)]);
        assert_eq!(planned(17., &Busy::default(), &[steps(16.)]), [(20., 24.)]);
        assert_eq!(planned(18., &Busy::default(), &[steps(16.)]), [(20., 24.)]);
        // The GPU belongs to the other one from 21.5 to 23.5, so it is drawn before that.
        let jobs = [steps(16.), job(2, GPU, fixed(24.5))];
        assert_eq!(planned(17., &Busy::default(), &jobs), [(18.5, 24.), (20.5, 24.5)]);
    }

    #[test]
    fn a_variable_display_goes_before_a_fixed_one_and_keeps_its_time() {
        let jobs = [job(1, GPU, variable(16.)), job(2, GPU, fixed(16.5))];
        assert_eq!(planned(8., &Busy::default(), &jobs), [(10.5, 16.), (12.5, 16.5)]);
    }

    #[test]
    fn a_variable_display_without_room_before_goes_behind_and_is_shown_later() {
        let jobs = [job(1, GPU, variable(16.)), job(2, GPU, fixed(16.5))];
        // At 11 it is too late to be done by 13.5, when the GPU belongs to the other one.
        assert_eq!(planned(11., &Busy::default(), &jobs), [(14.5, 18.5), (12.5, 16.5)]);
    }

    #[test]
    fn a_frame_waits_for_the_gpu_and_says_when_it_is_late() {
        let busy = Busy { thread: at(8.), devices: [(GPU, at(20.))].into() };
        assert_eq!(planned(8., &busy, &[job(1, GPU, fixed(16.))]), [(20., 24.)]);
        assert_eq!(planned(8., &busy, &[job(1, OTHER, fixed(16.))]), [(12., 16.)]);
    }

    #[test]
    fn margins_give_way_before_a_frame_is_lost() {
        let jobs = [job(1, GPU, fixed(16.)), Job { gpu: ms(3.), ..job(2, GPU, fixed(16.5)) }];
        assert_eq!(planned(9.5, &Busy::default(), &jobs), [(9.5, 16.), (11.5, 16.5)]);
        assert_eq!(planned(10.4, &Busy::default(), &jobs), [(10.5, 16.), (12.5, 16.5)]);
    }

    #[test]
    fn a_frame_that_costs_more_than_a_refresh_is_still_drawn() {
        let slow = Job { thread: ms(12.), ..job(1, GPU, fixed(16.)) };
        assert_eq!(planned(8.5, &Busy::default(), &[slow]), [(9., 24.)]);
    }

    /// The MacBook's desk: the panel with a variable rate of up to 120 Hz beside a monitor of 144 Hz, in 5,000 positions
    /// to each other.
    #[test]
    fn a_fixed_display_never_loses_a_frame_to_a_variable_one() {
        let period = ms(1000. / 144.);
        for step in 0..5000 {
            let phase = f64::from(step) * 1000. / 144. / 5000.;
            let next = at(20.) + ms(phase);
            let monitor = Job {
                pace: Pace::Fixed { next, period },
                free: at(20. + phase - 1000. / 144.),
                ..job(1, GPU, fixed(0.))
            };
            let panel = Job { free: at(12.), ..job(2, GPU, variable(12. + 1000. / 120.)) };
            let plans = plan(at(12.), &Busy::default(), &[monitor, panel]);
            assert_eq!(plans[0].shown_at, next, "{phase}");
            let late = plans[1].shown_at - at(12. + 1000. / 120.);
            assert!(late <= ms(4.), "{phase}: {late:?}");
            let gpu = |s: &Schedule| (s.draw_at + ms(1.), s.draw_at + ms(3.));
            let ((a, b), (c, d)) = (gpu(&plans[0]), gpu(&plans[1]));
            assert!(b <= c || d <= a, "{phase}: both are on the GPU");
        }
    }

    #[test]
    fn a_frame_that_never_ends_delays_no_other_output() {
        let alone = [job(2, GPU, fixed(16.5))];
        let stuck = Job { pending: Some(Pending::Drawing), ..job(1, GPU, fixed(16.)) };
        for now in [8., 11., 13.] {
            assert_eq!(planned(now, &Busy::default(), &[stuck, alone[0]]), planned(now, &Busy::default(), &alone));
        }
    }

    #[test]
    fn room_is_kept_for_an_output_whose_last_frame_waits_for_its_refresh() {
        let waits = Job { pending: Some(Pending::Drawn), free: at(8.), ..job(1, GPU, fixed(16.)) };
        // Without the other one it would begin at 12.5.
        assert_eq!(planned(7., &Busy::default(), &[waits, job(2, GPU, fixed(16.))]), [(10., 16.)]);
    }

    #[test]
    fn a_frame_after_a_rest_is_expected_to_cost_what_such_frames_did() {
        let mut costs = Costs::new(ms(8.));
        assert_eq!(costs.expected(false), (ms(1.), ms(2.)));
        costs.note(true, ms(2.), Some(ms(3.)));
        (0..40).for_each(|n| costs.note(false, ms(0.5), Some(ms(if n == 0 { 7. } else { 1. }))));
        assert_eq!(costs.expected(true), (ms(2.), ms(3.)));
        assert_eq!(costs.expected(false), (ms(0.5), ms(1.)), "the slow one is more than 32 frames ago");
        costs.note(false, ms(20.), Some(ms(1.)));
        assert_eq!(costs.expected(false), (ms(4.), ms(1.)), "one that is late in any case");
    }

    /// A menu is drawn after the pointer alone has moved for a while.
    #[test]
    fn frames_that_drew_nothing_do_not_hide_what_one_costs_that_does() {
        let mut costs = Costs::new(ms(16.));
        costs.note(false, ms(1.), Some(ms(5.)));
        (0..100).for_each(|_| costs.note(false, ms(0.2), None));
        let (thread, gpu) = costs.expected(false);
        let menu = Job { pace: Pace::Fixed { next: at(16.), period: ms(16.) }, thread, gpu, ..job(1, GPU, fixed(16.)) };
        assert_eq!(planned(0., &Busy::default(), &[menu]), [(9., 16.)]);
    }

    #[test]
    fn the_margin_grows_at_once_after_a_late_frame_and_shrinks_slowly() {
        let mut costs = Costs::new(ms(8.));
        costs.seen(false);
        assert_eq!(costs.margin(), ms(1.5));
        costs.seen(false);
        assert_eq!(costs.margin(), ms(2.5));
        (0..10).for_each(|_| costs.seen(true));
        assert!(costs.margin() > ms(2.2));
        (0..600).for_each(|_| costs.seen(true));
        assert!(costs.margin() < ms(1.01));
        (0..9).for_each(|_| costs.seen(false));
        assert_eq!(costs.margin(), ms(5.), "half a refresh at most");
    }
}
