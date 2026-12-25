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

use crate::backend::{Motion, Schedule};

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
        /// When it takes one only at steps, which are then half its shortest frame time.
        steps: Option<Steps>,
    },
}

/// The moments at which a display with a variable rate takes a frame, when it does not take one at any.
///
/// The panel of an M4 laptop, of 120 Hz, has 240 steps in a second. It also shows its picture again by itself: after a
/// frame that stays for longer than the one before it, and then again and again, a step later each time, but always at every
/// tenth step. Like any frame that one takes two steps, so a new one has to be there with it, or comes two steps after it.
/// This was measured with a program that does nothing but flip, and no document says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steps {
    /// From one to the next.
    pub length: Duration,
    /// How many steps after the last frame the panel shows it again.
    pub hold: u32,
}

impl Steps {
    /// The panel shows its picture again after this many in any case. It cannot go below 24 Hz.
    const MOST: u32 = 10;

    /// Whether the display takes a frame this many steps after the last one. Two are the least.
    pub fn takes(self, step: i64) -> bool {
        let most = i64::from(Self::MOST);
        let (mut hold, mut last) = (i64::from(self.hold), 0);
        while hold + 2 <= most {
            if last % most + hold + 2 <= most {
                last += hold;
                hold += 1;
            } else {
                last = (last / most + 1) * most;
            }
            if step <= last + 1 {
                return step <= last;
            }
        }
        step % most != 1
    }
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
    /// What the display needs after that. A frame that would be there later is not planned for that moment.
    pub needs: Duration,
    /// What is kept free after the drawing, if there is room: `needs` and some more.
    pub margin: Duration,
    /// What moves in it. One that [runs by the clock](Motion::runs_by_the_clock) is begun as soon as a variable display has a
    /// buffer for it, since it shows the same then. What is left before the display takes it is there for the kernel, which
    /// can leave a thread waiting for 3 ms behind another program's, its own that drive the display too. A fixed display is
    /// not known to need that, and there a client that draws after its callback would come a refresh later.
    pub motion: Motion,
}

/// How long before a step a frame is done that is only [watched](Motion::Watched). A program that did nothing but flip lost
/// 33 of 2,392 frames with a busy processor when it handed them over 2.2 ms before, and 1 of 2,400 with this. Much more
/// is too early: from 5.8 ms on, the panel shows its last picture again first.
const WATCHED_AHEAD: Duration = Duration::from_millis(5);

/// A watched frame is shown fewer than this many steps later than it could be, to be as far from the last one as before.
/// With 2, a second late one in a row began the same row of refused steps again.
const LAG: i64 = 3;

/// The frames [`Costs`] looks back at.
const REMEMBERED: usize = 32;

/// How much of what [`Costs`] adds to the margin after a frame that came late goes with each one that does not.
const FORGIVEN: u32 = 64;

/// What a frame is, as far as that says what it costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The first one of a motion. It can have passes that the last one had not, like the blur behind the overview.
    Starts,
    /// The first one after a rest. Its GPU has to wake up and can take five times as long.
    Rested,
    /// Any other.
    Follows,
}

/// What the frames of an output cost, learned from the last ones.
///
/// Each [`Kind`] has a record of its own. With one for all, every frame of a motion would begin as early as its first one.
#[derive(Clone, Debug)]
pub struct Costs {
    moving: VecDeque<(Duration, Duration)>,
    rested: VecDeque<(Duration, Duration)>,
    starts: VecDeque<(Duration, Duration)>,
    extra: Duration,
    most: Duration,
}

impl Costs {
    /// Of an output with this time from one refresh to the next.
    pub fn new(period: Duration) -> Self {
        let empty = || VecDeque::with_capacity(REMEMBERED);
        Self { moving: empty(), rested: empty(), starts: empty(), extra: Duration::ZERO, most: period / 2 }
    }

    /// What the next frame costs the thread and the GPU, by the slowest of the last ones. Before the first one it is a
    /// guess, and a low one: with a whole refresh for it, a new output would drive the others' frames from theirs.
    pub fn expected(&self, kind: Kind) -> (Duration, Duration) {
        let slowest = |frames: &VecDeque<(Duration, Duration)>| {
            let thread = frames.iter().map(|(thread, _)| *thread).max()?;
            Some((thread, frames.iter().map(|(_, gpu)| *gpu).max()?))
        };
        let guess = (self.most / 4, self.most / 2);
        let (thread, gpu) = match kind {
            Kind::Starts => slowest(&self.starts).unwrap_or_else(|| {
                let (thread, gpu) = self.expected(Kind::Follows);
                (thread.max(guess.0), gpu.max(self.most))
            }),
            Kind::Rested => slowest(&self.rested).or_else(|| slowest(&self.moving)).unwrap_or(guess),
            Kind::Follows => slowest(&self.moving).or_else(|| slowest(&self.rested)).unwrap_or(guess),
        };
        // More than a refresh is late in any case, and room for it would be taken from the others for nothing.
        (thread.min(self.most), gpu.min(self.most))
    }

    /// Notes what a frame cost. One for which the GPU drew nothing, since only the pointer has moved or a game's own buffer is
    /// shown, says nothing of the next one that is drawn, and is not noted.
    pub fn note(&mut self, kind: Kind, thread: Duration, gpu: Option<Duration>) {
        let Some(gpu) = gpu else { return };
        let frames = match kind {
            Kind::Starts => {
                // The second one of a motion is like it.
                self.note(Kind::Follows, thread, Some(gpu));
                &mut self.starts
            }
            Kind::Rested => &mut self.rested,
            Kind::Follows => &mut self.moving,
        };
        if frames.len() == REMEMBERED {
            frames.pop_front();
        }
        frames.push_back((thread, gpu));
    }

    /// What the next frame's [`Job::margin`] is, or more if the display needs more.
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

    let mut variable: Vec<(i64, Option<Steps>, &Job)> = Vec::new();
    for job in &jobs {
        if let Pace::Variable { from, steps } = job.pace {
            variable.push((nanoseconds(from), steps.filter(|steps| !steps.length.is_zero()), job));
        }
    }
    variable.sort_by_key(|(from, ..)| *from);
    for (from, steps, job) in variable {
        let work = Work::of(job);
        let earliest = now.max(nanoseconds(job.free));
        let watched = matches!(job.motion, Motion::Watched { .. }) && steps.is_some();
        let early = job.motion.runs_by_the_clock();
        let margin = length(if watched { WATCHED_AHEAD } else { job.margin });
        let wanted = if early { earliest } else { from - margin - work.all() };
        let mut draw_at =
            taken.before(work, wanted, earliest).unwrap_or_else(|| taken.after(work, wanted.max(earliest)));
        let ready = |draw_at: i64| draw_at + work.all() + length(job.needs);
        let mut shown_at = from.max(ready(draw_at));
        if let Some(steps) = steps {
            let step = length(steps.length);
            let mut after = (shown_at - from + step - 1) / step;
            // A video comes at the same moment of a step for a long time. When that leaves too little it is shown a step
            // later, all of it. A client that draws at the full rate would lose that rate.
            let done = draw_at + work.all() + length(WATCHED_AHEAD);
            if watched && after > 0 {
                after = after.max((done - from + step - 1) / step);
            }
            // After one that was late the next would be shown a step sooner to make up for it. The panel then refuses the
            // step that the one after that is planned for, and so on for as long as the video runs.
            if let Motion::Watched { due: Some(due) } = job.motion {
                let as_before = (nanoseconds(due) - from + step / 2) / step;
                if from + as_before * step < done + LAG * step {
                    after = after.max(as_before);
                }
            }
            // The first one it can take is two after the last frame.
            shown_at = from + (after + i64::from(!steps.takes(after + 2))) * step;
            if !early {
                // The panel expects the next frame as long after this one as this one is handed over after the last. With
                // some handed over early it shows its picture again at other steps than `takes` says.
                let wanted = shown_at - margin - work.all();
                draw_at = taken.before(work, wanted, draw_at).unwrap_or(draw_at);
            }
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
        Job {
            output,
            device,
            pace,
            pending: None,
            free: Time::ZERO,
            thread: ms(1.),
            gpu: ms(2.),
            needs: MARGIN,
            margin: MARGIN,
            motion: Motion::None,
        }
    }

    fn fixed(next: f64) -> Pace {
        Pace::Fixed { next: at(next), period: ms(8.) }
    }

    fn variable(from: f64) -> Pace {
        Pace::Variable { from: at(from), steps: None }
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
    fn a_variable_display_with_steps_shows_a_frame_at_the_next_one_it_can_meet() {
        let steps =
            |from| job(1, GPU, Pace::Variable { from: at(from), steps: Some(Steps { length: ms(4.), hold: 5 }) });
        assert_eq!(planned(8., &Busy::default(), &[steps(16.)]), [(12., 16.)]);
        assert_eq!(planned(17., &Busy::default(), &[steps(16.)]), [(20., 24.)]);
        assert_eq!(planned(20.5, &Busy::default(), &[steps(16.)]), [(24., 28.)]);
        // Its last flip was at 8, and it shows that picture again at 28, five steps after it.
        assert_eq!(planned(21.5, &Busy::default(), &[steps(16.)]), [(24., 28.)]);
        assert_eq!(planned(24.5, &Busy::default(), &[steps(16.)]), [(32., 36.)]);
    }

    #[test]
    fn a_motion_leaves_the_time_it_has_behind_its_frames_and_comes_no_later_for_it() {
        let after_a_stall = |motion, pace| Job { motion, margin: ms(6.), free: at(8.), ..job(1, GPU, pace) };
        assert_eq!(planned(8., &Busy::default(), &[after_a_stall(Motion::Runs, variable(16.))]), [(8., 16.)]);
        let calm = Job { margin: ms(2.), ..after_a_stall(Motion::None, variable(16.)) };
        assert_eq!(planned(8., &Busy::default(), &[calm]), [(11., 16.)]);
    }

    #[test]
    fn a_video_that_comes_shortly_before_a_step_is_shown_a_step_later_from_then_on() {
        let video = |last: f64, now: f64, motion| {
            let pace = Pace::Variable { from: at(last + 8.), steps: Some(Steps { length: ms(4.), hold: 5 }) };
            planned(now, &Busy::default(), &[Job { motion, free: at(last), ..job(1, GPU, pace) }])
        };
        assert_eq!(video(0., 11., Motion::None), [(12., 16.)]);
        const WATCHED: Motion = Motion::Watched { due: None };
        assert_eq!(video(0., 11., WATCHED), [(12., 20.)]);
        // The next ones have the time they need, and stay 16 ms apart.
        assert_eq!(video(20., 27., WATCHED), [(28., 36.)]);
        assert_eq!(video(36., 43., WATCHED), [(44., 52.)]);
        assert_eq!(video(0., 4., WATCHED), [(4., 8.)], "one at the full rate stays there");
    }

    #[test]
    fn a_video_keeps_its_pace_after_a_frame_that_was_late() {
        let next = |last: f64, came: f64, took: f64| {
            let pace = Pace::Variable { from: at(last + 8.), steps: Some(Steps { length: ms(4.), hold: 5 }) };
            let motion = Motion::Watched { due: Some(at(came + took)) };
            planned(came, &Busy::default(), &[Job { motion, free: at(last), ..job(1, GPU, pace) }])[0].1
        };
        // One every 16 ms, seen 11 ms after it came.
        assert_eq!(next(16., 21., 11.), 32.);
        // That one was late by a step, and those after it are as far apart as before.
        assert_eq!(next(36., 37., 15.), 52.);
        assert_eq!(next(52., 53., 15.), 68.);
        assert_eq!(next(72., 69., 19.), 88.);
        // One that would wait for much longer than it has to is shown as soon as it can be.
        assert_eq!(next(92., 93., 31.), 100.);
    }

    /// What a program that only flips saw on the panel of an M4 laptop, with the same time between all frames before.
    #[test]
    fn a_panel_refuses_the_step_after_the_one_at_which_it_shows_its_picture_again() {
        let refused =
            |hold, until| (2..=until).filter(|n| !Steps { length: ms(4.), hold }.takes(*n)).collect::<Vec<_>>();
        assert_eq!(refused(3, 42), [4, 8, 11, 16, 21, 27, 31, 38, 41]);
        assert_eq!(refused(4, 12), [5, 11]);
        assert_eq!(refused(5, 42), [6, 11, 17, 21, 28, 31, 39, 41]);
        assert_eq!(refused(6, 12), [7, 11]);
        assert_eq!(refused(7, 12), [8, 11]);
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
        assert_eq!(costs.expected(Kind::Follows), (ms(1.), ms(2.)));
        costs.note(Kind::Rested, ms(2.), Some(ms(3.)));
        (0..=REMEMBERED).for_each(|n| costs.note(Kind::Follows, ms(0.5), Some(ms(if n == 0 { 7. } else { 1. }))));
        assert_eq!(costs.expected(Kind::Rested), (ms(2.), ms(3.)));
        assert_eq!(costs.expected(Kind::Follows), (ms(0.5), ms(1.)), "the slow one is too long ago");
        costs.note(Kind::Follows, ms(20.), Some(ms(1.)));
        assert_eq!(costs.expected(Kind::Follows), (ms(4.), ms(1.)), "one that is late in any case");
    }

    /// A menu is drawn after the pointer alone has moved for a while.
    #[test]
    fn frames_that_drew_nothing_do_not_hide_what_one_costs_that_does() {
        let mut costs = Costs::new(ms(16.));
        costs.note(Kind::Follows, ms(1.), Some(ms(5.)));
        (0..100).for_each(|_| costs.note(Kind::Follows, ms(0.2), None));
        let (thread, gpu) = costs.expected(Kind::Follows);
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

    /// A video that costs nearly nothing, and an overview over it with ten times that, again and again.
    #[test]
    fn a_motion_whose_frames_suddenly_cost_ten_times_as_much_loses_none() {
        let period = ms(1000. / 120.);
        let mut costs = Costs::new(period);
        let (mut last, mut late, mut now) = (at(0.), 0, at(0.));
        for turn in 0..50 {
            for n in 0..60 {
                let moves = n >= 30;
                let kind = if n == 30 { Kind::Starts } else { Kind::Follows };
                // A picture of the video comes at some moment between two refreshes.
                now = if moves { last } else { last + ms(9. + f64::from(turn * 7 % 5)) };
                let (thread, gpu) = costs.expected(kind);
                let pace = Pace::Variable { from: last + period, steps: Some(Steps { length: period / 2, hold: 3 }) };
                let motion = if kind == Kind::Starts { Motion::Starts } else { Motion::None };
                let margin = costs.margin();
                let job = Job { free: last, thread, gpu, needs: MARGIN, margin, motion, ..job(1, GPU, pace) };
                let plan = plan(now, &Busy::default(), &[job])[0];
                let (thread, gpu) = if moves { (ms(0.9), ms(3.5)) } else { (ms(0.2), ms(0.4)) };
                let drawn = plan.draw_at + thread + gpu;
                late += u32::from(drawn + MARGIN > plan.shown_at);
                costs.note(kind, thread, Some(gpu));
                costs.seen(true);
                last = plan.shown_at;
            }
        }
        assert!(now > at(0.) && late == 0, "{late} were late");
    }
}
