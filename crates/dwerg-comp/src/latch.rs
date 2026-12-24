//! When each output's next frame is begun. All outputs are planned together, because they share one thread and often one
//! GPU. Must never know a display or a clock: a backend describes the frames, and gets moments back.
//!
//! An output with a fixed rate has a deadline. A frame that is late there is seen a whole refresh later. A display with a
//! variable rate has none: it takes a frame at any moment once its shortest frame time has passed. So the fixed ones are
//! planned first, backwards from their deadlines, and the variable ones get what is left.

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_render::DeviceId;

use crate::backend::Schedule;

/// Kept free between the end of a frame's drawing and the moment the display takes it.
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
    },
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
    /// When there is a buffer to draw into: its last flip.
    pub free: Time,
    /// What the frame costs the compositor's thread, before the GPU gets it.
    pub thread: Duration,
    /// What it costs the GPU after that.
    pub gpu: Duration,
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
/// A frame that no deadline ahead can be kept for has no plan: its GPU is held up, and the backend asks again when that
/// has changed.
pub fn plan(now: Time, busy: &Busy, jobs: &[Job]) -> Vec<Schedule> {
    let now = nanoseconds(now);
    let mut taken = Taken::new(busy);
    let mut plans = BTreeMap::new();

    let mut deadlines: Vec<(i64, i64, &Job)> = Vec::new();
    let mut variable: Vec<(i64, &Job)> = Vec::new();
    for job in jobs {
        let free = now.max(nanoseconds(job.free));
        match job.pace {
            Pace::Fixed { next, period } => {
                let (next, period) = (nanoseconds(next), length(period).max(1));
                deadlines.extend((0..i64::from(AHEAD)).map(|n| {
                    let at = next + n * period;
                    (at, if n == 0 { free } else { free.max(at - period) }, job)
                }));
            }
            Pace::Variable { from } => variable.push((nanoseconds(from), job)),
        }
    }

    deadlines.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    for (deadline, earliest, job) in deadlines {
        let work = Work::of(job);
        let in_time = |at: &i64| at + work.all() <= deadline;
        let draw_at = taken
            .before(work, deadline - length(MARGIN) - work.all(), earliest)
            .or_else(|| Some(taken.after(work, earliest)).filter(in_time));
        // The nearest deadline comes last and is the answer, unless it is lost already: then the one behind it stands.
        if let Some(draw_at) = draw_at {
            taken.add(work, draw_at);
            plans.insert(job.output, (draw_at, deadline));
        }
    }

    variable.sort_by_key(|(from, _)| *from);
    for (from, job) in variable {
        let work = Work::of(job);
        let earliest = now.max(nanoseconds(job.free));
        let wanted = from - length(MARGIN) - work.all();
        let draw_at = taken.before(work, wanted, earliest).unwrap_or_else(|| taken.after(work, wanted.max(earliest)));
        taken.add(work, draw_at);
        plans.insert(job.output, (draw_at, from.max(draw_at + work.all() + length(MARGIN))));
    }

    plans
        .into_iter()
        .map(|(output, (draw_at, shown_at))| Schedule { output, draw_at: time(draw_at), shown_at: time(shown_at) })
        .collect()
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
        Job { output, device, pace, free: Time::ZERO, thread: ms(1.), gpu: ms(2.) }
    }

    fn fixed(next: f64) -> Pace {
        Pace::Fixed { next: at(next), period: ms(8.) }
    }

    fn variable(from: f64) -> Pace {
        Pace::Variable { from: at(from) }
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
}
