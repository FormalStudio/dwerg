//! A backend without a display. It draws into memory with Mesa's software renderer, at the rate its outputs say.

use std::{collections::BTreeMap, fs::File, os::fd::OwnedFd, str::FromStr, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, DeviceId, Image, Offscreen, Renderer};
use dwerg_scene::Frame;
use smithay::{backend::drm::DrmDeviceFd, utils::DeviceFd, wayland::presentation::Refresh};

use super::{Backend, BackendError, Gpu, OutputInfo, Plane, Schedule, Submission, Submitted, Way};
use crate::{
    ClockKind,
    latch::{self, Busy, Job, Pace},
    output::Identity,
};

/// An output that is not there: `1920x1080@120`, with `*2` for a scale and `+notch=200x32` for a notch in the middle
/// of its upper edge, in device pixels. `+vrr` gives it a variable rate, up to the one it names. `+takes=0.5x2` says that a
/// frame costs the thread half a millisecond and the GPU two; nothing costs that here, but frames are planned as if it did.
/// `+fails=2x3` has drawing fail three times from its second frame on, as when memory runs out. `+passes=2` draws each frame
/// twice, the second time into a picture nobody sees, as a mistake in the renderer would. `+holds=2x3` goes on showing the frame before
/// its second one for three frames, as a display with a variable rate can.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadlessOutput {
    /// Width and height in device pixels.
    pub size: (i32, i32),
    /// Frames a second.
    pub refresh: i32,
    /// Its scale.
    pub scale: f64,
    /// Width and height of the notch.
    pub notch: Option<(i32, i32)>,
    /// Whether its rate is variable.
    pub vrr: bool,
    /// What a frame is taken to cost the thread and the GPU.
    pub takes: (Duration, Duration),
    /// The first frame that cannot be drawn, counted from 1, and how many cannot.
    pub fails: Option<(i32, i32)>,
    /// The first frame that it keeps an older one before, and how many it does so with.
    pub holds: Option<(i32, i32)>,
    /// How often a frame is drawn.
    pub passes: u32,
}

impl HeadlessOutput {
    /// Where the notch is, in device pixels.
    pub(super) fn notch_rect(&self) -> Option<Rect> {
        self.notch.map(|(w, h)| Rect::new(f64::from((self.size.0 - w) / 2), 0., f64::from(w), f64::from(h)))
    }
}

impl FromStr for HeadlessOutput {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("{text:?} is not like 1920x1080@120*2+notch=200x32+vrr+takes=0.5x2");
        let pair = |text: &str| {
            let (w, h) = text.split_once('x')?;
            Some((w.parse().ok().filter(|w| *w > 0)?, h.parse().ok().filter(|h| *h > 0)?))
        };
        let cost = |text: &str| {
            let (thread, gpu) = text.split_once('x')?;
            let ms = |text: &str| Duration::try_from_secs_f64(text.parse::<f64>().ok()? / 1000.).ok();
            Some((ms(thread)?, ms(gpu)?))
        };
        let mut parts = text.split('+');
        let rest = parts.next().unwrap_or_default();
        let (mut notch, mut vrr, mut takes, mut fails) = (None, false, (Duration::ZERO, Duration::ZERO), None);
        let (mut passes, mut holds) = (1, None);
        for part in parts {
            match part.split_once('=') {
                Some(("notch", size)) => notch = Some(pair(size).ok_or_else(wrong)?),
                Some(("fails", frames)) => fails = Some(pair(frames).ok_or_else(wrong)?),
                Some(("holds", frames)) => holds = Some(pair(frames).ok_or_else(wrong)?),
                Some(("passes", times)) => passes = times.parse().ok().filter(|n| *n > 0).ok_or_else(wrong)?,
                Some(("takes", costs)) => takes = cost(costs).ok_or_else(wrong)?,
                None if part == "vrr" => vrr = true,
                _ => return Err(wrong()),
            }
        }
        let (rest, scale) = rest.split_once('*').unwrap_or((rest, "1"));
        let (size, refresh) = rest.split_once('@').unwrap_or((rest, "60"));
        Ok(Self {
            size: pair(size).ok_or_else(wrong)?,
            refresh: refresh.parse().ok().filter(|r| (1..=1000).contains(r)).ok_or_else(wrong)?,
            scale: scale.parse().ok().filter(|s| (0.5..=8.).contains(s)).ok_or_else(wrong)?,
            notch,
            vrr,
            takes,
            fails,
            holds,
            passes,
        })
    }
}

struct Screen {
    info: OutputInfo,
    target: Offscreen,
    vrr: bool,
    takes: (Duration, Duration),
    /// The first frame that cannot be drawn, and how many cannot.
    fails: Option<(i32, i32)>,
    /// The first frame that it keeps an older one before, and how many it does so with.
    holds: Option<(i32, i32)>,
    /// How often a frame is drawn.
    passes: u32,
    /// The session was locked or it went on, and it was given no frame since.
    locks: bool,
    /// Frames it was given.
    given: i32,
    /// When its next frame begins, by the last plan.
    draw_at: Time,
    /// When its last frame is seen.
    shown_at: Time,
    on: bool,
}

impl Screen {
    /// From one frame to the next, at its highest rate.
    fn period(&self) -> Duration {
        Duration::from_nanos(1_000_000_000_000 / self.info.refresh.max(1) as u64)
    }

    /// The first refresh that is not before a moment.
    fn refresh_from(&self, at: Time) -> Time {
        let period = self.period().as_nanos();
        Time::from_start(Duration::from_nanos((at.since_start().as_nanos().div_ceil(period) * period) as u64))
    }

    /// Its next frame, or none for a variable rate that has not shown the last one yet.
    fn job(&self, now: Time) -> Option<Job> {
        let (thread, gpu) = self.takes;
        let pace = if self.vrr {
            Pace::Variable { from: self.shown_at + self.period(), step: None }
        } else {
            let next = self.refresh_from(now.max(self.shown_at) + latch::MARGIN + thread + gpu);
            Pace::Fixed { next, period: self.period() }
        };
        let (output, device, free, margin) = (self.info.id, self.info.device, self.shown_at, latch::MARGIN);
        let job = Job { output, device, pace, pending: None, free, thread, gpu, margin };
        (!self.vrr || self.shown_at <= now).then_some(job)
    }
}

/// Outputs in memory.
pub struct Headless {
    renderer: Renderer,
    screens: BTreeMap<OutputId, Screen>,
    /// The number of the last output.
    last: u32,
    clock: ClockKind,
    busy: Busy,
    gpus: Vec<Gpu>,
    plane: Option<Plane>,
    /// Whether an output that comes is on.
    lights_new: bool,
    /// Those that went on or off.
    powered: Vec<(OutputId, bool)>,
    /// Whether large pictures are read in a thread. Then a commit with one counts at no certain moment.
    pub apart: bool,
}

impl Headless {
    /// Mesa's software renderer.
    const DEVICE: DeviceId = DeviceId(0);

    /// Outputs named `HEADLESS-1` and so on.
    pub fn open(outputs: &[HeadlessOutput], clock: ClockKind) -> Result<Box<dyn Backend>, BackendError> {
        let mut headless = Self {
            renderer: Renderer::software()?,
            screens: BTreeMap::new(),
            last: 0,
            clock,
            busy: Busy::default(),
            gpus: Vec::new(),
            plane: None,
            lights_new: true,
            powered: Vec::new(),
            apart: false,
        };
        for output in outputs {
            headless.connect(output)?;
        }
        Ok(Box::new(headless))
    }

    /// Adds an output, before [`State::set_outputs`](crate::State::set_outputs).
    pub fn connect(&mut self, output: &HeadlessOutput) -> Result<(), BackendError> {
        self.last += 1;
        let number = self.last;
        let id = OutputId::new(number).ok_or_else(|| BackendError::Unavailable("too many outputs".into()))?;
        let name = format!("HEADLESS-{number}");
        let info = OutputInfo {
            id,
            device: Self::DEVICE,
            name: name.clone(),
            identity: Identity { model: format!("Headless {number}"), connector: name, ..Identity::default() },
            size: output.size,
            millimetres: (0, 0),
            scale: output.scale,
            refresh: output.refresh * 1000,
            builtin: output.notch.is_some(),
            notch: output.notch_rect(),
        };
        let target = self.renderer.offscreen(output.size)?;
        let (draw_at, shown_at) = (Time::ZERO, Time::ZERO);
        let HeadlessOutput { vrr, takes, fails, holds, passes, .. } = *output;
        let screen = Screen {
            info,
            target,
            vrr,
            takes,
            fails,
            holds,
            passes,
            locks: false,
            given: 0,
            draw_at,
            shown_at,
            on: true,
        };
        self.screens.insert(id, screen);
        self.power(id, self.lights_new);
        Ok(())
    }

    /// Takes an output away, before [`State::set_outputs`](crate::State::set_outputs).
    pub fn disconnect(&mut self, output: OutputId) {
        self.screens.remove(&output);
    }

    fn screen(&mut self, output: OutputId) -> Result<(&mut Renderer, &mut Screen), BackendError> {
        let screen = self.screens.get_mut(&output).ok_or(BackendError::NoOutput(output))?;
        Ok((&mut self.renderer, screen))
    }
}

impl Headless {
    /// Tells of GPUs that are not there, and of a plane on every output. The outputs hang on the first one.
    pub fn pretend(&mut self, gpus: Vec<Gpu>, plane: Option<Plane>) {
        (self.gpus, self.plane) = (gpus, plane);
    }
}

impl Backend for Headless {
    fn uploads_apart(&self) -> bool {
        self.apart
    }

    fn gpus(&self) -> Vec<Gpu> {
        self.gpus.clone()
    }

    fn plane(&self, _: OutputId) -> Option<Plane> {
        self.plane.clone()
    }

    fn outputs(&self) -> Vec<OutputInfo> {
        self.screens.values().map(|screen| screen.info.clone()).collect()
    }

    fn devices(&self) -> Vec<DeviceId> {
        vec![Self::DEVICE]
    }

    fn renderer(&mut self, device: DeviceId) -> Option<&mut Renderer> {
        (device == Self::DEVICE).then_some(&mut self.renderer)
    }

    /// Nothing is drawn on it, but only the kernel's driver of a GPU has sync points.
    fn sync_device(&self) -> Option<DrmDeviceFd> {
        // The kernel numbers render nodes from 128 on, and has 64 of them at most.
        let open = |number| File::options().read(true).write(true).open(format!("/dev/dri/renderD{number}"));
        let node = (128..192).find_map(|number| open(number).ok())?;
        Some(DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(node))))
    }

    fn plan(&mut self, wanted: &[OutputId], now: Time) -> Vec<Schedule> {
        let screens = || wanted.iter().filter_map(|output| self.screens.get(output)).filter(|screen| screen.on);
        let mut plans = match self.clock {
            ClockKind::Virtual => {
                latch::plan(now, &self.busy, &screens().filter_map(|screen| screen.job(now)).collect::<Vec<_>>())
            }
            // The time drawing takes here is not known, so a frame is begun as soon as it can be.
            ClockKind::Real => screens()
                .map(|screen| {
                    let next = now.max(screen.shown_at + screen.period());
                    let shown_at = if screen.vrr { next } else { screen.refresh_from(next) };
                    Schedule { output: screen.info.id, draw_at: now, shown_at }
                })
                .collect(),
        };
        plans.retain(|plan| self.screens.get(&plan.output).is_some_and(|screen| screen.shown_at <= now));
        for plan in &plans {
            if let Some(screen) = self.screens.get_mut(&plan.output) {
                screen.draw_at = plan.draw_at;
            }
        }
        plans
    }

    fn submit(&mut self, frame: &Frame) -> Result<Submitted, BackendError> {
        let (renderer, screen) = self.screen(frame.output)?;
        screen.given += 1;
        if screen.fails.is_some_and(|(first, times)| (first..first + times).contains(&screen.given)) {
            return Err(BackendError::Unavailable("this frame was to fail".into()));
        }
        if screen.holds.is_some_and(|(first, times)| (first..first + times).contains(&screen.given)) {
            let (submission, way) = (Submission::Unchanged, Way::without_planes(frame));
            return Ok(Submitted { submission, counters: Counters::default(), way });
        }
        // From the renderer's own count, which has every pass and not only those that `draw` knows of.
        let before = renderer.counters();
        let drawn = renderer.draw(frame, &mut screen.target)?;
        if !drawn.damage.is_empty() {
            for _ in 1..screen.passes {
                let mut unseen = renderer.offscreen(screen.info.size)?;
                renderer.draw(frame, &mut unseen)?;
            }
        }
        let counters = renderer.counters() - before;
        screen.shown_at = frame.time;
        let first = std::mem::take(&mut screen.locks);
        let thread = screen.draw_at + screen.takes.0;
        let (device, gpu) = (screen.info.device, thread + screen.takes.1);
        self.busy.thread = thread;
        self.busy.devices.insert(device, gpu);
        let submission = if drawn.damage.is_empty() && !first { Submission::Unchanged } else { Submission::Timed };
        Ok(Submitted { submission, counters, way: Way::without_planes(frame) })
    }

    fn lock(&mut self) {
        self.screens.values_mut().for_each(|screen| screen.locks = true);
    }

    fn power(&mut self, output: OutputId, on: bool) {
        if let Some(screen) = self.screens.get_mut(&output)
            && std::mem::replace(&mut screen.on, on) != on
        {
            // As on a real pipe, the first picture is a new one whatever is in it.
            screen.locks |= on;
            self.powered.push((output, on));
        }
    }

    fn power_new(&mut self, on: bool) {
        self.lights_new = on;
    }

    fn shows(&self, output: OutputId) -> bool {
        self.screens.get(&output).is_some_and(|screen| screen.on)
    }

    fn take_powered(&mut self) -> Vec<(OutputId, bool)> {
        std::mem::take(&mut self.powered)
    }

    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError> {
        let (renderer, screen) = self.screen(output)?;
        Ok(renderer.read(&mut screen.target)?)
    }

    fn refresh(&self, output: OutputId) -> Refresh {
        self.screens.get(&output).map_or(Refresh::Unknown, |screen| {
            if screen.vrr { Refresh::variable(screen.period()) } else { Refresh::fixed(screen.period()) }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_read_from_text() {
        let output: HeadlessOutput = "3024x1964@120*2+notch=400x64".parse().unwrap();
        let takes = (Duration::ZERO, Duration::ZERO);
        let notch = Some((400, 64));
        let (size, vrr, fails, holds, passes) = ((3024, 1964), false, None, None, 1);
        let expected = HeadlessOutput { size, refresh: 120, scale: 2., notch, vrr, takes, fails, holds, passes };
        assert_eq!(output, expected);
        let output: HeadlessOutput = "640x480@120+vrr+takes=0.5x2".parse().unwrap();
        assert_eq!((output.vrr, output.takes), (true, (Duration::from_micros(500), Duration::from_millis(2))));
        assert_eq!("800x600".parse::<HeadlessOutput>().unwrap().refresh, 60);
        assert_eq!("640x480+fails=2x3".parse::<HeadlessOutput>().unwrap().fails, Some((2, 3)));
        assert_eq!("640x480+passes=2".parse::<HeadlessOutput>().unwrap().passes, 2);
        for wrong in
            ["", "800", "0x600", "800x600@0", "800x600*0", "800x600+notch=1", "800x600+vr", "800x600+takes=-1x2"]
        {
            assert!(wrong.parse::<HeadlessOutput>().is_err(), "{wrong}");
        }
    }
}
