//! When to start each output's next frame, and a replay of measured frame costs on a timeline of its
//! own, so that the load of the host does not decide which deadline is missed. Times are milliseconds.
use std::collections::VecDeque;

use serde_json::{Value, json};

/// Kept free before every deadline.
pub const MARGIN: f64 = 1.;
/// Refresh periods of the two outputs, 120 and 144 Hz.
pub const PERIODS: [f64; 2] = [1000. / 120., 1000. / 144.];

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// One thread, each output planning as if it were alone.
    Separate,
    /// One thread, both outputs planned together.
    Joint,
    /// One thread, planned together, large shm uploads on a worker with a shared context.
    JointWorker,
    /// A thread per output, each planning as if it were alone.
    Threads,
    /// A thread per output, planned together for the GPU they share.
    ThreadsJoint,
}

impl Mode {
    pub const ALL: [(&str, Mode); 5] = [
        ("separate", Mode::Separate),
        ("joint", Mode::Joint),
        ("joint-worker", Mode::JointWorker),
        ("threads", Mode::Threads),
        ("threads-joint", Mode::ThreadsJoint),
    ];

    pub fn threaded(self) -> bool {
        matches!(self, Mode::Threads | Mode::ThreadsJoint)
    }

    fn joint(self) -> bool {
        !matches!(self, Mode::Separate | Mode::Threads)
    }
}

/// The slowest of the last frames: grows at once, shrinks when the slow frame leaves the window.
#[derive(Clone, Default)]
struct Slowest(VecDeque<f64>);

impl Slowest {
    fn push(&mut self, v: f64) {
        self.0.push_back(v);
        if self.0.len() > 32 {
            self.0.pop_front();
        }
    }
    fn get(&self) -> f64 {
        self.0.iter().copied().fold(0., f64::max)
    }
}

/// One output's next frame.
#[derive(Clone)]
pub struct Next {
    period: f64,
    /// The last flip, before which there is no free buffer.
    pub release: f64,
    pub target: f64,
    cpu: Slowest,
    gpu: Slowest,
    turnaround: Slowest,
}

impl Next {
    pub fn new(period: f64, at: f64) -> Self {
        Self {
            period,
            release: at,
            target: at + period,
            cpu: Default::default(),
            gpu: Default::default(),
            turnaround: Default::default(),
        }
    }

    /// Takes a finished frame's costs and returns how many refreshes it missed.
    pub fn done(&mut self, latch: f64, cpu: f64, gpu: f64, end: f64) -> u32 {
        self.cpu.push(cpu);
        self.gpu.push(gpu);
        self.turnaround.push(end - latch);
        let missed = ((end - self.target) / self.period).ceil().max(0.);
        self.release = self.target + missed * self.period;
        self.target = self.release + self.period;
        missed as u32
    }
}

/// When each output should start, latest first planned: every frame ends its drawing before its own
/// deadline and before the later frame needs the thread or the GPU.
pub fn plan(o: &[Next; 2], mode: Mode) -> [f64; 2] {
    if !mode.joint() {
        return [0, 1].map(|i| (o[i].target - MARGIN - o[i].turnaround.get()).max(o[i].release));
    }
    let mut jobs: Vec<(f64, usize)> =
        (0..2).flat_map(|i| (0..3).map(move |k| (i, k))).map(|(i, k)| (o[i].target + k as f64 * o[i].period, i)).collect();
    jobs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut gpu, mut cpu, mut latch) = (f64::MAX, [f64::MAX; 2], [0.; 2]);
    for (deadline, i) in jobs {
        gpu = gpu.min(deadline - MARGIN) - o[i].gpu.get();
        let thread = if mode.threaded() { i } else { 0 };
        cpu[thread] = cpu[thread].min(gpu) - o[i].cpu.get();
        latch[i] = cpu[thread];
    }
    [0, 1].map(|i| latch[i].max(o[i].release))
}

/// SplitMix64, so a replay gives the same answer every time.
struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick(&mut self, v: &[f64]) -> f64 {
        if v.is_empty() { 0. } else { v[(self.unit() * v.len() as f64) as usize] }
    }
}

/// Measured processor costs of one load.
#[derive(Default)]
pub struct Costs {
    /// Per output: a frame without its large uploads, and those uploads.
    pub frame: [Vec<f64>; 2],
    pub upload: [Vec<f64>; 2],
    /// What the main thread does besides frames, and how often a second.
    pub other: Vec<f64>,
    pub other_per_s: f64,
}

impl Costs {
    /// On a busy host the slowest frames are the host's: caches lost to others, a shared core.
    pub fn without_the_slowest(&self, share: f64) -> Costs {
        let cut = |v: &Vec<f64>| {
            let mut v = v.clone();
            v.sort_by(f64::total_cmp);
            v.truncate((v.len() as f64 * (1. - share)).ceil() as usize);
            v
        };
        Costs {
            frame: [cut(&self.frame[0]), cut(&self.frame[1])],
            upload: [cut(&self.upload[0]), cut(&self.upload[1])],
            other: cut(&self.other),
            other_per_s: self.other_per_s,
        }
    }
}

/// Replays `minutes` of both outputs drawing on every refresh. Each second starts at another phase.
pub fn replay(costs: &Costs, mode: Mode, gpu_ms: [f64; 2], cpu_scale: f64, minutes: u32) -> Value {
    let mut rng = Rng(7);
    let (mut frames, mut missed, mut lead) = ([0u32; 2], [0u32; 2], [0f64; 2]);
    for _ in 0..minutes * 6 {
        let mut o = [Next::new(PERIODS[0], 0.), Next::new(PERIODS[1], rng.unit() * PERIODS[1])];
        let (mut free, mut gpu_free) = ([0f64; 2], 0f64);
        let gap = |rng: &mut Rng| -(1. - rng.unit()).ln() * 1000. / costs.other_per_s;
        let mut other_at = gap(&mut rng);
        let cost = |rng: &mut Rng, i: usize| {
            let upload = if mode == Mode::JointWorker { 0. } else { rng.pick(&costs.upload[i]) };
            (rng.pick(&costs.frame[i]) + upload) * cpu_scale
        };
        let mut cpu = [cost(&mut rng, 0), cost(&mut rng, 1)];
        while o[0].target.min(o[1].target) < 10_000. {
            let latch = plan(&o, mode);
            let start = [0, 1].map(|i| latch[i].max(free[if mode.threaded() { i } else { 0 }]));
            let i = if mode.threaded() {
                (start[1] + cpu[1] < start[0] + cpu[0]) as usize
            } else {
                (start[1] < start[0]) as usize
            };
            // Requests are read as they come, so they delay a frame only when they come just before it.
            // With a thread per output they never do.
            if !mode.threaded() && other_at <= start[i] {
                free[0] = free[0].max(other_at) + rng.pick(&costs.other) * cpu_scale;
                other_at += gap(&mut rng);
                continue;
            }
            let end_cpu = start[i] + cpu[i];
            free[if mode.threaded() { i } else { 0 }] = end_cpu;
            let gpu = gpu_ms[i] * (0.8 + 0.4 * rng.unit());
            let end = end_cpu.max(gpu_free) + gpu;
            gpu_free = end;
            // The first second fills the estimates.
            let counted = o[i].target > 1000.;
            let target = o[i].target;
            let m = o[i].done(latch[i], cpu[i], gpu, end);
            if counted {
                frames[i] += 1;
                missed[i] += m;
                lead[i] += target - start[i];
            }
            cpu[i] = cost(&mut rng, i);
        }
    }
    let of = |v: [f64; 2]| v.map(|x| (x * 100.).round() / 100.);
    json!({
        "missed_per_10000": of([0, 1].map(|i| missed[i] as f64 / (frames[i] + missed[i]) as f64 * 1e4)),
        "latch_before_vblank_ms": of([0, 1].map(|i| lead[i] / frames[i] as f64)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn costs(frame: f64) -> Costs {
        Costs { frame: [vec![frame], vec![frame]], upload: [vec![0.], vec![0.]], other: vec![0.], other_per_s: 100. }
    }

    #[test]
    fn a_near_coincidence_moves_the_earlier_latch() {
        let mut o = [Next::new(8., 0.), Next::new(8., 0.5)];
        for (i, end) in [(0, 8.), (1, 8.5)] {
            o[i].done(0., 1., 2., end);
        }
        let [first, second] = plan(&o, Mode::Joint);
        // The later one: deadline 16.5, margin 1, 2 of GPU, 1 of processor time. The earlier one's GPU
        // work ends where the later one's starts.
        assert_eq!(second, 12.5);
        assert_eq!(first, 10.5);
    }

    #[test]
    fn joint_plans_meet_every_deadline_that_can_be_met() {
        for mode in [Mode::Joint, Mode::ThreadsJoint] {
            let r = replay(&costs(0.5), mode, [1.5, 1.5], 1., 1);
            assert_eq!(r["missed_per_10000"], json!([0., 0.]));
        }
    }

    #[test]
    fn too_much_work_is_missed_in_every_mode() {
        for (_, mode) in Mode::ALL {
            let r = replay(&costs(0.5), mode, [5., 5.], 1., 1);
            assert!(r["missed_per_10000"][0].as_f64().unwrap() + r["missed_per_10000"][1].as_f64().unwrap() > 1000.);
        }
    }
}
