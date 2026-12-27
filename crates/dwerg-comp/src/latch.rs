//! When each output's next frame is begun. All outputs are planned together, because they share one thread and often one
//! GPU. Must never know a display or a clock: a backend describes the frames, and gets moments back.
//!
//! An output with a fixed rate has a deadline. A frame that is late there is seen a whole refresh later. A display with a
//! variable rate has none: it takes a frame at any moment once its shortest frame time has passed. So the fixed ones are
//! planned first, backwards from their deadlines, and the variable ones get what is left. One that would wait too long for
//! that goes first instead.
//!
//! What a frame costs is not known before it is drawn. [`Costs`] expects the slowest of the last ones.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_render::DeviceId;

#[cfg(doc)]
use crate::backend::Begins;
use crate::backend::Schedule;

/// Kept free between the end of a frame's drawing and the moment the display takes it, at least.
pub const MARGIN: Duration = Duration::from_millis(1);

/// How many deadlines of an output with a fixed rate the others have to leave room for.
const AHEAD: u32 = 3;

/// How long a frame of a variable display waits for room between those of the fixed ones. While one of those moves there is a
/// new frame of it each time, so without an end the variable display would stand still for as long as that lasts.
const PATIENCE: Duration = Duration::from_millis(8);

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Steps {
    /// From one to the next.
    pub length: Duration,
    /// Those that the display does not take or that are not wanted, counted from its last frame: bit 5 for the fifth.
    pub refused: u128,
}

impl Steps {
    /// These, but only whole refreshes, as if the rate was fixed. After one that the display does not take, the step behind it.
    pub fn whole(self) -> Self {
        const HALVES: u128 = u128::MAX / 3 * 2;
        Self { refused: self.refused | HALVES & !(self.refused << 1), ..self }
    }

    /// Whether the display takes a frame this many steps after the last one. Two are the least.
    pub fn takes(self, step: i64) -> bool {
        !(0..128).contains(&step) || self.refused >> step & 1 == 0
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
    /// Since when there is something new to show.
    pub since: Time,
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
    /// What the frame costs both together as a rule. `thread` and `gpu` are for the slowest one, so that it is begun early
    /// enough. With them it would also be given up on a refresh that it meets nearly always.
    pub usual: Duration,
    /// It is begun as soon as a variable display has a buffer for it, since it shows the same then and
    /// [no hand waits](Begins::AtOnce). What is left before the display takes it is there for the kernel, which can leave a
    /// thread waiting for 3 ms behind another program's, its own that drive the display too. A fixed display is not known to
    /// need that, and there a client that draws after its callback would come a refresh later.
    pub at_once: bool,
    /// It is planned into what the others leave, and never moves one of them. For a display that was just lit: with room for
    /// its frames, those of a display that stays would begin earlier and show older input.
    pub gives_way: bool,
}

/// How long before it is seen a frame is done that [nobody waits for](Begins::Ahead), as a share of the shortest frame time
/// of its display. A program that did nothing but flip on the panel of an M4 laptop lost 33 of 2,392 frames with a busy
/// processor when it handed them over 2.2 ms before, and 1 of 2,400 with 5 ms. From 5.8 ms on, that panel shows its last
/// picture again first.
pub fn ahead(period: Duration) -> Duration {
    period * 3 / 5
}

/// The frames [`Costs`] looks back at.
const REMEMBERED: usize = 32;

/// How much of what [`Costs`] adds to the margin after a frame that came late goes with each one that does not.
const FORGIVEN: u32 = 64;

/// What a frame is, as far as that says what it costs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// The first one of the overview. It has passes that the last one had not, like the blur behind it.
    Opens,
    /// The first one of any other motion.
    Starts,
    /// The first one after a rest. Its GPU has to wake up and can take five times as long.
    Rested,
    /// Any other.
    #[default]
    Follows,
}

/// What a frame is expected to cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    /// The thread, by the slowest of the last ones.
    pub thread: Duration,
    /// The GPU, by the slowest of the last ones.
    pub gpu: Duration,
    /// Both together, by the one in the middle.
    pub usual: Duration,
}

/// What the frames of an output cost, learned from the last ones.
///
/// Each [`Kind`] has a record of its own. With one for all, every frame of a motion would begin as early as its first one,
/// and a menu that opens would be expected to cost what the overview did.
#[derive(Clone, Debug)]
pub struct Costs {
    frames: [VecDeque<(Duration, Duration)>; 4],
    extra: Duration,
    most: Duration,
}

impl Costs {
    /// Of an output with this time from one refresh to the next.
    pub fn new(period: Duration) -> Self {
        let frames = std::array::from_fn(|_| VecDeque::with_capacity(REMEMBERED));
        Self { frames, extra: Duration::ZERO, most: period / 2 }
    }

    /// What the next frame costs. Before the first one it is a guess, and a low one: with a whole refresh for it, a new output
    /// would drive the others' frames from theirs.
    pub fn expected(&self, kind: Kind) -> Cost {
        let known = |kind: Kind| {
            let frames = &self.frames[kind as usize];
            let thread = frames.iter().map(|(thread, _)| *thread).max()?;
            let gpu = frames.iter().map(|(_, gpu)| *gpu).max()?;
            let mut all: Vec<_> = frames.iter().map(|(thread, gpu)| *thread + *gpu).collect();
            all.sort_unstable();
            Some(Cost { thread, gpu, usual: all[all.len() / 2] })
        };
        let (thread, gpu) = (self.most / 4, self.most / 2);
        let guess = Cost { thread, gpu, usual: thread + gpu };
        let cost = match kind {
            Kind::Opens | Kind::Starts => known(kind).unwrap_or_else(|| {
                let other = self.expected(Kind::Follows);
                Cost { thread: other.thread.max(thread), gpu: other.gpu.max(self.most), ..other }
            }),
            Kind::Rested => known(kind).or_else(|| known(Kind::Follows)).unwrap_or(guess),
            Kind::Follows => known(kind).or_else(|| known(Kind::Rested)).unwrap_or(guess),
        };
        // More than a refresh is late in any case, and room for it would be taken from the others for nothing.
        let (thread, gpu) = (cost.thread.min(self.most), cost.gpu.min(self.most));
        Cost { thread, gpu, usual: cost.usual.min(thread + gpu) }
    }

    /// Notes what a frame cost. One for which the GPU drew nothing, since only the pointer has moved or a game's own buffer is
    /// shown, says nothing of the next one that is drawn, and is not noted.
    pub fn note(&mut self, kind: Kind, thread: Duration, gpu: Option<Duration>) {
        let Some(gpu) = gpu else { return };
        if matches!(kind, Kind::Opens | Kind::Starts) {
            // The second one of a motion is like it.
            self.note(Kind::Follows, thread, Some(gpu));
        }
        let frames = &mut self.frames[kind as usize];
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
/// there is no room before it either, it is drawn and shown later. It moves a frame of a fixed display only when it would have
/// to wait longer than [`PATIENCE`].
///
/// A frame that costs more than a whole refresh gets the first deadline that it could meet alone, however far that is.
/// What it costs is only learned again by drawing it, so without a plan its output would stand still for good.
///
/// One whose last frame is [`Pending`] has no plan.
pub fn plan(now: Time, busy: &Busy, jobs: &[Job]) -> Vec<Schedule> {
    let now = nanoseconds(now);
    let jobs: Vec<_> = jobs.iter().filter(|job| job.pending != Some(Pending::Drawing)).collect();
    let (last, first): (Vec<_>, Vec<_>) = jobs.iter().partition(|job| job.gives_way);
    let (mut taken, mut plans) = (Taken::new(busy), BTreeMap::new());
    for jobs in [first, last] {
        let (more, those) = together(now, taken, &jobs);
        taken = more;
        plans.extend(those);
    }

    plans.retain(|output, _| !jobs.iter().any(|job| job.output == *output && job.pending.is_some()));
    plans
        .into_iter()
        .map(|(output, (draw_at, shown_at))| Schedule { output, draw_at: time(draw_at), shown_at: time(shown_at) })
        .collect()
}

/// Plans frames of which none gives way to another, into what is left.
fn together(now: i64, left: Taken, jobs: &[&Job]) -> (Taken, Plans) {
    let mut first = Vec::new();
    loop {
        match around(now, &left, jobs, &first) {
            Ok(planned) => return planned,
            Err(starves) => first.push(starves),
        }
    }
}

/// Plans these frames around those of the variable displays that go first, or says which one has to be among them as well.
fn around(now: i64, left: &Taken, jobs: &[&Job], first: &[OutputId]) -> Result<(Taken, Plans), OutputId> {
    let mut variable: Vec<(i64, Option<Steps>, &Job)> = Vec::new();
    for job in jobs {
        if let Pace::Variable { from, steps } = job.pace {
            variable.push((nanoseconds(from), steps.filter(|steps| !steps.length.is_zero()), job));
        }
    }
    variable.sort_by_key(|(from, ..)| *from);
    let latest = |job: &Job, work: Work, shown_at: i64| shown_at - length(job.margin) - work.all();
    let wants = |from: i64, job: &Job| {
        let earliest = now.max(nanoseconds(job.free));
        (if job.at_once { earliest } else { latest(job, Work::of(job), from) }, earliest)
    };
    let waits_until = |from: i64, job: &Job| from.max(nanoseconds(job.since)) + length(PATIENCE);

    let (mut left, mut begin) = (left.clone(), BTreeMap::new());
    for (from, _, job) in variable.iter().filter(|(.., job)| first.contains(&job.output)) {
        let (wanted, earliest) = wants(*from, job);
        // Not before its time is up, so that it stays there in the next plan.
        let draw_at = left.after(Work::of(job), waits_until(*from, job).max(wanted).max(earliest));
        left.add(Work::of(job), draw_at);
        begin.insert(job.output, draw_at);
    }

    // Two frames that are due at almost the same moment have room for both margins or for one after the other. A smaller
    // margin may lose a frame, and no room does.
    let (mut taken, mut plans, mut all) = fixed(now, &left, jobs, 2);
    for halves in [1, 0] {
        if !all {
            (taken, plans, all) = fixed(now, &left, jobs, halves);
        }
    }

    for (from, steps, job) in variable {
        let (wanted, earliest) = wants(from, job);
        let goes_first = begin.get(&job.output).copied();
        let place = |work: Work| {
            let draw_at = taken.before(work, wanted, earliest);
            (draw_at.unwrap_or_else(|| taken.after(work, wanted.max(earliest))), work)
        };
        let too_late = |draw_at: i64| draw_at > waits_until(from, job).max(wanted).max(earliest);
        let (mut draw_at, work) = goes_first.map_or_else(
            || {
                let slowest = place(Work::of(job));
                if too_late(slowest.0) { place(Work::usual(job)) } else { slowest }
            },
            |draw_at| (draw_at, Work::of(job)),
        );
        if goes_first.is_none() && too_late(draw_at) {
            return Err(job.output);
        }
        let mut shown_at = from.max(draw_at + length(job.usual) + length(job.needs));
        if let Some(steps) = steps {
            let step = length(steps.length);
            let mut after = (shown_at - from + step - 1) / step;
            // The first one it can take is two after the last frame.
            while !steps.takes(after + 2) {
                after += 1;
            }
            shown_at = from + after * step;
            if !job.at_once && goes_first.is_none() {
                draw_at = taken.before(work, latest(job, work, shown_at), draw_at).unwrap_or(draw_at);
            }
        }
        if goes_first.is_none() {
            taken.add(work, draw_at);
        }
        plans.insert(job.output, (draw_at, shown_at));
    }
    Ok((taken, plans))
}

/// When the frame of each output is begun and seen.
type Plans = BTreeMap<OutputId, (i64, i64)>;

/// What is given away, when the frames are begun and seen, and whether each has the first deadline it could meet alone.
type Fixed = (Taken, Plans, bool);

/// Plans the outputs with a fixed rate, with this many halves of their margins.
fn fixed(now: i64, left: &Taken, jobs: &[&Job], halves: i64) -> Fixed {
    let (mut taken, mut plans, mut all) = (left.clone(), BTreeMap::new(), true);
    let mut deadlines: Vec<(i64, i64, bool, &Job)> = Vec::new();
    for job in jobs {
        let Pace::Fixed { next, period } = job.pace else { continue };
        let (work, next, period) = (Work::of(job), nanoseconds(next), length(period).max(1));
        let free = now.max(nanoseconds(job.free));
        let ready = taken.after(work, free) + length(job.usual);
        let first = next + ((ready - next).max(0) + period - 1) / period * period;
        deadlines.push((first, free, true, job));
        deadlines.extend((1..i64::from(AHEAD)).map(|n| {
            let at = first + n * period;
            (at, free.max(at - period), false, *job)
        }));
    }

    deadlines.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    for (deadline, earliest, first, job) in deadlines {
        // This one can be the first of a motion. Those after it cost less, and must not take its room.
        let work = if first { Work::of(job) } else { Work::usual(job) };
        let in_time = |at: &i64| at + length(job.usual) <= deadline;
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

    fn usual(job: &Job) -> Self {
        let thread = job.thread.min(job.usual);
        Self { device: job.device, thread: length(thread), gpu: length(job.usual - thread) }
    }

    fn all(self) -> i64 {
        self.thread + self.gpu
    }
}

/// What is given away of the thread and of each GPU, as starts and ends.
#[derive(Clone, Default)]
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
            since: Time::ZERO,
            pending: None,
            free: Time::ZERO,
            thread: ms(1.),
            gpu: ms(2.),
            needs: MARGIN,
            margin: MARGIN,
            usual: ms(3.),
            at_once: false,
            gives_way: false,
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
        let steps = |from| {
            job(1, GPU, Pace::Variable { from: at(from), steps: Some(Steps { length: ms(4.), refused: 1 << 6 }) })
        };
        assert_eq!(planned(8., &Busy::default(), &[steps(16.)]), [(12., 16.)]);
        assert_eq!(planned(17., &Busy::default(), &[steps(16.)]), [(20., 24.)]);
        assert_eq!(planned(20.5, &Busy::default(), &[steps(16.)]), [(24., 28.)]);
        // Its last flip was at 8, and it does not take the sixth step after it.
        assert_eq!(planned(21.5, &Busy::default(), &[steps(16.)]), [(24., 28.)]);
        assert_eq!(planned(24.5, &Busy::default(), &[steps(16.)]), [(32., 36.)]);
    }

    #[test]
    fn a_variable_display_can_be_held_to_whole_refreshes() {
        let whole = |refused| Some(Steps { length: ms(4.), refused }.whole());
        let shown =
            |now, steps| planned(now, &Busy::default(), &[job(1, GPU, Pace::Variable { from: at(16.), steps })])[0].1;
        assert_eq!([8., 17., 20.5, 24.5].map(|now| shown(now, whole(0))), [16., 24., 32., 32.]);
        // The one it refuses is the fourth after its last flip, at 24. Then the half one behind it does.
        assert_eq!([8., 17., 24.5].map(|now| shown(now, whole(1 << 4))), [16., 28., 32.]);
    }

    #[test]
    fn a_motion_leaves_the_time_it_has_behind_its_frames_and_comes_no_later_for_it() {
        let after_a_stall = |at_once, pace| Job { at_once, margin: ms(6.), free: at(8.), ..job(1, GPU, pace) };
        assert_eq!(planned(8., &Busy::default(), &[after_a_stall(true, variable(16.))]), [(8., 16.)]);
        let calm = Job { margin: ms(2.), ..after_a_stall(false, variable(16.)) };
        assert_eq!(planned(8., &Busy::default(), &[calm]), [(11., 16.)]);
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
    fn a_display_that_was_just_lit_moves_no_frame_of_another() {
        for stays in [fixed(16.), variable(16.)] {
            let stays = job(1, GPU, stays);
            let alone = planned(8., &Busy::default(), &[stays])[0];
            assert_eq!(alone, (12., 16.));
            for new in [15., 16., 16.5, 17., 20.] {
                let new = Job { gpu: ms(4.), usual: ms(5.), ..job(2, GPU, fixed(new)) };
                let with = |gives_way| planned(8., &Busy::default(), &[stays, Job { gives_way, ..new }]);
                assert_eq!(with(true)[0], alone);
                assert_eq!(with(true).len(), 2, "and it has a plan of its own");
            }
            let new = Job { gpu: ms(4.), usual: ms(5.), ..job(2, GPU, fixed(16.5)) };
            assert!(planned(8., &Busy::default(), &[stays, new])[0].0 < 12., "as any other would");
        }
    }

    #[test]
    fn a_frame_waits_for_the_gpu_and_says_when_it_is_late() {
        let busy = Busy { thread: at(8.), devices: [(GPU, at(20.))].into() };
        assert_eq!(planned(8., &busy, &[job(1, GPU, fixed(16.))]), [(20., 24.)]);
        assert_eq!(planned(8., &busy, &[job(1, OTHER, fixed(16.))]), [(12., 16.)]);
    }

    #[test]
    fn a_frame_that_never_ends_on_one_gpu_costs_the_displays_of_the_other_nothing() {
        for step in 0..1000 {
            let now = 8. * f64::from(step);
            // Each time it is said to be done a little later, for nobody knows better.
            let busy = Busy { thread: at(now), devices: [(OTHER, at(now + 7.9))].into() };
            let hangs = Job { pending: Some(Pending::Drawing), ..job(2, OTHER, fixed(now + 8.5)) };
            let waits = job(3, OTHER, fixed(now + 8.2));
            let stays = job(1, GPU, fixed(now + 8.));
            let alone = plan(at(now), &Busy { thread: at(now), ..Busy::default() }, &[stays]);
            let beside = plan(at(now), &busy, &[stays, hangs, waits]);
            assert_eq!(beside.iter().find(|plan| plan.output == stays.output), alone.first(), "at {now} ms");
        }
    }

    #[test]
    fn margins_give_way_before_a_frame_is_lost() {
        let jobs = [job(1, GPU, fixed(16.)), Job { gpu: ms(3.), ..job(2, GPU, fixed(16.5)) }];
        assert_eq!(planned(9.5, &Busy::default(), &jobs), [(9.5, 16.), (11.5, 16.5)]);
        assert_eq!(planned(10.4, &Busy::default(), &jobs), [(10.5, 16.), (12.5, 16.5)]);
    }

    #[test]
    fn a_frame_that_costs_more_than_a_refresh_is_still_drawn() {
        let slow = Job { thread: ms(12.), usual: ms(14.), ..job(1, GPU, fixed(16.)) };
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

    /// Both move, and what a frame of the panel costs has no room between those of the monitor.
    #[test]
    fn a_variable_display_goes_first_when_it_waited_for_long_enough() {
        for (gpu, most) in [(ms(2.5), 9.), (ms(4.), 26.)] {
            let (panel, monitor) = (ms(1000. / 120.), ms(1000. / 144.));
            let (mut now, mut busy) = (at(100.), Busy::default());
            let mut last = [now; 2];
            let mut seen: [Vec<Time>; 2] = Default::default();
            while now < at(1100.) {
                let shared =
                    |output| Job { thread: ms(0.5), gpu: ms(4.), at_once: true, ..job(output, GPU, fixed(0.)) };
                let refresh = (now.max(last[1]) - at(100.)).as_nanos() / monitor.as_nanos() + 1;
                let next = at(100.) + monitor * refresh as u32;
                let jobs = [
                    Job {
                        pace: Pace::Variable { from: last[0] + panel, steps: None },
                        since: last[0],
                        free: last[0],
                        usual: ms(0.5) + gpu,
                        ..shared(1)
                    },
                    Job {
                        pace: Pace::Fixed { next, period: monitor },
                        free: last[1],
                        gpu: ms(3.),
                        usual: ms(3.5),
                        ..shared(2)
                    },
                ];
                let plans = plan(now, &busy, &jobs);
                let next = plans.iter().min_by_key(|plan| plan.draw_at).unwrap();
                let i = usize::from(next.output == jobs[1].output);
                (now, last[i]) = (next.draw_at, next.shown_at);
                let thread = now + ms(0.5);
                busy = Busy { thread, devices: [(GPU, thread + [gpu, ms(3.)][i])].into() };
                seen[i].push(next.shown_at);
            }
            let longest = |of: &[Time]| of.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap();
            assert!(longest(&seen[0]) < ms(most), "{gpu:?}, the panel: {:?} {}", longest(&seen[0]), seen[0].len());
            assert!(longest(&seen[1]) < ms(14.), "{gpu:?}, the monitor: {:?} {}", longest(&seen[1]), seen[1].len());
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
        let expected = |costs: &Costs, kind| {
            let Cost { thread, gpu, usual } = costs.expected(kind);
            (thread, gpu, usual)
        };
        assert_eq!(expected(&costs, Kind::Follows), (ms(1.), ms(2.), ms(3.)));
        costs.note(Kind::Rested, ms(2.), Some(ms(3.)));
        (0..=REMEMBERED).for_each(|n| costs.note(Kind::Follows, ms(0.5), Some(ms(if n == 0 { 7. } else { 1. }))));
        assert_eq!(expected(&costs, Kind::Rested), (ms(2.), ms(3.), ms(5.)));
        assert_eq!(expected(&costs, Kind::Follows), (ms(0.5), ms(1.), ms(1.5)), "the slow one is too long ago");
        costs.note(Kind::Follows, ms(20.), Some(ms(1.)));
        assert_eq!(expected(&costs, Kind::Follows), (ms(4.), ms(1.), ms(1.5)), "one that is late in any case");
    }

    /// A menu is drawn after the pointer alone has moved for a while.
    #[test]
    fn frames_that_drew_nothing_do_not_hide_what_one_costs_that_does() {
        let mut costs = Costs::new(ms(16.));
        costs.note(Kind::Follows, ms(1.), Some(ms(5.)));
        (0..100).for_each(|_| costs.note(Kind::Follows, ms(0.2), None));
        let Cost { thread, gpu, usual } = costs.expected(Kind::Follows);
        let menu =
            Job { pace: Pace::Fixed { next: at(16.), period: ms(16.) }, thread, gpu, usual, ..job(1, GPU, fixed(16.)) };
        assert_eq!(planned(0., &Busy::default(), &[menu]), [(9., 16.)]);
    }

    #[test]
    fn a_frame_that_nobody_waits_for_is_begun_earlier_and_seen_no_later() {
        let steps = Some(Steps { length: ms(4.), refused: 0 });
        for steps in [None, steps] {
            let next = |now: f64, margin: f64| {
                let pace = Pace::Variable { from: at(16.), steps };
                planned(now, &Busy::default(), &[Job { margin: ms(margin), free: at(8.), ..job(1, GPU, pace) }])[0]
            };
            assert_eq!(next(8., 1.), (12., 16.));
            assert_eq!(next(8., 4.), (9., 16.));
            assert_eq!(next(11., 4.), (11., 16.), "there is less room, and it is still seen then");
        }
    }

    /// Popups that come at any moment before a refresh of a fixed display, after one overview that cost ten times as much.
    #[test]
    fn a_popup_is_given_up_on_no_refresh_that_it_usually_meets() {
        let period = ms(1000. / 60.);
        let lost = |costs: &Costs| {
            let Cost { thread, gpu, usual } = costs.expected(Kind::Starts);
            let later = |before: u32| {
                let now = at(100. - f64::from(before) / 10.);
                let popup = Job { thread, gpu, usual, ..job(1, GPU, Pace::Fixed { next: at(100.), period }) };
                plan(now, &Busy::default(), &[popup])[0].shown_at > at(100.)
            };
            (0..166_u32).filter(|before| later(*before)).count()
        };
        let mut costs = Costs::new(period);
        (0..REMEMBERED).for_each(|_| costs.note(Kind::Follows, ms(0.2), Some(ms(0.5))));
        assert_eq!(lost(&costs), 7, "no motion was seen yet");
        costs.note(Kind::Opens, ms(1.), Some(ms(6.)));
        assert_eq!(lost(&costs), 7, "one overview was");
        costs.note(Kind::Starts, ms(0.2), Some(ms(0.6)));
        assert_eq!(lost(&costs), 8, "and a popup");
        assert_eq!(costs.expected(Kind::Opens).gpu, ms(6.));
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
                let Cost { thread, gpu, usual } = costs.expected(kind);
                let pace =
                    Pace::Variable { from: last + period, steps: Some(Steps { length: period / 2, refused: 0 }) };
                let (margin, at_once) = (costs.margin(), kind == Kind::Starts);
                let job = Job { free: last, thread, gpu, usual, margin, at_once, ..job(1, GPU, pace) };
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
