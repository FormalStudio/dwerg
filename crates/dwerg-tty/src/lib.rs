//! The backend for real displays: DRM planes, variable refresh, the cursor plane, HDR metadata. Must never know a
//! protocol, a role or the layout; it gets a sampled frame and says when that was seen.
//!
//! The main thread draws and hands over the frames of the displays that are lit. Everything that can wait in the kernel is
//! [`work`] for another thread: asking a monitor what it is, setting a mode, switching off.
//!
//! Which display is lit, and what comes next, is decided in [`displays`]. [`Tty::begin`] has it done, after each thing that has
//! changed.
#![warn(missing_docs)]

mod clock;
mod displays;
mod fence;
mod gpu;
mod monitor;
mod planes;
mod priority;
mod report;
mod screen;
mod signals;
mod steps;
mod trial;
mod vrr;
mod work;

use std::{
    collections::BTreeMap,
    os::fd::{AsFd, OwnedFd},
    path::{Path, PathBuf},
    time::Duration,
};

use dwerg_comp::{
    Presented, State,
    backend::{Backend, BackendError, Gpu, Offer, OutputInfo, Plane, Schedule, Submission, Submitted, Wanted},
    latch::{self, Busy},
    output::NotTried,
};
use dwerg_render::{DeviceId, Frame, Image, OutputId, REHEARSAL, Renderer, Time};
use dwerg_settings::Display;
use rustix::fs::{Dev, OFlags};
use smithay::{
    backend::{
        allocator::{
            Allocator as _, Format,
            dmabuf::{AsDmabuf as _, Dmabuf},
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmEventTime},
        egl::{EGLContext, EGLDevice, EGLDisplay, context::ContextPriority},
        libinput::LibinputSessionInterface,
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
            control::{Mode, connector, crtc},
        },
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind,
    },
    utils::DeviceFd,
    wayland::presentation::Refresh,
};

use crate::{
    displays::{Change, Displays, News as Coming, Step},
    monitor::{Monitor, Wish},
    planes::Planes,
    report::{Report, What},
    screen::{Drawn, Screen},
    work::{Done, FORMATS, Lock, Preparation, Refusal, Work, now},
};

pub use crate::signals::hold as hold_signals;
#[cfg(feature = "test-control")]
pub use crate::{priority::is_raised, work::would_light};

/// The one GPU.
const GPU: DeviceId = DeviceId(0);

/// How long the session goes on without its card. The apps draw with it as well, so nothing can be saved by more.
const WITHOUT_CARD: Duration = Duration::from_secs(10);

/// Draws one of everything into a buffer like those of a display.
fn rehearse(
    renderer: &mut Renderer,
    gbm: &GbmDevice<DrmDeviceFd>,
    formats: &[Format],
) -> Result<(), Box<dyn std::error::Error>> {
    let modifiers = |code| formats.iter().filter(|f| f.code == code).map(|f| f.modifier).collect::<Vec<_>>();
    let modifiers = FORMATS.into_iter().map(|code| (code, modifiers(code))).find(|(_, all)| !all.is_empty());
    let (code, modifiers) = modifiers.ok_or("it draws in no format of a display")?;
    let mut buffers = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING);
    let buffer = buffers.create_buffer(REHEARSAL as u32, REHEARSAL as u32, code, &modifiers)?;
    Ok(renderer.rehearse(&mut buffer.export()?)?)
}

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
    let formats: Vec<_> = context.dmabuf_render_formats().iter().copied().collect();
    // SAFETY: the context is new, so it is current on no other thread, and `Renderer` is not `Send`.
    let gles = unsafe { GlesRenderer::new(context) }.map_err(|e| failed("GLES", &e))?;
    let readable = gles.dmabuf_formats();
    let render_node =
        EGLDevice::device_for_display(&display).ok().and_then(|it| it.try_get_render_node().ok().flatten());
    let mut renderer = Renderer::new(gles)?;
    if let Err(error) = rehearse(&mut renderer, &gbm, &formats) {
        tracing::warn!(%error, "the first of each kind of picture will take longer to draw");
    }
    let watch = UdevBackend::new(&seat).map_err(|e| failed("udev", &e))?;
    tracing::info!(path = %path.display(), "the GPU is open");

    let (tell, done) = channel();
    let refused = |e: &dyn std::fmt::Display| failed("the event loop", e);
    handle
        .insert_source(notifier, |event, _, state| match event {
            SessionEvent::PauseSession => {
                state.close_devices();
                with(state, |tty, news| tty.pause(news));
                // The machine may wait for a display that nobody can draw on now.
                state.note_power();
            }
            SessionEvent::ActivateSession => {
                with(state, |tty, news| tty.resume(news));
                state.reopen_devices();
            }
        })
        .map_err(|e| refused(&e))?;
    handle.insert_idle(move |state| {
        let mut terminals = session.clone();
        let switch = move |to| {
            if let Err(error) = terminals.change_vt(to) {
                tracing::warn!(%error, to, "the terminal cannot be switched");
            }
        };
        if let Err(error) = state.open_devices(&seat, LibinputSessionInterface::from(session), switch) {
            tracing::error!(%error, "there are no keyboards and mice");
            state.lid_began(false);
        }
    });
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
            UdevEvent::Changed { device_id } if device_id == id => with(state, |tty, news| tty.stirred(news)),
            UdevEvent::Removed { device_id } if device_id == id => {
                with(state, Tty::lost);
                // Nothing comes back by itself.
                state.give_up_lost();
            }
            _ => {}
        })
        .map_err(|e| refused(&e))?;
    handle
        .insert_source(done, |message, (), state| {
            let Message::Msg(done) = message else { return };
            let finish = move |state: &mut State| with(state, |tty, news| tty.finished(done, news));
            // The kernel has told of every flip up to the one that set the mode before this came. They are read first, so
            // that one of a frame from before it is not taken for its own.
            if let Some(tty) = state.backend::<Tty>() {
                tty.handle.insert_idle(finish);
            }
        })
        .map_err(|e| refused(&e))?;
    signals::listen(handle, tell_report).map_err(|e| refused(&e))?;
    let report = Report::of(driver(&fd));
    // After the shaders are compiled, which takes longer than the limit allows.
    priority::raise(handle);

    let card = Card {
        fd,
        id,
        device: Some(Box::new(device)),
        gbm,
        formats,
        node: render_node.map_or(id, |node| node.dev_id()),
        readable,
        renderer,
        displays: Displays::default(),
    };
    let wishes = std::env::var("DWERG_MODES").map(|text| wishes(&text)).unwrap_or_default();
    let mut tty = Tty {
        card,
        wishes,
        tell,
        handle: handle.clone(),
        gpu: gpu::Gpu::default(),
        going: None,
        lock: Lock::default(),
        report,
        lost: BTreeMap::new(),
    };
    // Nothing is lit yet, so there is nothing to tell of it.
    tty.begin(&mut News::default());
    // Mesa opens the render node a second time and leaves that file to every program that is started here, the shell and all
    // apps, with the compositor's own pictures in it.
    if let Err(error) = keep_files_from_programs() {
        tracing::warn!(%error, "programs that are started get files of the GPU");
    }
    Ok(Box::new(tty))
}

/// No program that is started from now on has a file that is open here, but for those it is given.
fn keep_files_from_programs() -> std::io::Result<()> {
    // SAFETY: it closes nothing.
    if unsafe { libc::close_range(3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int) } == 0 {
        return Ok(());
    }
    each_file_is_kept()
}

/// The same where the kernel or a filter of its calls refuses to do it at once.
fn each_file_is_kept() -> std::io::Result<()> {
    for entry in std::fs::read_dir("/proc/self/fd")? {
        let file = entry?.file_name().to_str().and_then(|name| name.parse().ok()).filter(|file| *file > 2);
        // SAFETY: it closes nothing.
        if file.is_some_and(|file: libc::c_int| unsafe { libc::fcntl(file, libc::F_SETFD, libc::FD_CLOEXEC) } != 0) {
            let error = std::io::Error::last_os_error();
            // Another thread can have closed it since the list was read.
            if error.raw_os_error() != Some(libc::EBADF) {
                return Err(error);
            }
        }
    }
    Ok(())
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
    /// Frames that were seen.
    presented: Vec<(OutputId, Presented)>,
    /// Frames can be planned again.
    replan: bool,
    /// Something of the monitors may be different.
    displays: bool,
    /// What the driver says to a set of displays.
    tested: Option<Result<(), String>>,
    /// Displays whose picture is not the last frame any more.
    redraw: Vec<OutputId>,
    /// Displays that did not take their last frame, and why.
    refused: Vec<(OutputId, String)>,
}

fn driver(card: &DrmDeviceFd) -> String {
    card.get_driver().map(|driver| driver.name().to_string_lossy().into_owned()).unwrap_or_default()
}

/// Writes down what the displays did so far.
fn tell_report(state: &mut State) {
    let scanouts: Vec<_> = state.scanouts().collect();
    let mut timings: BTreeMap<_, _> = state.timings().collect();
    let Some(tty) = state.backend::<Tty>() else { return };
    tty.report.realtime = priority::is_raised();
    tty.report.displays.clear();
    for screen in tty.card.displays.screens() {
        let mut display = screen.did.clone();
        let own = scanouts.iter().filter(|(output, ..)| *output == screen.info.id);
        display.scanout = own.map(|(_, row, frames)| (format!("{row:?}"), *frames)).collect();
        display.timings = timings.remove(&screen.info.id).unwrap_or_default();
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
    let outputs = tty.card.displays.has_changed().then(|| tty.outputs());
    let coming = tty.coming();
    if let Some(outputs) = outputs {
        state.set_outputs(outputs);
    }
    for (id, info) in coming {
        match info {
            Some(info) => state.output_comes(info),
            None => state.output_stays_away(id),
        }
    }
    state.note_power();
    if let Some(answer) = news.tested {
        state.displays_tested(answer);
    }
    if news.displays {
        state.displays_moved();
    }
    for (output, presented) in news.presented {
        state.presented(output, presented);
    }
    for (output, error) in news.refused {
        state.refused(output, &error);
    }
    for output in news.redraw {
        state.redraw(output);
    }
    if news.replan {
        state.replan();
    }
}

/// The GPU and what hangs on it.
struct Card {
    fd: DrmDeviceFd,
    id: Dev,
    /// Away while the `display` thread makes a display ready, or takes the card back from another session.
    device: Option<Box<DrmDevice>>,
    gbm: GbmDevice<DrmDeviceFd>,
    formats: Vec<Format>,
    /// What clients draw with: its render node, or the card where there is none.
    node: Dev,
    /// What the renderer reads.
    readable: FormatSet,
    renderer: Renderer,
    displays: Displays<Box<Screen>>,
}

/// The displays of this machine.
struct Tty {
    card: Card,
    wishes: Vec<(String, Wish)>,
    tell: Sender<Done>,
    handle: LoopHandle<'static, State>,
    gpu: gpu::Gpu,
    /// The display that is being switched off, without the parts that the thread has.
    going: Option<Box<Screen>>,
    lock: Lock,
    report: Report,
    /// Since when a display is gone.
    lost: BTreeMap<OutputId, Time>,
}

fn describe(monitor: &Monitor, id: OutputId, mode: &Mode) -> OutputInfo {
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

impl Card {
    /// The buffers of a display that went off are freed. No frame may come that would do it.
    fn forget_buffers(&mut self) {
        if let Err(error) = self.renderer.forget_buffers() {
            tracing::warn!(%error, "the pictures of a display that is off stay in memory");
        }
    }
}

impl Tty {
    /// The displays that come, each with what it is in its mode, or without for one that does not after all.
    fn coming(&mut self) -> Vec<(OutputId, Option<OutputInfo>)> {
        let news = self.card.displays.take_news();
        let info = |id| self.card.displays.screens().map(|screen| &screen.info).find(|info| info.id == id).cloned();
        let one = |news| match news {
            Coming::Comes(id) => (id, info(id)),
            Coming::StaysAway(id) => (id, None),
        };
        news.into_iter().map(one).collect()
    }

    /// Has the `display` thread do what comes next, if it is free.
    fn begin(&mut self, news: &mut News) {
        news.replan = true;
        let Some(step) = self.card.displays.next() else { return };
        let work = match step {
            Step::Clear => {
                let Some(device) = self.card.device.take() else {
                    self.card.displays.cleared(&Err(Refusal::Taken));
                    return;
                };
                Work::Clear { device }
            }
            Step::Look { known, asked } => {
                Work::Look { card: self.card.fd.clone(), known, asked, wishes: self.wishes.clone() }
            }
            Step::Test(wants) => Work::Test { card: self.card.fd.clone(), wants },
            Step::Prepare(what) => {
                if let Some(since) = self.lost.remove(&what.id) {
                    self.report.step(now(), &what.monitor.name, What::Loss, now() - since, None);
                }
                let Some(device) = self.card.device.take() else {
                    return self.card.displays.prepared(what.connector, Err(Refusal::Taken));
                };
                let (gbm, formats) = (self.card.gbm.clone(), self.card.formats.clone());
                Work::Prepare(Box::new(Preparation { what, device, gbm, formats }))
            }
            Step::Light { connector, unseen: id } => {
                news.presented.extend(id.map(|id| (id, unseen())));
                let screen = self.card.displays.on(connector);
                let Some((screen, compositor)) =
                    screen.and_then(|screen| screen.compositor.take().map(|it| (screen, it)))
                else {
                    return self.card.displays.set(connector, &Err(Refusal::Taken));
                };
                screen.lights();
                self.report.sets(&screen.info.name, now());
                let (crtc, first, lock) = (screen.crtc, screen.first.take(), self.lock.clone());
                Work::Light { connector, crtc, compositor, card: self.card.fd.clone(), first, lock }
            }
            Step::Darken { connector, unseen: id } => {
                news.presented.extend(id.map(|id| (id, unseen())));
                let screen = self.card.displays.on(connector);
                let Some((screen, compositor)) =
                    screen.and_then(|screen| screen.compositor.take().map(|it| (screen, it)))
                else {
                    return self.card.displays.darkened(connector, &Err(Refusal::Taken));
                };
                self.report.sets(&screen.info.name, now());
                Work::Darken { connector, crtc: screen.crtc, compositor, card: self.card.fd.clone() }
            }
            Step::PutOut(mut screen) => {
                self.report.sets(&screen.info.name, now());
                let (crtc, compositor, picture) = (screen.crtc, screen.compositor.take(), screen.picture.take());
                let work = Work::PutOut { crtc, compositor, picture, card: self.card.fd.clone() };
                self.going = Some(screen);
                work
            }
        };
        work.start(self.tell.clone());
    }

    /// Something is different on the connectors.
    fn stirred(&mut self, news: &mut News) {
        self.card.displays.stirred();
        self.begin(news);
    }

    fn note(&mut self, changes: Vec<Change>, took: impl Fn(connector::Handle) -> Duration) {
        for change in changes {
            match change {
                Change::Came(connector) => {
                    if let Some(new) = self.card.displays.monitor(connector) {
                        tracing::info!(name = new.name, identity = ?new.identity, "a display is there");
                        self.report.step(now(), &new.name, What::Probe, took(connector), None);
                    }
                }
                Change::Gone { name, id } => {
                    tracing::info!(name, "a display is gone");
                    self.lost.extend(id.map(|id| (id, now())));
                }
            }
        }
    }

    /// A thread has done its piece of work.
    fn finished(&mut self, done: Done, news: &mut News) {
        news.displays |= !matches!(done, Done::Flipped { .. });
        match done {
            Done::Cleared { device, result } => {
                self.card.device = Some(device);
                if let Err(error @ Refusal::Driver(_)) = &result {
                    tracing::error!(%error, "what another session has left on the displays stays");
                }
                let lost = self.card.displays.cleared(&result);
                news.presented.extend(lost.into_iter().map(|id| (id, unseen())));
            }
            Done::Looked { found, others } => {
                let took: Vec<_> = found.iter().map(|(connector, _, took)| (*connector, *took)).collect();
                let found = found.into_iter().map(|(connector, new, _)| (connector, new)).collect();
                let changes = self.card.displays.looked(found, others);
                self.note(changes, |connector| {
                    took.iter().find(|(other, _)| *other == connector).map(|(_, took)| *took).unwrap_or_default()
                });
            }
            Done::Tested { result } => {
                if let Err(error) = &result {
                    tracing::info!(%error, "the driver would not have these displays");
                }
                if self.card.displays.tested() {
                    news.tested = Some(result.map_err(|error| error.to_string()));
                }
            }
            Done::Prepared { from, result, took } => self.prepared(*from, result, took, news),
            Done::Lit { connector, crtc, compositor, result, took } => {
                self.report.has_set(now());
                tracing::info!(?connector, ?took, failed = ?result.as_ref().err(), "a mode was set");
                if let Some(screen) = self.card.displays.at(crtc) {
                    screen.compositor = Some(compositor);
                    let early = screen.early.take();
                    if let Err(error) = &result {
                        screen.flight = None;
                        let error = Some(format!("{}: {error}", screen.did.mode));
                        self.report.step(now(), &screen.info.name, What::Refusal, took, error);
                    }
                    let result = result.map(|picture| screen.picture = Some(picture));
                    self.card.displays.set(connector, &result);
                    if let Some((at, sequence)) = early.filter(|_| result.is_ok()) {
                        self.flipped(crtc, at, sequence, news);
                    }
                }
            }
            Done::Darkened { connector, crtc, compositor, result, took } => {
                self.report.has_set(now());
                tracing::info!(?connector, ?took, failed = ?result.as_ref().err(), "a display was switched off");
                if let Some(screen) = self.card.displays.at(crtc) {
                    screen.compositor = Some(compositor);
                    self.card.displays.darkened(connector, &result);
                }
                self.card.forget_buffers();
            }
            Done::PutOut { result } => {
                self.report.has_set(now());
                let name = self.going.take().map(|screen| screen.info.name).unwrap_or_default();
                if let Err(error) = &result {
                    tracing::error!(%error, name, "the last picture of a display that is gone may still be seen");
                }
                self.card.displays.off(&result);
                self.card.forget_buffers();
            }
            Done::Flipped { crtc, compositor, result, took } => self.handed_over(crtc, compositor, result, took, news),
        }
        // It was away when the session went.
        if self.card.displays.paused() {
            self.let_go();
        }
        self.begin(news);
    }

    fn prepared(
        &mut self,
        from: Preparation,
        result: Result<Box<work::Ready>, Refusal>,
        took: Duration,
        news: &mut News,
    ) {
        let Preparation { what, device, .. } = from;
        self.card.device = Some(device);
        let (step, error) = match &result {
            Ok(_) => (What::Preparation, None),
            Err(Refusal::Room) => (What::Room, None),
            Err(error) => (What::Preparation, Some(error.to_string())),
        };
        self.report.step(now(), &what.monitor.name, step, took, error);
        if let Err(Refusal::Room) = result {
            news.redraw.extend(self.card.displays.lit().map(|screen| screen.info.id));
        }
        let mode = result.as_ref().ok().and_then(|ready| what.monitor.modes.get(ready.mode)).copied();
        let result = result.map(|ready| *ready).and_then(|work::Ready { compositor, mode: place, vrr }| {
            let mode = mode.ok_or(Refusal::Taken)?;
            let info = describe(&what.monitor, what.id, &mode);
            let planes = Planes::new(&self.card.gbm, compositor.surface().planes(), &self.card.formats);
            let mut screen = Screen::new(info, mode, compositor, planes, vrr, what.connector, &self.report.driver);
            screen.did.hdr = what.monitor.hdr;
            Ok((Box::new(screen), place))
        });
        self.card.displays.prepared(what.connector, result);
        self.vary();
    }

    /// Tells each display when its rate varies.
    fn vary(&mut self) {
        self.card.displays.varying().for_each(|(screen, when)| screen.vrr.set(when));
    }

    /// The compositor of a display is back from the thread that handed its frame over.
    fn handed_over(
        &mut self,
        crtc: crtc::Handle,
        compositor: Box<work::Compositor>,
        result: Result<(), Refusal>,
        took: Duration,
        news: &mut News,
    ) {
        let stays = self.card.displays.screens().any(|screen| screen.crtc == crtc);
        let Some(screen) = self.card.displays.at(crtc) else { return };
        screen.compositor = Some(compositor);
        screen.call = took;
        let early = screen.early.take();
        let Err(error) = result else {
            if let Some((at, sequence)) = early {
                self.flipped(crtc, at, sequence, news);
            }
            return;
        };
        screen.refused();
        let id = screen.info.id;
        match error {
            _ if !stays => {}
            // What is drawn now is drawn under the lock.
            Refusal::Old => {
                news.presented.push((id, unseen()));
                news.redraw.push(id);
            }
            error => {
                let error = error.to_string();
                self.report.step(now(), &screen.info.name, What::Refusal, took, Some(error.clone()));
                news.refused.push((id, error));
            }
        }
    }

    /// The GPU is done with a frame.
    fn drawn(&mut self, output: OutputId, number: u64, at: Time, news: &mut News) {
        let before = self.gpu.drew(at);
        if let Some(screen) = self.card.displays.screens_mut().find(|screen| screen.info.id == output) {
            screen.finished(number, before, at);
        }
        news.replan = true;
    }

    /// A frame was seen.
    fn flipped(&mut self, crtc: crtc::Handle, at: Time, sequence: u64, news: &mut News) {
        let stays = self.card.displays.screens().any(|screen| screen.crtc == crtc);
        let Some(screen) = self.card.displays.at(crtc) else { return };
        if screen.compositor.is_none() {
            screen.early = Some((at, sequence));
            return;
        }
        let Some((flight, at)) = screen.landed(at) else { return };
        if !stays {
            return;
        }
        let (output, connector) = (screen.info.id, screen.connector);
        let call = std::mem::take(&mut screen.call);
        if flight.asked_for {
            let period = screen.clock.period();
            self.report.seen(&screen.info.name, flight.began, flight.shown_at, at, period, call);
            let clock = Kind::Vsync | Kind::HwClock | Kind::HwCompletion;
            let kind = if flight.tears { clock - Kind::Vsync } else { clock };
            let made = Some(flight.made(at));
            news.presented.push((output, Presented { at, sequence, kind, seen: true, made }));
        } else {
            tracing::info!(output = screen.info.name, mode = ?screen.mode, "a display is lit");
            self.report.step(at, &screen.info.name, What::Link, at - flight.began, None);
            self.card.displays.seen(connector);
            news.displays = true;
            news.redraw.push(output);
        }
        self.begin(news);
    }

    /// The card is gone from the machine, and its displays with it.
    fn lost(&mut self, news: &mut News) {
        tracing::error!("the GPU is gone");
        let changes = self.card.displays.card_gone();
        self.note(changes, |_| Duration::ZERO);
        let end = |_, _: &mut (), state: &mut State| {
            tracing::error!("there was no GPU for {WITHOUT_CARD:?}, so the session ends");
            state.stop();
            TimeoutAction::Drop
        };
        if let Err(error) = self.handle.insert_source(Timer::from_duration(WITHOUT_CARD), end) {
            tracing::error!(%error, "the session goes on without a GPU");
        }
        self.begin(news);
    }

    /// Another session gets the displays.
    fn pause(&mut self, news: &mut News) {
        tracing::info!("the session is not on the seat any more");
        self.card.displays.pause();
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
        self.card.displays.resume();
        self.begin(news);
    }
}

/// The seat was given back before this, and the card is not ours any more. The kernel shows the console again by itself.
impl Drop for Tty {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// Of a frame that nobody sees.
fn unseen() -> Presented {
    Presented { at: now(), sequence: 0, kind: Kind::empty(), seen: false, made: None }
}

impl Backend for Tty {
    fn outputs(&self) -> Vec<OutputInfo> {
        let mut lit: Vec<_> = self.card.displays.known().map(|screen| screen.info.clone()).collect();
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
        let screen = self.card.displays.screens().find(|screen| screen.info.id == output)?;
        Some(Plane { node: self.card.id, formats: screen.scanout.clone() })
    }

    fn plan(&mut self, wanted: &[Wanted], now: Time) -> Vec<Schedule> {
        let displays = &mut self.card.displays;
        if !displays.ours() {
            return Vec::new();
        }
        let jobs: Vec<_> =
            wanted.iter().filter_map(|wanted| displays.lit_mut(wanted.output)?.job(now, wanted)).collect();
        let until = displays.screens().filter_map(|screen| screen.busy_until()).chain(self.gpu.busy_until()).max();
        let busy = Busy { thread: now, devices: until.map(|until| (GPU, until)).into_iter().collect() };
        latch::plan(now, &busy, &jobs)
    }

    fn submit(&mut self, frame: &Frame) -> Result<Submitted, BackendError> {
        let began = now();
        let (tell, lock) = (self.tell.clone(), self.lock.clone());
        let Card { renderer, displays, .. } = &mut self.card;
        let (away, asking, plain) = (displays.sets_modes(), displays.at_work(), displays.plain());
        let screen = displays.lit_mut(frame.output).ok_or(BackendError::NoOutput(frame.output))?;
        let Drawn { different, drew, counters, fence, later, way, tears, held, overlaid } =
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
            return Ok(Submitted { submission: Submission::Held, counters, way });
        }
        if !different {
            screen.shown_at = frame.time;
            if plain {
                self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
            }
            return Ok(Submitted { submission: Submission::Unchanged, counters, way });
        }
        let number = screen.takes_off(began, frame.time, fence.is_some(), Some(drew));
        tracing::trace!(output = screen.info.name, number, ?counters, "a frame is handed over");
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
                work::flip(screen.crtc, compositor, number, lock, tell);
            }
        } else {
            screen.queue(tears)?;
        }
        Ok(Submitted { submission: Submission::Queued, counters, way })
    }

    fn light(&mut self, output: OutputId, frame: Option<&Frame>) {
        let Card { fd, gbm, renderer, displays, .. } = &mut self.card;
        let Some(screen) = displays.ready(output) else { return };
        // The next frame is drawn whole and handed over, also when it looks like this one. Nothing says before that what is
        // seen, and the compositor's buffers have what was there before the display went.
        (screen.first, screen.locks) = (None, true);
        if let (Some(frame), Some(compositor)) = (frame, &screen.compositor) {
            let draw = |target: &mut Dmabuf| renderer.draw_whole(frame, target);
            match work::Drawn::new(compositor, fd, gbm, &self.lock, frame.size, draw) {
                Ok(drawn) => {
                    let until = now() + screen.costs.expected(latch::Kind::Rested).gpu;
                    let reached = move |_: Readiness, fence: &mut NoIoDrop<OwnedFd>, state: &mut State| {
                        let at = fence::reached(fence.as_fd()).unwrap_or_else(now);
                        with(state, |tty, news| {
                            tty.gpu.drew_first(output, at);
                            news.replan = true;
                        });
                        Ok(PostAction::Remove)
                    };
                    if let Some(fence) = drawn.fence() {
                        let source = Generic::new(fence, Interest::READ, calloop::Mode::Level);
                        match self.handle.insert_source(source, reached) {
                            Ok(_) => self.gpu.draws_first(output, until),
                            Err(error) => tracing::warn!(%error, "nobody hears when a first picture is drawn"),
                        }
                    }
                    (screen.first, screen.last) = (Some(drawn), Some(frame.clone()));
                }
                Err(error) => tracing::warn!(%error, output = screen.info.name, "its first picture is black"),
            }
        }
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
    }

    fn lock(&mut self) {
        self.lock.raise();
        self.card.displays.lock();
        self.card.displays.screens_mut().for_each(|screen| screen.locks = true);
    }

    fn power(&mut self, output: OutputId, on: bool) {
        self.card.displays.power(output, on);
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
    }

    fn power_new(&mut self, on: bool) {
        self.card.displays.power_new(on);
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
    }

    fn set_displays(&mut self, said: &[Display]) {
        if self.card.displays.set_said(said) {
            self.vary();
            self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
        }
    }

    fn offers(&self) -> Vec<Offer> {
        self.card.displays.offers()
    }

    fn test_displays(&mut self, said: &[Display]) -> Option<Result<(), NotTried>> {
        if !self.card.displays.ours() {
            return Some(Err("another session has the displays".into()));
        }
        self.card.displays.try_out(said);
        self.handle.insert_idle(|state| with(state, |tty, news| tty.begin(news)));
        None
    }

    fn keeps_to(&self, first: usize) -> Option<Result<(), NotTried>> {
        self.card.displays.keeps_to(first)
    }

    fn shows(&self, output: OutputId) -> bool {
        self.card.displays.shows(output)
    }

    fn shows_gone(&self) -> bool {
        self.card.displays.shows_gone()
    }

    fn brings_more(&self) -> bool {
        self.card.displays.bring_more()
    }

    fn is_away(&self) -> bool {
        self.card.displays.paused()
    }

    fn take_powered(&mut self) -> Vec<(OutputId, bool)> {
        self.card.displays.take_powered()
    }

    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError> {
        let Card { renderer, displays, .. } = &mut self.card;
        let last = displays.screens().find(|screen| screen.info.id == output).and_then(|screen| screen.last.as_ref());
        let frame = last.ok_or(BackendError::NoOutput(output))?;
        let mut copy = renderer.offscreen(frame.size)?;
        renderer.draw(frame, &mut copy)?;
        Ok(renderer.read(&mut copy)?)
    }

    fn refresh(&self, output: OutputId) -> Refresh {
        let screen = self.card.displays.screens().find(|screen| screen.info.id == output);
        let refresh = |screen: &Screen| {
            let period = screen.clock.period();
            if screen.varies() { Refresh::variable(period) } else { Refresh::fixed(period) }
        };
        screen.map_or(Refresh::Unknown, |screen| refresh(screen))
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, os::fd::AsRawFd};

    #[test]
    fn programs_get_no_file_where_the_kernel_does_not_do_it_at_once() {
        let file = File::open("/dev/null").unwrap();
        // SAFETY: both only read or write the flags of a file that is open.
        let flags = || unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
        assert_eq!(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) }, 0);
        assert_eq!(flags(), 0);
        super::each_file_is_kept().unwrap();
        assert_eq!(flags(), libc::FD_CLOEXEC);
    }
}
