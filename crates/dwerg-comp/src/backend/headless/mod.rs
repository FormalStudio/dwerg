//! A backend without a display. It draws into memory with Mesa's software renderer, at the rate its outputs say.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs::File,
    os::fd::OwnedFd,
    str::FromStr,
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, DeviceId, Image, Offscreen, Renderer};
use dwerg_scene::Frame;
use dwerg_settings::{Display, Use, Vary, of_monitors};
use smithay::{
    backend::{
        allocator::{
            Format, Modifier,
            dmabuf::{Dmabuf, DmabufFlags},
        },
        drm::DrmDeviceFd,
    },
    reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    utils::{DeviceFd, Transform},
    wayland::presentation::Refresh,
};

use super::{
    Backend, BackendError, Begins, Gpu, Offer, OfferedMode, OutputInfo, Plane, Schedule, Submission, Submitted, Wanted,
    Way, transform,
};
use crate::{
    ClockKind, Presented,
    latch::{self, Busy, Job, Pace, Steps},
    output::{Identity, NotTried},
    surface::Buffers,
};

/// An output that is not there: `1920x1080@120`, with `*2` for a scale and `+notch=200x32` for a notch in the middle
/// of its upper edge, in device pixels. `+vrr` gives it a variable rate, up to the one it names, and `+vrr+steps` one
/// that takes a frame only at steps of half its shortest frame time. `+late=60` has its 60th frame seen a step later than
/// planned, or a refresh without steps, as when the kernel lets a thread wait. `+hangs=60` has the GPU take 30 ms longer for
/// that one. `+takes=0.5x2` says that a frame costs the thread half a millisecond and the GPU two; nothing costs that here, but frames are planned as if it did.
/// `+fails=2x3` has drawing fail three times from its second frame on, as when memory runs out. `+passes=2` draws each frame
/// twice, the second time into a picture nobody sees, as a mistake in the renderer would. `+holds=2x3` goes on showing the frame before
/// its second one for three frames, as a display with a variable rate can. `+stays` has it stay on when it is to be switched off.
/// `+gpu=1` hangs it on a second GPU, which is another context of the same software renderer and shares nothing with the first.
/// `+refuses=800x600` has its driver say no to this size when it is asked, and `+drops=800x600` only when it is set.
///
/// With `+twin` its monitor and connector say the same as those of every other one that has it.
///
/// Its monitor lists what it begins with and [`OTHER_SIZES`].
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
    /// Simulate a primary and an overlay plane for fullscreen games.
    pub planes: bool,
    /// Whether it then takes frames only at steps.
    pub steps: bool,
    /// The frame that is seen too late, counted from 1.
    pub late: Option<i32>,
    /// The frame that the GPU takes long for, counted from 1.
    pub hangs: Option<i32>,
    /// What a frame is taken to cost the thread and the GPU.
    pub takes: (Duration, Duration),
    /// The first frame that cannot be drawn, counted from 1, and how many cannot.
    pub fails: Option<(i32, i32)>,
    /// The first frame that it keeps an older one before, and how many it does so with.
    pub holds: Option<(i32, i32)>,
    /// How often a frame is drawn.
    pub passes: u32,
    /// The size that its driver says no to.
    pub refuses: Option<(i32, i32)>,
    /// The size that its driver says yes to, and does not set.
    pub drops: Option<(i32, i32)>,
    /// Whether nothing tells it from another one like it.
    pub twin: bool,
    /// Whether it cannot be switched off.
    pub stays: bool,
    /// The number of the GPU it hangs on.
    pub gpu: u32,
}

/// The sizes that every monitor here has beside its own, at 60 frames a second.
pub const OTHER_SIZES: [(i32, i32); 2] = [(1024, 768), (800, 600)];

/// How much longer the GPU takes for a frame that hangs.
const HANGS: Duration = Duration::from_millis(30);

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
        let (mut passes, mut holds, mut steps, mut late, mut hangs) = (1, None, false, None, None);
        let (mut refuses, mut drops) = (None, None);
        let (mut stays, mut twin, mut gpu) = (false, false, 0);
        let mut planes = false;
        for part in parts {
            match part.split_once('=') {
                Some(("notch", size)) => notch = Some(pair(size).ok_or_else(wrong)?),
                Some(("fails", frames)) => fails = Some(pair(frames).ok_or_else(wrong)?),
                Some(("holds", frames)) => holds = Some(pair(frames).ok_or_else(wrong)?),
                Some(("refuses", size)) => refuses = Some(pair(size).ok_or_else(wrong)?),
                Some(("drops", size)) => drops = Some(pair(size).ok_or_else(wrong)?),
                Some(("passes", times)) => passes = times.parse().ok().filter(|n| *n > 0).ok_or_else(wrong)?,
                Some(("takes", costs)) => takes = cost(costs).ok_or_else(wrong)?,
                Some(("gpu", number)) => gpu = number.parse().map_err(|_| wrong())?,
                Some(("late", frame)) => late = Some(frame.parse().ok().filter(|n| *n > 0).ok_or_else(wrong)?),
                Some(("hangs", frame)) => hangs = Some(frame.parse().ok().filter(|n| *n > 0).ok_or_else(wrong)?),
                None if part == "vrr" => vrr = true,
                None if part == "planes" => planes = true,
                None if part == "stays" => stays = true,
                None if part == "twin" => twin = true,
                None if part == "steps" && vrr => steps = true,
                _ => return Err(wrong()),
            }
        }
        let (rest, scale) = rest.split_once('*').unwrap_or((rest, "1"));
        let (size, refresh) = rest.split_once('@').unwrap_or((rest, "60"));
        Ok(Self {
            size: pair(size).ok_or_else(wrong)?,
            refresh: refresh.parse().ok().filter(|r| (1..=1000).contains(r)).ok_or_else(wrong)?,
            scale: scale.parse().ok().filter(|s| (0.5..=8.).contains(s)).ok_or_else(wrong)?,
            planes,
            notch,
            vrr,
            steps,
            late,
            hangs,
            takes,
            fails,
            holds,
            passes,
            refuses,
            drops,
            twin,
            stays,
            gpu,
        })
    }
}

struct Screen {
    /// What its monitor lists.
    modes: Vec<OfferedMode>,
    refuses: Option<(i32, i32)>,
    drops: Option<(i32, i32)>,
    info: OutputInfo,
    target: Offscreen,
    planes: bool,
    vrr: bool,
    steps: bool,
    late: Option<i32>,
    hangs: Option<i32>,
    takes: (Duration, Duration),
    /// The first frame that cannot be drawn, and how many cannot.
    fails: Option<(i32, i32)>,
    /// The first frame that it keeps an older one before, and how many it does so with.
    holds: Option<(i32, i32)>,
    /// How often a frame is drawn.
    passes: u32,
    /// Whether it cannot be switched off.
    stays: bool,
    /// The session was locked or it went on, and it was given no frame since.
    locks: bool,
    /// Frames it was given.
    given: i32,
    /// When its next frame begins, by the last plan.
    draw_at: Time,
    /// When its last frame is seen.
    shown_at: Time,
    /// The same of the last one that was different.
    flipped_at: Time,
    on: bool,
}

impl Screen {
    /// The mode that it is to have, or the first one if its monitor does not have that.
    fn asked_for(&self, said: &Display) -> Option<OfferedMode> {
        let size = said.mode.map_or(self.modes.first()?.size, |size| (size.width.into(), size.height.into()));
        let mut of_size = self.modes.iter().filter(|mode| mode.size == size);
        let is_near =
            |mode: &&OfferedMode| said.rate.is_none_or(|hertz| (hertz * 1000. - f64::from(mode.refresh)).abs() < 500.);
        of_size.find(is_near).or(self.modes.first()).copied()
    }

    /// The size and the rate it has.
    fn mode(&self) -> ((i32, i32), i32) {
        (self.info.mode(), self.info.refresh)
    }

    /// Gives it a mode, and turns it.
    fn set(
        &mut self,
        renderer: &mut Renderer,
        (size, refresh): ((i32, i32), i32),
        transform: Transform,
    ) -> Result<(), dwerg_render::Error> {
        let upright = self.info.clone().turned(Transform::Normal);
        let info = OutputInfo { size, refresh, ..upright }.turned(transform);
        self.target = renderer.offscreen_turned(info.size, transform)?;
        self.info = info;
        Ok(())
    }

    /// From one frame to the next, at its highest rate.
    fn period(&self) -> Duration {
        Duration::from_nanos(1_000_000_000_000 / self.info.refresh.max(1) as u64)
    }

    /// Between two moments at which it can take a frame, or half its shortest frame time when it can at any.
    fn step(&self) -> Duration {
        if self.vrr { self.period() / 2 } else { self.period() }
    }

    /// The first refresh that is not before a moment.
    fn refresh_from(&self, at: Time) -> Time {
        let period = self.period().as_nanos();
        Time::from_start(Duration::from_nanos((at.since_start().as_nanos().div_ceil(period) * period) as u64))
    }

    /// Its next frame, or none for a variable rate that has not shown the last one yet.
    fn job(&self, now: Time, wanted: &Wanted) -> Option<Job> {
        let (Wanted { begins, since, .. }, (thread, gpu)) = (*wanted, self.takes);
        let pace = if self.vrr {
            let steps = self.steps.then_some(Steps { length: self.step(), refused: 0 });
            Pace::Variable { from: self.flipped_at + self.period(), steps }
        } else {
            let next = self.refresh_from(now.max(self.shown_at) + latch::MARGIN + thread + gpu);
            Pace::Fixed { next, period: self.period() }
        };
        let (output, device, free, needs) = (self.info.id, self.info.device, self.shown_at, latch::MARGIN);
        let margin = if begins == Begins::Ahead && self.vrr { latch::ahead(self.period()) } else { needs };
        let (usual, at_once) = (thread + gpu, begins == Begins::AtOnce);
        let (pending, gives_way) = (None, false);
        let job =
            Job { output, device, pace, since, pending, free, thread, gpu, usual, needs, margin, at_once, gives_way };
        (!self.vrr || self.shown_at <= now).then_some(job)
    }
}

/// What somebody sees who looks at the panel of a turned display.
fn upright(panel: &Image, info: &OutputInfo) -> Image {
    let (width, height) = (info.size.0 as usize, info.size.1 as usize);
    let mut pixels = vec![0; panel.pixels.len()];
    let row = panel.width as usize;
    for (i, pixel) in panel.pixels.as_chunks::<4>().0.iter().enumerate() {
        // The middle of the pixel, so that it is on the same side of every edge.
        let share = |at: usize, all: u32| (at as f64 + 0.5) / f64::from(all);
        let (x, y) = info.on_turned((share(i % row, panel.width), share(i / row, panel.height)));
        let to = (y * height as f64) as usize * width + (x * width as f64) as usize;
        pixels[to * 4..][..4].copy_from_slice(pixel);
    }
    Image { width: width as u32, height: height as u32, pixels }
}

/// Outputs in memory.
pub struct Headless {
    /// Those of the GPUs that are open. One is opened for its first output, and the first of all is always.
    renderers: BTreeMap<DeviceId, Renderer>,
    screens: BTreeMap<OutputId, Screen>,
    /// Those without a link.
    lost: BTreeMap<OutputId, Screen>,
    /// Those that are connected and not used.
    unused: BTreeMap<OutputId, Screen>,
    /// What is said of displays.
    said: Vec<Display>,
    /// Those that are not lit yet, and whether they have what they are lit with.
    coming: BTreeMap<OutputId, (Screen, bool)>,
    /// Every answer there was for one of them, and whether it was a picture.
    pub answers: Vec<(OutputId, bool)>,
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
    /// Another session has the displays until the first one comes.
    starts_away: bool,
    /// Another session has the displays, and nothing is shown on them.
    pub away: bool,
}

impl Headless {
    const FIRST: DeviceId = DeviceId(0);

    /// Outputs named `HEADLESS-1` and so on.
    pub fn open(outputs: &[HeadlessOutput], clock: ClockKind) -> Result<Box<dyn Backend>, BackendError> {
        let mut headless = Self::new(clock)?;
        for output in outputs {
            headless.connect(output)?;
        }
        Ok(Box::new(headless))
    }

    /// One that starts while another session has the displays. They [`come`](Self::come) later.
    pub fn open_away(clock: ClockKind) -> Result<Box<dyn Backend>, BackendError> {
        Ok(Box::new(Self { starts_away: true, ..Self::new(clock)? }))
    }

    fn new(clock: ClockKind) -> Result<Self, BackendError> {
        Ok(Self {
            renderers: BTreeMap::from([(Self::FIRST, Renderer::software()?)]),
            screens: BTreeMap::new(),
            lost: BTreeMap::new(),
            unused: BTreeMap::new(),
            said: Vec::new(),
            coming: BTreeMap::new(),
            answers: Vec::new(),
            last: 0,
            clock,
            busy: Busy::default(),
            gpus: Vec::new(),
            plane: None,
            lights_new: true,
            powered: Vec::new(),
            apart: false,
            starts_away: false,
            away: false,
        })
    }

    /// Adds an output, before [`State::set_outputs`](crate::State::set_outputs).
    pub fn connect(&mut self, output: &HeadlessOutput) -> Result<(), BackendError> {
        let screen = self.make(output)?;
        let id = screen.info.id;
        self.screens.insert(id, screen);
        self.power(id, self.lights_new);
        self.follow();
        Ok(())
    }

    fn opened(&mut self, device: DeviceId) -> Result<&mut Renderer, BackendError> {
        Ok(match self.renderers.entry(device) {
            Entry::Occupied(open) => open.into_mut(),
            Entry::Vacant(new) => new.insert(Renderer::software()?),
        })
    }

    fn make(&mut self, output: &HeadlessOutput) -> Result<Screen, BackendError> {
        self.last += 1;
        let number = self.last;
        let id = OutputId::new(number).ok_or_else(|| BackendError::Unavailable("too many outputs".into()))?;
        let (name, device) = (format!("HEADLESS-{number}"), DeviceId(output.gpu));
        let (model, connector) = match output.twin {
            true => ("Twin".into(), "TWIN".into()),
            false => (format!("Headless {number}"), name.clone()),
        };
        let info = OutputInfo {
            id,
            device,
            name,
            identity: Identity { model, connector, ..Identity::default() },
            size: output.size,
            transform: Transform::Normal,
            millimetres: (0, 0),
            scale: output.scale,
            refresh: output.refresh * 1000,
            builtin: output.notch.is_some(),
            notch: output.notch_rect(),
        };
        let target = self.opened(device)?.offscreen(output.size)?;
        let [draw_at, shown_at, flipped_at] = [Time::ZERO; 3];
        let HeadlessOutput { vrr, steps, late, hangs, takes, fails, holds, passes, refuses, drops, stays, .. } =
            *output;
        let (given, on, locks) = (0, true, false);
        let own = (output.size, output.refresh * 1000);
        let others = OTHER_SIZES.map(|size| (size, 60_000)).into_iter().filter(|other| *other != own);
        let mode = |(size, refresh)| OfferedMode { size, refresh, preferred: (size, refresh) == own };
        Ok(Screen {
            modes: [own].into_iter().chain(others).map(mode).collect(),
            refuses,
            drops,
            info,
            target,
            planes: output.planes,
            vrr,
            steps,
            late,
            hangs,
            takes,
            fails,
            holds,
            passes,
            stays,
            locks,
            given,
            draw_at,
            shown_at,
            flipped_at,
            on,
        })
    }

    /// Finds an output that is to be lit, for [`State::output_comes`](crate::State::output_comes).
    pub fn come(&mut self, output: &HeadlessOutput) -> Result<OutputInfo, BackendError> {
        let mut screen = self.make(output)?;
        self.turn(&mut screen)?;
        let info = screen.info.clone();
        self.coming.insert(info.id, (screen, false));
        Ok(info)
    }

    /// Turns one that is to be lit as is said of it.
    fn turn(&mut self, screen: &mut Screen) -> Result<(), BackendError> {
        let at = of_monitors(&self.said, &[screen.info.identity.clone().into()]).into_iter().flatten().next();
        let turned = at.map(|at| transform(&self.said[at])).unwrap_or_default();
        let renderer = self.renderers.get_mut(&screen.info.device).ok_or(BackendError::NoOutput(screen.info.id))?;
        Ok(screen.set(renderer, screen.mode(), turned)?)
    }

    /// The same with one that was lost.
    pub fn come_back(&mut self, output: OutputId) -> Option<OutputInfo> {
        let mut screen = self.lost.remove(&output)?;
        self.turn(&mut screen).ok()?;
        let info = screen.info.clone();
        self.coming.insert(output, (screen, false));
        Some(info)
    }

    /// One that is to be lit takes only this size, and what was drawn for it is void.
    pub fn refuse(&mut self, output: OutputId, size: (i32, i32)) -> Result<OutputInfo, BackendError> {
        let (screen, ready) = self.coming.get_mut(&output).ok_or(BackendError::NoOutput(output))?;
        let renderer = self.renderers.get_mut(&screen.info.device).ok_or(BackendError::NoOutput(output))?;
        screen.modes = vec![OfferedMode { size, refresh: screen.info.refresh, preferred: true }];
        screen.set(renderer, (size, screen.info.refresh), screen.info.transform)?;
        *ready = false;
        Ok(screen.info.clone())
    }

    /// One that is to be lit does not come. It can come back.
    pub fn stay_away(&mut self, output: OutputId) {
        if let Some((screen, _)) = self.coming.remove(&output) {
            self.lost.insert(output, screen);
        }
    }

    /// One that is to be lit is lit, if it has an answer.
    pub fn is_lit(&mut self, output: OutputId) -> bool {
        let lit = self.coming.extract_if(.., |id, (_, ready)| *id == output && *ready).next();
        let there = lit.is_some();
        self.screens.extend(lit.map(|(id, (screen, _))| (id, screen)));
        there
    }

    /// Takes an output away, before [`State::set_outputs`](crate::State::set_outputs).
    pub fn disconnect(&mut self, output: OutputId) {
        self.screens.remove(&output);
        self.lost.remove(&output);
        self.follow();
    }

    /// The link of an output drops, before [`State::set_outputs`](crate::State::set_outputs).
    pub fn lose(&mut self, output: OutputId) {
        if let Some(screen) = self.screens.remove(&output) {
            self.lost.insert(output, screen);
            self.follow();
        }
    }

    /// It is there again, as the same monitor.
    pub fn find(&mut self, output: OutputId) {
        if let Some(screen) = self.lost.remove(&output) {
            self.screens.insert(output, screen);
            self.follow();
        }
    }

    /// What is said of each display that is connected.
    fn of_each(&self, said: &[Display]) -> BTreeMap<OutputId, Display> {
        let all = self.screens.iter().chain(&self.unused).chain(&self.lost).map(|(id, screen)| (*id, &screen.info));
        let (ids, monitors): (Vec<_>, Vec<_>) = all.map(|(id, info)| (id, info.identity.clone().into())).unzip();
        let of = of_monitors(said, &monitors).into_iter().map(|at| at.map(|at| said[at].clone()).unwrap_or_default());
        ids.into_iter().zip(of).filter(|(id, _)| !self.lost.contains_key(id)).collect()
    }

    /// Does what is said of the displays, as far as their drivers do not refuse it.
    fn follow(&mut self) {
        let said = self.of_each(&self.said);
        let is_off = |id: &OutputId| said.get(id).is_some_and(|said| said.r#use == Some(Use::Off));
        let kept = said.keys().find(|id| !is_off(id)).or(said.keys().next()).copied();
        self.screens.append(&mut self.unused);
        self.unused = self.screens.extract_if(.., |id, _| is_off(id) && Some(*id) != kept).collect();
        for (id, screen) in &mut self.screens {
            let Some(mode) = said.get(id).and_then(|said| screen.asked_for(said)) else { continue };
            let mode = if screen.drops == Some(mode.size) { screen.mode() } else { (mode.size, mode.refresh) };
            let turned = said.get(id).map(transform).unwrap_or_default();
            if (screen.mode(), screen.info.transform) == (mode, turned) {
                continue;
            }
            let Some(renderer) = self.renderers.get_mut(&screen.info.device) else { continue };
            if let Err(error) = screen.set(renderer, mode, turned) {
                tracing::error!(%error, "a display keeps its mode");
            }
        }
    }

    fn screen(&mut self, output: OutputId) -> Result<(&mut Renderer, &mut Screen), BackendError> {
        let coming = self.coming.get_mut(&output).map(|(screen, _)| screen);
        let screen = self.screens.get_mut(&output).or(coming).ok_or(BackendError::NoOutput(output))?;
        let renderer = self.renderers.get_mut(&screen.info.device).ok_or(BackendError::NoOutput(output))?;
        Ok((renderer, screen))
    }
}

impl Headless {
    /// Tells of GPUs that are not there, and of a plane on every output. The outputs hang on the first one.
    pub fn pretend(&mut self, gpus: Vec<Gpu>, plane: Option<Plane>) {
        (self.gpus, self.plane) = (gpus, plane);
    }

    /// Lets go of a GPU and of all that was on it.
    pub fn close(&mut self, device: DeviceId) {
        self.renderers.remove(&device);
    }

    /// Has the next frame of every output drawn whole, from the clients' pictures alone.
    pub fn forget(&mut self) {
        self.renderers.values_mut().for_each(Renderer::forget_drawn);
        self.screens.values_mut().for_each(|screen| screen.target.forget());
    }
}

impl Backend for Headless {
    /// It has none, and a curtain that has none either takes this for one.
    fn cards(&self) -> Vec<OwnedFd> {
        File::open("/dev/null").into_iter().map(Into::into).collect()
    }

    fn is_away(&self) -> bool {
        self.away || self.starts_away && self.coming.is_empty() && self.screens.is_empty()
    }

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

    fn set_displays(&mut self, said: &[Display]) {
        self.said = said.to_vec();
        self.follow();
    }

    fn offers(&self) -> Vec<Offer> {
        let all: BTreeMap<_, _> = self.screens.iter().chain(&self.unused).collect();
        let said = self.of_each(&self.said);
        let offer = |(id, screen): (&OutputId, &Screen)| {
            let place = screen.modes.iter().position(|mode| (mode.size, mode.refresh) == screen.mode());
            Offer {
                id: *id,
                name: screen.info.name.clone(),
                identity: screen.info.identity.clone(),
                builtin: screen.info.builtin,
                millimetres: screen.info.millimetres,
                modes: screen.modes.clone(),
                mode: place.filter(|_| self.screens.contains_key(id)),
                can_vary: Some(screen.vrr),
                vary: said.get(id).and_then(|said| said.vrr).unwrap_or(if screen.vrr {
                    Vary::Always
                } else {
                    Vary::Off
                }),
            }
        };
        all.into_iter().map(offer).collect()
    }

    fn test_displays(&mut self, said: &[Display]) -> Option<Result<(), NotTried>> {
        let refuses = |(id, said): (&OutputId, &Display)| {
            let screen = self.screens.get(id).or(self.unused.get(id))?;
            let mode = screen.asked_for(said)?;
            (said.r#use != Some(Use::Off) && screen.refuses == Some(mode.size)).then(|| screen.info.name.clone())
        };
        let refused = self.of_each(said).iter().find_map(refuses);
        Some(refused.map_or(Ok(()), |name| Err(format!("{name} was to refuse this"))))
    }

    fn keeps_to(&self, first: usize) -> Option<Result<(), NotTried>> {
        let said = self.of_each(&self.said[..first]);
        let has = |(id, screen): (&OutputId, &Screen)| {
            let mode = said.get(id).and_then(|said| screen.asked_for(said));
            mode.is_none_or(|mode| (mode.size, mode.refresh) == screen.mode())
        };
        Some(if self.screens.iter().all(has) { Ok(()) } else { Err("a display was to refuse this".into()) })
    }

    fn devices(&self) -> Vec<DeviceId> {
        self.renderers.keys().copied().collect()
    }

    fn renderer(&mut self, device: DeviceId) -> Option<&mut Renderer> {
        self.renderers.get_mut(&device)
    }

    /// Mesa's software renderer takes ordinary memory for a buffer of a GPU.
    fn buffers(&self, _: DeviceId) -> Option<Buffers> {
        let make = |(width, height): (i32, i32), format: Format| -> std::io::Result<Option<Dmabuf>> {
            if format.modifier != Modifier::Linear {
                return Ok(None);
            }
            let row = width.unsigned_abs() * 4;
            let memory = rustix::fs::memfd_create("dwerg-linear", rustix::fs::MemfdFlags::CLOEXEC)?;
            rustix::fs::ftruncate(&memory, u64::from(row) * u64::from(height.unsigned_abs()))?;
            let flags = DmabufFlags::empty();
            let mut buffer = Dmabuf::builder((width, height), format.code, format.modifier, flags);
            buffer.add_plane(memory, 0, row);
            Ok(buffer.build())
        };
        Some(Box::new(move |size, format| {
            make(size, format).map_err(|error| error.to_string())?.ok_or_else(|| "no memory".into())
        }))
    }

    /// Nothing is drawn on it, but only the kernel's driver of a GPU has sync points.
    fn sync_device(&self) -> Option<DrmDeviceFd> {
        // The kernel numbers render nodes from 128 on, and has 64 of them at most.
        let open = |number| File::options().read(true).write(true).open(format!("/dev/dri/renderD{number}"));
        let node = (128..192).find_map(|number| open(number).ok())?;
        Some(DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(node))))
    }

    fn plan(&mut self, wanted: &[Wanted], now: Time) -> Vec<Schedule> {
        if self.away {
            return Vec::new();
        }
        let screen = |wanted: &Wanted| Some((self.screens.get(&wanted.output)?, *wanted));
        let screens = || wanted.iter().filter_map(screen).filter(|(screen, _)| screen.on);
        let mut plans = match self.clock {
            ClockKind::Virtual => {
                let jobs: Vec<_> = screens().filter_map(|(screen, wanted)| screen.job(now, &wanted)).collect();
                latch::plan(now, &self.busy, &jobs)
            }
            // The time drawing takes here is not known, so a frame is begun as soon as it can be.
            ClockKind::Real => screens()
                .map(|(screen, _)| {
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
            return Err(dwerg_render::Error::Device("this frame was to fail".into()).into());
        }
        if screen.holds.is_some_and(|(first, times)| (first..first + times).contains(&screen.given)) {
            let (submission, way) = (Submission::Held, Way::without_planes(frame));
            return Ok(Submitted { submission, counters: Counters::default(), way });
        }
        // From the renderer's own count, which has every pass and not only those that `draw` knows of.
        let before = renderer.counters();
        let drawn = renderer.draw(frame, &mut screen.target)?;
        if !drawn.damage.is_empty() {
            for _ in 1..screen.passes {
                let mut unseen = renderer.offscreen_turned(screen.info.size, screen.info.transform)?;
                renderer.draw(frame, &mut unseen)?;
            }
        }
        let counters = renderer.counters() - before;
        let changed = !drawn.damage.is_empty() || std::mem::take(&mut screen.locks);
        let late = changed && screen.late == Some(screen.given);
        let hangs = if changed && screen.hangs == Some(screen.given) { HANGS } else { Duration::ZERO };
        let thread = screen.draw_at + screen.takes.0;
        let gpu = thread + screen.takes.1 + hangs;
        screen.shown_at = if late {
            frame.time + screen.step()
        } else if hangs.is_zero() || gpu <= frame.time {
            frame.time
        } else if screen.vrr {
            gpu
        } else {
            screen.refresh_from(gpu)
        };
        if changed {
            screen.flipped_at = screen.shown_at;
        }
        let (at, made) = (screen.shown_at, Some((thread, gpu)));
        // A variable rate has no refreshes to count.
        let sequence = if screen.vrr { 0 } else { (at.since_start().as_nanos() / screen.period().as_nanos()) as u64 };
        let presented = Presented { at, sequence, kind: Kind::Vsync, seen: true, made };
        let submission = if changed { Submission::Timed(presented) } else { Submission::Unchanged };
        let device = screen.info.device;
        let way = if screen.planes
            && let Some(game) = frame.fullscreen.as_ref().filter(|window| window.game)
        {
            let above = frame.quads[..game.quads.start].iter().rev().find(|q| Some(q.node) != frame.cursor);
            match above {
                Some(quad) if !game.overlays => Way::Over(quad.node),
                _ => Way::Scanout,
            }
        } else {
            Way::without_planes(frame)
        };
        self.busy.thread = thread;
        self.busy.devices.insert(device, gpu);
        Ok(Submitted { submission, counters, way })
    }

    fn lock(&mut self) {
        self.screens.values_mut().for_each(|screen| screen.locks = true);
        self.coming.values_mut().for_each(|(_, ready)| *ready = false);
    }

    fn light(&mut self, output: OutputId, first: Option<&Frame>) {
        self.answers.push((output, first.is_some()));
        let Some((screen, ready)) = self.coming.get_mut(&output) else { return };
        (*ready, screen.locks) = (true, true);
        if let Some(frame) = first
            && let Some(renderer) = self.renderers.get_mut(&screen.info.device)
            && let Err(error) = renderer.draw(frame, &mut screen.target)
        {
            tracing::error!(%error, "a first picture was not drawn");
        }
    }

    fn power(&mut self, output: OutputId, on: bool) {
        if let Some(screen) = self.screens.get_mut(&output)
            && (on || !screen.stays)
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
        let panel = renderer.read(&mut screen.target)?;
        Ok(upright(&panel, &screen.info))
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
        let (size, vrr, steps, late, hangs) = ((3024, 1964), false, false, None, None);
        let (fails, holds, passes) = (None, None, 1);
        let expected = HeadlessOutput {
            size,
            refresh: 120,
            scale: 2.,
            notch,
            planes: false,
            vrr,
            steps,
            late,
            hangs,
            takes,
            fails,
            holds,
            passes,
            refuses: None,
            drops: None,
            twin: false,
            stays: false,
            gpu: 0,
        };
        assert_eq!(output, expected);
        let output: HeadlessOutput = "640x480@120+vrr+takes=0.5x2".parse().unwrap();
        assert_eq!((output.vrr, output.takes), (true, (Duration::from_micros(500), Duration::from_millis(2))));
        assert_eq!("640x480+gpu=1".parse::<HeadlessOutput>().unwrap().gpu, 1);
        assert_eq!("800x600".parse::<HeadlessOutput>().unwrap().refresh, 60);
        assert_eq!("640x480+fails=2x3".parse::<HeadlessOutput>().unwrap().fails, Some((2, 3)));
        assert!("640x480+stays".parse::<HeadlessOutput>().unwrap().stays);
        assert_eq!("640x480+passes=2".parse::<HeadlessOutput>().unwrap().passes, 2);
        let output = "640x480@120+vrr+steps+late=9".parse::<HeadlessOutput>().unwrap();
        assert_eq!((output.steps, output.late), (true, Some(9)));
        assert_eq!("640x480+hangs=9".parse::<HeadlessOutput>().unwrap().hangs, Some(9));
        for wrong in [
            "640x480+steps",
            "",
            "800",
            "0x600",
            "800x600@0",
            "800x600*0",
            "800x600+notch=1",
            "800x600+vr",
            "800x600+takes=-1x2",
        ] {
            assert!(wrong.parse::<HeadlessOutput>().is_err(), "{wrong}");
        }
    }
}
