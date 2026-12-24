//! The backend for real displays: DRM planes, variable refresh, the cursor plane, HDR metadata. Must never know a
//! protocol, a role or the layout; it gets a sampled frame and says when that was seen.
//!
//! The main thread draws and hands over the frames of the displays that are lit. Everything that can wait in the kernel is
//! [`work`] for another thread: asking a monitor what it is, setting a mode, switching off.
//!
//! What the kernel says of the connectors is noted at once in [`Card::found`]. [`Tty::settle`] compares it with what is lit,
//! after each thing that has changed, and takes the next step.
#![warn(missing_docs)]

mod clock;
mod fence;
mod monitor;
mod planes;
mod priority;
mod report;
mod screen;
mod signals;
mod vrr;
mod work;

use std::{
    collections::{BTreeMap, VecDeque},
    os::fd::{AsFd, OwnedFd},
    path::{Path, PathBuf},
    time::Duration,
};

use dwerg_comp::{
    Presented, State,
    backend::{Backend, BackendError, Gpu, OutputInfo, Plane, Schedule, Submission, Submitted},
    latch::{self, Busy},
    output::{Identity, recognise},
};
use dwerg_render::{DeviceId, Frame, Image, OutputId, Renderer, Time};
use rustix::fs::{Dev, OFlags};
use smithay::{
    backend::{
        allocator::{Format, format::FormatSet, gbm::GbmDevice},
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmEventTime},
        egl::{EGLContext, EGLDevice, EGLDisplay, context::ContextPriority},
        renderer::{ImportDma as _, gles::GlesRenderer},
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{self, UdevBackend, UdevEvent},
    },
    reexports::{
        calloop::{
            self, Interest, LoopHandle, PostAction, Readiness,
            channel::{Event as Message, Sender, channel},
            generic::{Generic, NoIoDrop},
            timer::{TimeoutAction, Timer},
        },
        drm::{
            Device as _,
            control::{Device as _, Mode, connector, crtc},
        },
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    },
    utils::DeviceFd,
    wayland::presentation::Refresh,
};

use crate::{
    monitor::{Monitor, Wish},
    planes::Planes,
    report::{Report, What},
    screen::{Drawn, Screen},
    work::{Done, Lock, Preparation, Refusal, Work, now},
};

/// The one GPU.
const GPU: DeviceId = DeviceId(0);

/// Takes the seat, its GPU and its displays. There is no output yet when it is back: each one comes with
/// [`State::set_outputs`] once it is lit.
///
/// `DWERG_GPU` names another card than the first one, `/dev/dri/card1`. `DWERG_MODES` gives outputs another mode than their
/// best one, `DP-1=1920x1080@144,DP-2=1280x720@60`, also one the monitor does not list. Both are for tests.
pub fn open(handle: &LoopHandle<'static, State>) -> Result<Box<dyn Backend>, BackendError> {
    let failed = |what: &str, error: &dyn std::fmt::Display| BackendError::Unavailable(format!("{what}: {error}"));
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| failed("no seat", &e))?;
    let seat = session.seat();
    let path = card(&seat).ok_or_else(|| failed("no GPU", &format!("{seat} has none that can show anything")))?;
    let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
    let fd = session.open(&path, flags).map_err(|e| failed(&path.display().to_string(), &e))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (device, flips) = DrmDevice::new(fd.clone(), true).map_err(|e| failed("the GPU", &e))?;
    if !device.is_atomic() {
        return Err(failed(&path.display().to_string(), &"its driver has no atomic commits"));
    }
    let gbm = GbmDevice::new(fd.clone()).map_err(|e| failed("GBM", &e))?;
    // SAFETY: no other display is made from this device, and Smithay keeps it as long as the context.
    let display = unsafe { EGLDisplay::new(gbm.clone()) }.map_err(|e| failed("EGL", &e))?;
    let context = EGLContext::new_with_priority(&display, ContextPriority::High).map_err(|e| failed("EGL", &e))?;
    let formats = context.dmabuf_render_formats().iter().copied().collect();
    // SAFETY: the context is new, so it is current on no other thread, and `Renderer` is not `Send`.
    let gles = unsafe { GlesRenderer::new(context) }.map_err(|e| failed("GLES", &e))?;
    let readable = gles.dmabuf_formats();
    let render_node =
        EGLDevice::device_for_display(&display).ok().and_then(|it| it.try_get_render_node().ok().flatten());
    let renderer = Renderer::new(gles)?;
    let watch = UdevBackend::new(&seat).map_err(|e| failed("udev", &e))?;
    tracing::info!(path = %path.display(), "the GPU is open");

    let (tell, done) = channel();
    let refused = |e: &dyn std::fmt::Display| failed("the event loop", e);
    handle
        .insert_source(notifier, |event, _, state| match event {
            SessionEvent::PauseSession => with(state, |tty, news| tty.pause(news)),
            SessionEvent::ActivateSession => with(state, |tty, news| tty.resume(news)),
        })
        .map_err(|e| refused(&e))?;
    handle
        .insert_source(flips, |event, stamp, state| match event {
            DrmEvent::VBlank(crtc) => {
                let (at, sequence) = match stamp {
                    Some(stamp) => match stamp.time {
                        DrmEventTime::Monotonic(at) => (Time::from_start(at), stamp.sequence),
                        DrmEventTime::Realtime(_) => (now(), stamp.sequence),
                    },
                    None => (now(), 0),
                };
                with(state, |tty, news| tty.flipped(crtc, at, u64::from(sequence), news));
            }
            DrmEvent::Error(error) => tracing::error!(%error, "the GPU's events cannot be read"),
        })
        .map_err(|e| refused(&e))?;
    let id = device.device_id();
    handle
        .insert_source(watch, move |event, _, state| match event {
            UdevEvent::Changed { device_id } if device_id == id => with(state, |tty, _| tty.look()),
            UdevEvent::Removed { device_id } if device_id == id => with(state, Tty::lost),
            _ => {}
        })
        .map_err(|e| refused(&e))?;
    handle
        .insert_source(done, |message, (), state| {
            if let Message::Msg(done) = message {
                with(state, |tty, news| tty.finished(done, news));
            }
        })
        .map_err(|e| refused(&e))?;
    signals::listen(handle, tell_report).map_err(|e| refused(&e))?;
    let mut report = Report::of(driver(&fd));
    // After the shaders are compiled, which takes longer than the limit allows.
    match priority::raise() {
        Ok(()) => {
            report.realtime = true;
            tracing::info!("the main thread is before all ordinary ones");
        }
        Err(error) => {
            tracing::warn!(%error, "the main thread is an ordinary one, so a busy machine can make frames late")
        }
    }

    let card = Card {
        fd,
        id,
        device: Some(device),
        gbm,
        formats,
        node: render_node.map_or(id, |node| node.dev_id()),
        readable,
        renderer,
        found: BTreeMap::new(),
        places: BTreeMap::new(),
        names: BTreeMap::new(),
    };
    let wishes = std::env::var("DWERG_MODES").map(|text| wishes(&text)).unwrap_or_default();
    let mut tty = Tty {
        card,
        wishes,
        known: Vec::new(),
        queue: VecDeque::new(),
        at_work: None,
        tell,
        handle: handle.clone(),
        idle_since: Time::ZERO,
        paused: false,
        foreign: false,
        plain: false,
        lock: Lock::default(),
        report,
        lost: BTreeMap::new(),
    };
    tty.look();
    Ok(Box::new(tty))
}

/// The GPU to use: the one the firmware chose, if it can show something.
fn card(seat: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DWERG_GPU") {
        return Some(path.into());
    }
    let shows = |path: &Path| {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let connector = |entry: std::fs::DirEntry| entry.file_name().to_string_lossy().starts_with(&format!("{name}-"));
        std::fs::read_dir("/sys/class/drm").is_ok_and(|all| all.flatten().any(connector))
    };
    let first = udev::primary_gpu(seat).ok().flatten().filter(|path| shows(path));
    first.or_else(|| udev::all_gpus(seat).ok()?.into_iter().find(|path| shows(path)))
}

fn wishes(text: &str) -> Vec<(String, Wish)> {
    let wish = |part: &str| {
        let (name, mode) = part.split_once('=')?;
        let (size, rate) = mode.split_once('@')?;
        let (width, height) = size.split_once('x')?;
        Some((name.to_owned(), (width.parse().ok()?, height.parse().ok()?, rate.parse().ok()?)))
    };
    text.split(',').filter_map(wish).collect()
}

/// What the compositor is to be told once the backend is not borrowed any more.
#[derive(Default)]
struct News {
    /// Other displays are lit.
    outputs: bool,
    /// Frames that were seen.
    presented: Vec<(OutputId, Presented)>,
    /// Frames can be planned again.
    replan: bool,
    /// Displays whose picture is not the last frame any more.
    redraw: Vec<OutputId>,
}

fn driver(card: &DrmDeviceFd) -> String {
    card.get_driver().map(|driver| driver.name().to_string_lossy().into_owned()).unwrap_or_default()
}

/// Writes down what the displays did so far.
fn tell_report(state: &mut State) {
    let scanouts: Vec<_> = state.scanouts().collect();
    let Some(tty) = state.backend::<Tty>() else { return };
    for screen in tty.card.screens() {
        let mut display = screen.did.clone();
        let own = scanouts.iter().filter(|(output, ..)| *output == screen.info.id);
        display.scanout = own.map(|(_, row, frames)| (format!("{row:?}"), *frames)).collect();
        tty.report.displays.insert(screen.info.name.clone(), display);
    }
    match tty.report.write() {
        Ok(path) => tracing::info!(path = %path.display(), "the report of the displays is written"),
        Err(error) => tracing::warn!(%error, "the report of the displays cannot be written"),
    }
}

fn with(state: &mut State, act: impl FnOnce(&mut Tty, &mut News)) {
    let mut news = News::default();
    let Some(tty) = state.backend::<Tty>() else { return };
    act(tty, &mut news);
    let outputs = news.outputs.then(|| tty.outputs());
    if let Some(outputs) = outputs {
        state.set_outputs(outputs);
    }
    for (output, presented) in news.presented {
        state.presented(output, presented);
    }
    for output in news.redraw {
        state.redraw(output);
    }
    if news.replan {
        state.replan();
    }
}

/// What a connector's display is doing.
enum Place {
    /// The `display` thread makes it ready.
    Preparing(Monitor, crtc::Handle, OutputId),
    /// It has a mode, or gets it with its first frame.
    Screen(Box<Screen>, Monitor),
    /// It is switched off, and its pipe is free after that.
    Leaving(crtc::Handle),
    /// The driver has no room for it. It is tried again when it, or another one, comes or goes.
    Refused(Monitor),
}

/// The GPU and what hangs on it.
struct Card {
    fd: DrmDeviceFd,
    id: Dev,
    /// Away while the `display` thread makes a display ready.
    device: Option<DrmDevice>,
    gbm: GbmDevice<DrmDeviceFd>,
    formats: Vec<Format>,
    /// What clients draw with: its render node, or the card where there is none.
    node: Dev,
    /// What the renderer reads.
    readable: FormatSet,
    renderer: Renderer,
    /// What the kernel says of the connectors, or `None` for one without a monitor.
    found: BTreeMap<u32, (connector::Handle, Option<Monitor>)>,
    places: BTreeMap<u32, Place>,
    /// Of all connectors that had a monitor.
    names: BTreeMap<u32, String>,
}

impl Card {
    fn screens(&self) -> impl Iterator<Item = &Screen> {
        self.places.values().filter_map(|place| match place {
            Place::Screen(screen, _) => Some(&**screen),
            _ => None,
        })
    }

    fn screens_mut(&mut self) -> impl Iterator<Item = &mut Screen> {
        self.places.values_mut().filter_map(|place| match place {
            Place::Screen(screen, _) => Some(&mut **screen),
            _ => None,
        })
    }

    fn name(&self, connector: connector::Handle) -> String {
        self.names.get(&connector.into()).cloned().unwrap_or_default()
    }

    /// A pipe for a connector that no other display has.
    fn free_crtc(&self, connector: connector::Handle) -> Option<crtc::Handle> {
        let taken = |crtc: &crtc::Handle| {
            self.places.values().any(|place| match place {
                Place::Preparing(_, other, _) | Place::Leaving(other) => other == crtc,
                Place::Screen(screen, _) => screen.crtc == *crtc,
                Place::Refused(_) => false,
            })
        };
        let all = self.fd.resource_handles().ok()?;
        let info = self.fd.get_connector(connector, false).ok()?;
        let encoders = info.encoders().iter().filter_map(|encoder| self.fd.get_encoder(*encoder).ok());
        encoders.flat_map(|encoder| all.filter_crtcs(encoder.possible_crtcs())).find(|crtc| !taken(crtc))
    }
}

/// The displays of this machine.
struct Tty {
    card: Card,
    wishes: Vec<(String, Wish)>,
    /// All displays of this session, the one that was seen last at the end.
    known: Vec<(OutputId, Identity)>,
    queue: VecDeque<Work>,
    /// What the `display` thread does, or `None` when there is none: whether modes are set.
    at_work: Option<bool>,
    tell: Sender<Done>,
    handle: LoopHandle<'static, State>,
    /// When the GPU was done with the last frame.
    idle_since: Time,
    /// Another session has the displays.
    paused: bool,
    /// It had them, and what it left on the card is still to be cleared away.
    foreign: bool,
    /// No display uses overlay planes until a new one, which had no room, was tried again.
    plain: bool,
    lock: Lock,
    report: Report,
    /// Since when a connector has no monitor any more.
    lost: BTreeMap<u32, Time>,
}

impl Tty {
    fn enqueue(&mut self, work: Work) {
        self.queue.push_back(work);
        self.start_next();
    }

    fn start_next(&mut self) {
        // Nothing may reach a card that belongs to another session.
        if self.at_work.is_some() || self.paused {
            return;
        }
        let Some(work) = self.queue.pop_front() else { return };
        self.at_work = Some(work.sets_modes());
        if let Work::Light { connector, .. } | Work::PutOut { connector, .. } = &work {
            self.report.sets(&self.card.name(*connector), now());
        }
        if let Err(error) = work.start(self.tell.clone()) {
            tracing::error!(%error, "no thread for the displays");
            self.at_work = None;
        }
    }

    /// Whether the kernel's modeset locks are taken, or about to be.
    fn sets_modes(&self) -> bool {
        self.at_work == Some(true)
    }

    /// Finds out what has changed on the connectors.
    fn look(&mut self) {
        // One that has not begun yet sees this change too.
        if self.queue.iter().any(|work| matches!(work, Work::Look { .. })) {
            return;
        }
        let known = self.card.found.values().map(|(connector, monitor)| (*connector, monitor.is_some())).collect();
        self.enqueue(Work::Look { card: self.card.fd.clone(), known, wishes: self.wishes.clone() });
    }

    fn finished(&mut self, done: Done, news: &mut News) {
        if !matches!(done, Done::Flipped { .. }) {
            self.at_work = None;
        }
        if let Done::Lit { .. } | Done::PutOut { .. } = done {
            self.report.has_set(now());
        }
        match done {
            Done::Looked(found) => {
                for (connector, monitor, took) in found {
                    let old = self.card.found.insert(connector.into(), (connector, monitor.clone()));
                    let was = old.and_then(|(_, monitor)| monitor);
                    match (&was, &monitor) {
                        (None, Some(new)) => {
                            self.card.names.insert(connector.into(), new.name.clone());
                            tracing::info!(name = new.name, identity = ?new.identity, "a display is there");
                            self.report.step(now(), &new.name, What::Probe, took, None);
                            if let Some(since) = self.lost.remove(&connector.into()) {
                                self.report.step(now(), &new.name, What::Loss, now() - since, None);
                            }
                        }
                        (Some(old), None) => {
                            tracing::info!(name = old.name, "a display is gone");
                            self.lost.insert(connector.into(), now());
                        }
                        _ => {}
                    }
                    if was.is_some() != monitor.is_some() {
                        // There may be room now for one that was refused.
                        self.card.places.retain(|_, place| !matches!(place, Place::Refused(_)));
                    }
                }
            }
            Done::Prepared { connector, took, device, compositor } => {
                self.card.device = Some(*device);
                let (what, error) = match &compositor {
                    Ok(_) => (What::Preparation, None),
                    Err(Refusal::Room) => (What::Room, None),
                    Err(error) => (What::Preparation, Some(format!("{error:?}"))),
                };
                self.report.step(now(), &self.card.name(connector), what, took, error);
                self.plain = matches!(compositor, Err(Refusal::Room));
                if self.plain {
                    news.redraw.extend(self.card.screens().filter(|screen| screen.lit).map(|screen| screen.info.id));
                }
                if let Some(Place::Preparing(monitor, crtc, id)) = self.card.places.remove(&connector.into()) {
                    let place = match compositor {
                        // It begins anew.
                        Err(Refusal::Taken | Refusal::Room | Refusal::Old) => None,
                        Ok(ready) => {
                            let (compositor, mode, vrr) = *ready;
                            let info = self.describe(&monitor, id, &mode);
                            let planes = compositor.surface().planes();
                            let planes = Planes::new(&self.card.gbm, planes, &self.card.formats);
                            let mut screen = Screen::new(info, connector, crtc, mode, compositor, planes, vrr);
                            screen.did.hdr = monitor.hdr;
                            Some(Place::Screen(Box::new(screen), monitor))
                        }
                        Err(Refusal::Driver(error)) => {
                            tracing::error!(name = monitor.name, error, "a display stays dark");
                            Some(Place::Refused(monitor))
                        }
                    };
                    self.card.places.extend(place.map(|place| (connector.into(), place)));
                }
            }
            Done::Lit { connector, compositor, result, took } => {
                tracing::info!(?connector, ?took, failed = ?result.as_ref().err(), "a mode was set");
                let result = result.map(|black| {
                    if let Some(Place::Screen(screen, _)) = self.card.places.get_mut(&connector.into()) {
                        screen.black = Some(black);
                    }
                });
                self.returned(connector, *compositor, result, news);
            }
            Done::Flipped { connector, compositor, result, took } => {
                if let Some(Place::Screen(screen, _)) = self.card.places.get_mut(&connector.into()) {
                    screen.call = took;
                }
                self.returned(connector, *compositor, result, news);
            }
            Done::PutOut { connector } => drop(self.card.places.remove(&connector.into())),
        }
        // What was away when the session went, or came, may be back now.
        if self.paused {
            self.let_go();
        } else {
            self.regain(news);
        }
        self.settle(news);
        self.start_next();
        news.replan = true;
    }

    /// The compositor of a display is back from the thread that handed its frame over.
    fn returned(
        &mut self,
        connector: connector::Handle,
        compositor: work::Compositor,
        result: Result<(), Refusal>,
        news: &mut News,
    ) {
        let Some(Place::Screen(screen, _)) = self.card.places.get_mut(&connector.into()) else { return };
        screen.compositor = Some(Box::new(compositor));
        if let Err(error) = result {
            match &error {
                Refusal::Old => news.redraw.push(screen.info.id),
                error => {
                    let error = Some(format!("{error:?}"));
                    self.report.step(now(), &screen.info.name, What::Refusal, Duration::ZERO, error);
                }
            }
            // It is as if it had been seen, or nobody would draw the next one.
            screen.early = screen.flight.as_ref().map(|_| (now(), 0));
            if !screen.lit {
                let (_, monitor) = self.card.found.get(&connector.into()).cloned().unwrap_or((connector, None));
                screen.early = None;
                screen.flight = None;
                if let (Some(monitor), Refusal::Driver(_)) = (monitor, error) {
                    let crtc = screen.crtc;
                    news.outputs |= screen.known;
                    let (compositor, black) = (screen.compositor.take(), screen.black.take());
                    self.card.places.insert(connector.into(), Place::Leaving(crtc));
                    self.enqueue(Work::PutOut { connector, compositor, black });
                    tracing::error!(name = monitor.name, "a display stays dark");
                }
                return;
            }
        }
        if let Some((at, sequence)) = screen.early.take() {
            let crtc = screen.crtc;
            self.flipped(crtc, at, sequence, news);
        }
    }

    fn describe(&mut self, monitor: &Monitor, id: OutputId, mode: &Mode) -> OutputInfo {
        self.known.retain(|(other, _)| *other != id);
        self.known.push((id, monitor.identity.clone()));
        let (width, height) = mode.size();
        OutputInfo {
            id,
            device: GPU,
            name: monitor.name.clone(),
            identity: monitor.identity.clone(),
            size: (width.into(), height.into()),
            millimetres: monitor.millimetres,
            scale: monitor.scale(mode),
            refresh: monitor::rate(mode) as i32,
            builtin: monitor.builtin,
            notch: monitor.notch(mode),
        }
    }

    /// The number a monitor had before in this session, or a new one.
    fn number(&self, monitor: &Monitor) -> Option<OutputId> {
        let used = |id: OutputId| {
            self.card.screens().any(|screen| screen.info.id == id)
                || self.card.places.values().any(|place| matches!(place, Place::Preparing(_, _, other) if *other == id))
        };
        let free: Vec<_> = self.known.iter().filter(|(id, _)| !used(*id)).cloned().collect();
        let had = recognise(&free, std::slice::from_ref(&monitor.identity)).into_iter().flatten().next();
        had.or_else(|| {
            (1..).filter_map(OutputId::new).find(|id| !used(*id) && !self.known.iter().any(|(k, _)| k == id))
        })
    }

    /// Takes the next step from what is lit to what should be.
    fn settle(&mut self, news: &mut News) {
        if self.paused || self.foreign {
            return;
        }
        let overlaid = self.card.screens().any(|screen| screen.overlaid);
        for (key, (connector, monitor)) in self.card.found.clone() {
            match (self.card.places.get_mut(&key), monitor) {
                // Those give up their overlay planes first.
                (None, Some(_)) if self.plain && overlaid => {}
                (None, Some(monitor)) => {
                    let (Some(crtc), Some(id)) = (self.card.free_crtc(connector), self.number(&monitor)) else {
                        // A pipe is free when one that goes is off.
                        continue;
                    };
                    let Some(device) = self.card.device.take() else { continue };
                    let preparation = Preparation {
                        connector,
                        crtc,
                        modes: monitor.modes.clone(),
                        device,
                        gbm: self.card.gbm.clone(),
                        formats: self.card.formats.clone(),
                        name: monitor.name.clone(),
                        builtin: monitor.builtin,
                        crowded: !self.plain && overlaid,
                    };
                    self.card.places.insert(key, Place::Preparing(monitor, crtc, id));
                    self.enqueue(Work::Prepare(Box::new(preparation)));
                }
                (Some(Place::Screen(screen, lit)), new) if !new.as_ref().is_some_and(|new| lit.stays(new)) => {
                    // One that is away comes back first.
                    let Some(compositor) = screen.compositor.take() else { continue };
                    let (crtc, black) = (screen.crtc, screen.black.take());
                    news.outputs |= screen.known;
                    if let Some((_, Some(monitor))) = self.card.found.get_mut(&key) {
                        monitor.link_failed = false;
                    }
                    self.card.places.insert(key, Place::Leaving(crtc));
                    self.enqueue(Work::PutOut { connector, compositor: Some(compositor), black });
                }
                (Some(Place::Refused(old)), Some(new)) if !old.stays(&new) => drop(self.card.places.remove(&key)),
                (Some(Place::Refused(_)), None) => drop(self.card.places.remove(&key)),
                (Some(Place::Screen(screen, _)), _) if !screen.lit && screen.flight.is_none() => {
                    let Some(compositor) = screen.compositor.take() else { continue };
                    screen.takes_off(now(), now(), false, false);
                    self.enqueue(Work::Light { connector, compositor, card: self.card.fd.clone() });
                }
                _ => {}
            }
        }
    }

    /// The GPU is done with a frame.
    fn drawn(&mut self, output: OutputId, number: u64, at: Time, news: &mut News) {
        let before = std::mem::replace(&mut self.idle_since, at);
        if let Some(screen) = self.card.screens_mut().find(|screen| screen.info.id == output) {
            screen.finished(number, before, at);
        }
        news.replan = true;
    }

    /// A frame was seen.
    fn flipped(&mut self, crtc: crtc::Handle, at: Time, sequence: u64, news: &mut News) {
        let refused = sequence == 0;
        let Some(screen) = self.card.screens_mut().find(|screen| screen.crtc == crtc) else { return };
        if screen.compositor.is_none() {
            screen.early = Some((at, sequence));
            return;
        }
        let Some((flight, at)) = screen.landed(at) else { return };
        let output = screen.info.id;
        let call = std::mem::take(&mut screen.call);
        if screen.lit && !refused {
            let period = screen.clock.period();
            self.report.seen(&screen.info.name, flight.began, flight.shown_at, at, period, call);
        }
        if !screen.lit {
            (screen.lit, screen.known) = (true, true);
            tracing::info!(output = screen.info.name, mode = ?screen.mode, "a display is lit");
            self.report.step(at, &screen.info.name, What::Link, at - flight.began, None);
            news.outputs = true;
            news.redraw.push(output);
        }
        if flight.asked_for {
            let clock = Kind::Vsync | Kind::HwClock | Kind::HwCompletion;
            let kind = if refused { Kind::empty() } else { clock };
            let kind = if flight.tears { kind - Kind::Vsync } else { kind };
            news.presented.push((output, Presented { at, sequence, kind }));
        }
        news.replan = true;
        if self.plain {
            self.settle(news);
        }
    }

    /// The card is gone from the machine, and its displays with it. The apps go on.
    fn lost(&mut self, news: &mut News) {
        tracing::error!("the GPU is gone");
        self.card.found.values_mut().for_each(|(_, monitor)| *monitor = None);
        self.settle(news);
        news.replan = true;
    }

    /// Another session gets the displays.
    fn pause(&mut self, news: &mut News) {
        tracing::info!("the session is not on the seat any more");
        (self.paused, self.foreign) = (true, true);
        self.let_go();
        news.replan = true;
    }

    fn let_go(&mut self) {
        if let Some(device) = &mut self.card.device
            && device.is_active()
        {
            device.pause();
        }
    }

    /// The displays are this session's again.
    fn resume(&mut self, news: &mut News) {
        tracing::info!("the session is on the seat");
        self.paused = false;
        self.regain(news);
        self.settle(news);
        self.start_next();
        news.replan = true;
    }

    /// Clears away what another session left on the displays, as soon as no thread works on them.
    fn regain(&mut self, news: &mut News) {
        let away = self.sets_modes() || self.card.screens().any(|screen| screen.compositor.is_none());
        if !self.foreign || self.paused || away {
            return;
        }
        let Some(device) = &mut self.card.device else { return };
        let cleared = if device.is_active() { device.reset_state() } else { device.activate(true) };
        if let Err(error) = cleared {
            tracing::error!(%error, "the GPU does not come back");
            if !work::ours(&self.card.fd) {
                let again = |_, _: &mut (), state: &mut State| {
                    with(state, |tty, news| {
                        tty.regain(news);
                        tty.settle(news);
                    });
                    TimeoutAction::Drop
                };
                if self.handle.insert_source(Timer::from_duration(work::AGAIN), again).is_ok() {
                    return;
                }
            }
        }
        self.foreign = false;
        for screen in self.card.screens_mut() {
            let Some(compositor) = &mut screen.compositor else { continue };
            if let Err(error) = compositor.reset_state() {
                tracing::error!(%error, output = screen.info.name, "a display's state is not known");
            }
            // Its last frame is not seen any more, and nobody says so.
            let _ = compositor.frame_submitted();
            if screen.flight.take().is_some_and(|flight| flight.asked_for) {
                news.presented.push((screen.info.id, Presented { at: now(), sequence: 0, kind: Kind::empty() }));
            }
            screen.lit = false;
            screen.clock.forget();
        }
        self.look();
    }
}

impl Backend for Tty {
    fn outputs(&self) -> Vec<OutputInfo> {
        let mut lit: Vec<_> =
            self.card.screens().filter(|screen| screen.known).map(|screen| screen.info.clone()).collect();
        lit.sort_by_key(|info| (!info.builtin, info.id));
        lit
    }

    fn devices(&self) -> Vec<DeviceId> {
        vec![GPU]
    }

    fn renderer(&mut self, device: DeviceId) -> Option<&mut Renderer> {
        (device == GPU).then_some(&mut self.card.renderer)
    }

    fn sync_device(&self) -> Option<DrmDeviceFd> {
        Some(self.card.fd.clone())
    }

    fn uploads_apart(&self) -> bool {
        true
    }

    fn gpus(&self) -> Vec<Gpu> {
        vec![Gpu { device: GPU, node: self.card.node, integrated: true, formats: self.card.readable.clone() }]
    }

    fn plane(&self, output: OutputId) -> Option<Plane> {
        let screen = self.card.screens().find(|screen| screen.info.id == output)?;
        Some(Plane { node: self.card.id, formats: screen.scanout.clone() })
    }

    fn plan(&mut self, wanted: &[OutputId], now: Time) -> Vec<Schedule> {
        if self.paused || self.foreign {
            return Vec::new();
        }
        let wanted = self.card.screens().filter(|screen| wanted.contains(&screen.info.id));
        let jobs: Vec<_> = wanted.filter_map(|screen| screen.job(now)).collect();
        let until = self.card.screens().filter_map(Screen::busy_until).max();
        let busy = Busy { thread: now, devices: until.map(|until| (GPU, until)).into_iter().collect() };
        latch::plan(now, &busy, &jobs)
    }

    fn submit(&mut self, frame: &Frame) -> Result<Submitted, BackendError> {
        let began = now();
        let (away, asking) = (self.sets_modes(), self.at_work.is_some());
        let (tell, lock, plain) = (self.tell.clone(), self.lock.clone(), self.plain);
        let Card { renderer, places, .. } = &mut self.card;
        let screen = places.values_mut().find_map(|place| match place {
            Place::Screen(screen, _) if screen.info.id == frame.output && screen.lit => Some(screen),
            _ => None,
        });
        let screen = screen.ok_or(BackendError::NoOutput(frame.output))?;
        let Drawn { different, counters, fence, later, way, tears, held, overlaid } =
            screen.draw(renderer, frame, away, asking, plain)?;
        screen.last = Some(frame.clone());
        let failed = |error: &dyn std::fmt::Display| BackendError::Unavailable(error.to_string());
        let output = frame.output;
        for fence in later {
            let reached = move |_: Readiness, _: &mut NoIoDrop<OwnedFd>, state: &mut State| {
                state.redraw(output);
                Ok(PostAction::Remove)
            };
            let source = Generic::new(fence, Interest::READ, calloop::Mode::Level);
            self.handle.insert_source(source, reached).map_err(|error| failed(&error))?;
        }
        if let Some(until) = held {
            if screen.held != held {
                screen.held = held;
                let timer = Timer::from_duration(until.since_start().saturating_sub(began.since_start()));
                let over = move |_, _: &mut (), state: &mut State| {
                    state.redraw(output);
                    TimeoutAction::Drop
                };
                self.handle.insert_source(timer, over).map_err(|error| failed(&error))?;
            }
            return Ok(Submitted { submission: Submission::Unchanged, counters, way });
        }
        if !different {
            screen.shown_at = frame.time;
            if plain {
                self.handle.insert_idle(|state| with(state, |tty, news| tty.settle(news)));
            }
            return Ok(Submitted { submission: Submission::Unchanged, counters, way });
        }
        let number = screen.takes_off(began, frame.time, fence.is_some(), true);
        if let Some(flight) = &mut screen.flight {
            flight.overlaid = overlaid;
        }
        if let Some(fence) = fence {
            let reached = move |_: Readiness, fence: &mut NoIoDrop<OwnedFd>, state: &mut State| {
                let at = fence::reached(fence.as_fd()).unwrap_or_else(now);
                with(state, |tty, news| tty.drawn(output, number, at, news));
                Ok(PostAction::Remove)
            };
            let source = Generic::new(fence, Interest::READ, calloop::Mode::Level);
            self.handle.insert_source(source, reached).map_err(|error| failed(&error))?;
        }
        if away {
            if let Some(compositor) = screen.compositor.take() {
                work::flip(screen.connector, compositor, number, lock, tell).map_err(|error| failed(&error))?;
            }
        } else {
            screen.queue(tears)?;
        }
        Ok(Submitted { submission: Submission::Queued, counters, way })
    }

    fn lock(&mut self) {
        self.lock.raise();
    }

    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError> {
        let Card { renderer, places, .. } = &mut self.card;
        let last = places.values().find_map(|place| match place {
            Place::Screen(screen, _) if screen.info.id == output => screen.last.as_ref(),
            _ => None,
        });
        let frame = last.ok_or(BackendError::NoOutput(output))?;
        let mut copy = renderer.offscreen(frame.size)?;
        renderer.draw(frame, &mut copy)?;
        Ok(renderer.read(&mut copy)?)
    }

    fn refresh(&self, output: OutputId) -> Refresh {
        let screen = self.card.screens().find(|screen| screen.info.id == output);
        let refresh = |screen: &Screen| {
            let period = screen.clock.period();
            if screen.varies() { Refresh::variable(period) } else { Refresh::fixed(period) }
        };
        screen.map_or(Refresh::Unknown, refresh)
    }
}
