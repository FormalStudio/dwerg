//! What may wait in the kernel, away from the main thread. The `display` thread asks monitors what they are, sets modes and
//! switches displays off, one thing after the other. While it holds the kernel's locks for that, the frames of the displays
//! that stay go through a `flip` thread each. Each card has a `display` thread of its own. A thread lives as long as its piece of work.
//!
//! What a piece of work needs is handed over to it and comes back with [`Done`], so nothing is locked on this side. It comes
//! back as well when the work breaks off, and where no thread can be started it is done on the main one.

use std::{
    io::ErrorKind,
    os::fd::OwnedFd,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use dwerg_comp::backend::BackendError;
use dwerg_render::{DeviceId, Time};
use rustix::{
    event::{PollFd, PollFlags, poll},
    time::Timespec,
};
use smithay::{
    backend::{
        allocator::{
            Allocator as _, Format, Fourcc,
            dmabuf::{AsDmabuf as _, Dmabuf},
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, PlaneConfig, PlaneState,
            compositor::{DrmCompositor, FrameError},
            exporter::gbm::{GbmFramebufferExporter, NodeFilter},
            gbm::{GbmFramebuffer, framebuffer_from_bo},
        },
        renderer::sync::SyncPoint,
    },
    output::OutputModeSource,
    reexports::{
        calloop::channel::Sender,
        drm::{
            Device as _,
            control::{AtomicCommitFlags, Device as _, Mode, connector, crtc, dumbbuffer::DumbBuffer, framebuffer},
        },
    },
    utils::{Clock, Monotonic, Rectangle, Transform},
};

use crate::{
    displays::Prepare,
    gpus::{self, Closing, Opened},
    monitor::{self, Found, Wish},
    sunlight::{Panel, TEN_BIT},
    takeover::{self, Left},
    trial::{self, Want, planes},
    vrr::{Display, Vrr},
};

/// What puts the pictures of one display on its planes. Each frame carries its number.
pub type Compositor = DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, u64, DrmDeviceFd>;

/// The formats a display's own buffers can have, the best one first.
pub const FORMATS: [Fourcc; 4] = [Fourcc::Xrgb8888, Fourcc::Xbgr8888, Fourcc::Argb8888, Fourcc::Abgr8888];

// With an overlay the Apple display controller can blend the X byte as alpha. AGX writes
// red there for XR24, so an opaque blue pixel becomes almost black when the cursor appears.
pub fn needs_alpha(code: Fourcc) -> bool {
    matches!(code, Fourcc::Xrgb8888 | Fourcc::Xbgr8888)
}

fn primary_formats(apple: bool, wide: bool) -> impl Iterator<Item = Fourcc> {
    let mut formats = FORMATS;
    if apple {
        formats.rotate_left(2);
    }
    TEN_BIT.into_iter().filter(move |_| wide).chain(formats)
}

/// Something for the `display` thread.
pub enum Work {
    /// Takes the card from another session, and clears away what that has left on the displays. With `takes_over` what is lit
    /// stays so.
    Clear { device: Box<DrmDevice>, takes_over: bool },
    /// Switches pipes off that another session has left lit, and that no display of this one gets.
    Free { card: DrmDeviceFd, pipes: Vec<crtc::Handle> },
    /// Asks what hangs on the connectors.
    Look {
        card: DrmDeviceFd,
        known: Vec<connector::Handle>,
        asked: Vec<connector::Handle>,
        short: Vec<connector::Handle>,
        wishes: Vec<(String, Wish)>,
    },
    /// Asks the driver whether it would have these displays together, unless something else speaks against them.
    Test { card: DrmDeviceFd, wants: Result<Vec<Want>, String> },
    /// Makes a display ready in the first mode the driver takes.
    Prepare(Box<Preparation>),
    /// Sets the mode, with a picture that was drawn for it or with a black one.
    Light {
        connector: connector::Handle,
        crtc: crtc::Handle,
        compositor: Box<Compositor>,
        card: DrmDeviceFd,
        first: Option<Drawn>,
        lock: Lock,
        panel: bool,
    },
    /// Switches the pipe of a display off that is lit again later.
    Darken {
        connector: connector::Handle,
        crtc: crtc::Handle,
        compositor: Box<Compositor>,
        card: DrmDeviceFd,
        restore: Option<Panel>,
    },
    /// Switches a display off that is gone. The picture its mode was set with may still be seen, so that
    /// goes after it.
    PutOut {
        crtc: crtc::Handle,
        compositor: Option<Box<Compositor>>,
        picture: Option<Picture>,
        card: DrmDeviceFd,
        restore: Option<Panel>,
    },
    /// Makes a card ready to draw and show on.
    Open { fd: DrmDeviceFd },
    /// Lets go of a card.
    Close(Box<Closing>),
}

/// What a display is made of.
pub struct Preparation {
    pub what: Box<Prepare>,
    pub device: Box<DrmDevice>,
    pub gbm: GbmDevice<DrmDeviceFd>,
    pub formats: Vec<Format>,
}

/// A display that is prepared.
pub struct Ready {
    pub compositor: Compositor,
    /// The place of its mode among those of its monitor.
    pub mode: usize,
    pub vrr: Vrr,
    pub panel: Option<Panel>,
}

/// What became of it. The time is what it took.
pub enum Done {
    Cleared {
        device: Box<DrmDevice>,
        /// With what stays lit.
        result: Result<Vec<Left>, Refusal>,
    },
    Freed {
        result: Result<(), Refusal>,
    },
    /// With how long each took to answer, and whether there are others to ask.
    Looked {
        found: Vec<(connector::Handle, Found, Duration)>,
        others: bool,
    },
    Tested {
        result: Result<(), Refusal>,
    },
    Prepared {
        from: Box<Preparation>,
        result: Result<Box<Ready>, Refusal>,
        took: Duration,
    },
    Lit {
        connector: connector::Handle,
        crtc: crtc::Handle,
        compositor: Box<Compositor>,
        result: Result<Picture, Refusal>,
        took: Duration,
    },
    Darkened {
        connector: connector::Handle,
        crtc: crtc::Handle,
        compositor: Box<Compositor>,
        result: Result<(), Refusal>,
        took: Duration,
    },
    PutOut {
        unrestored: Option<Panel>,
        result: Result<(), Refusal>,
    },
    Opened(Result<Box<Opened>, BackendError>),
    Closed {
        /// Nothing has it any more.
        is_free: bool,
    },
    /// A frame of a display that stays was handed over by its `flip` thread.
    Flipped {
        crtc: crtc::Handle,
        compositor: Box<Compositor>,
        result: Result<Option<(Drawn, Option<f32>)>, Refusal>,
        took: Duration,
    },
}

/// Why a display does not have what was asked for.
#[derive(Debug)]
pub enum Refusal {
    /// The card was not this session's. That is heard of late, and is over again before it is heard of at times.
    Taken,
    /// The other displays are to give up their overlay planes first.
    Room,
    /// The frame was drawn before the session was locked.
    Old,
    Driver(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Taken => f.write_str("another session has the card"),
            Self::Room => f.write_str("there is no room for it beside the others"),
            Self::Old => f.write_str("it is from before the lock"),
            Self::Driver(error) => f.write_str(error),
        }
    }
}

/// The number of the last lock. A frame that waits for another thread is handed over only if it was drawn after it.
#[derive(Clone, Default)]
pub struct Lock(Arc<AtomicU64>);

impl Lock {
    pub fn raise(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    pub fn number(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    /// Hands over what was drawn under this number. A lock that comes during the call is too late for this frame, and the
    /// call is slow just when another display is given a mode.
    fn pass<T>(&self, number: u64, hand_over: impl FnOnce() -> Result<T, Refusal>) -> Result<T, Refusal> {
        if self.number() == number { hand_over() } else { Err(Refusal::Old) }
    }
}

/// How long after the card was found to be another session's it is asked for again.
pub const AGAIN: Duration = Duration::from_millis(100);

/// Whether this session may set anything on the card.
pub fn ours(card: &DrmDeviceFd) -> bool {
    #[expect(
        deprecated,
        reason = "meant for clients; the kernel has no other question that only the card's owner may ask"
    )]
    let asked = card.generate_auth_token().and_then(|token| card.authenticate_auth_token(token));
    !asked.is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
}

/// What the driver says to something, and not what the kernel says to all who do not have the card.
fn answer<T>(card: &DrmDeviceFd, mut ask: impl FnMut() -> Result<T, String>) -> Result<T, Refusal> {
    // The second time is for a card that was away and is back.
    for last in [false, true] {
        match ask() {
            Ok(it) => return Ok(it),
            Err(_) if !ours(card) => return Err(Refusal::Taken),
            Err(error) if last => return Err(Refusal::Driver(error)),
            Err(_) => {}
        }
    }
    Err(Refusal::Taken)
}

/// The time now, as the kernel stamps flips.
pub fn now() -> Time {
    Time::from_start(Clock::<Monotonic>::new().now().into())
}

type Job = Box<dyn FnOnce() + Send>;

fn on_a_thread(name: &str) -> impl FnOnce(Job) -> std::io::Result<()> {
    move |job| std::thread::Builder::new().name(name.into()).spawn(job).map(drop)
}

/// Has a job done elsewhere, or here when that cannot be.
fn apart(job: Job, elsewhere: impl FnOnce(Job) -> std::io::Result<()>) {
    let run = |slot: &Mutex<Option<Job>>| {
        let job = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        job.into_iter().for_each(|job| job());
    };
    let slot = Arc::new(Mutex::new(Some(job)));
    let theirs = slot.clone();
    if let Err(error) = elsewhere(Box::new(move || run(&theirs))) {
        tracing::error!(%error, "no thread for the displays, so the main one waits for them");
        run(&slot);
    }
}

/// Does something with parts that are still there when it has broken off.
fn with_parts<P, T>(mut parts: P, act: impl FnOnce(&mut P) -> Result<T, Refusal>) -> (P, Result<T, Refusal>) {
    let result = catch_unwind(AssertUnwindSafe(|| act(&mut parts)));
    (parts, result.unwrap_or_else(|_| Err(Refusal::Driver("the thread for it has broken off".into()))))
}

/// The same, with some rest after it when the card was another session's, which may not have come through yet.
fn rested<P, T>(parts: P, act: impl FnOnce(&mut P) -> Result<T, Refusal>) -> (P, Result<T, Refusal>, Duration) {
    let began = now();
    let (parts, result) = with_parts(parts, act);
    let took = now() - began;
    if let Err(Refusal::Taken) = result {
        std::thread::sleep(AGAIN);
    }
    (parts, result, took)
}

impl Work {
    /// Does it on a thread of its own.
    pub fn start(self, device: DeviceId, tell: Sender<(DeviceId, Done)>) {
        apart(Box::new(move || drop(tell.send((device, self.run())))), on_a_thread("display"));
    }

    fn run(self) -> Done {
        match self {
            Self::Clear { device, takes_over } => {
                let (device, result, _) = rested(device, |device| clear(device, takes_over));
                Done::Cleared { device, result }
            }
            Self::Free { card, pipes } => {
                let free = || takeover::free(&card, &pipes).map_err(|error| error.to_string());
                let ((), result, _) = rested((), |()| answer(&card, free));
                Done::Freed { result }
            }
            Self::Look { card, known, asked, short, wishes } => {
                let (_, found) = with_parts((), |()| Ok(look(&card, &known, &asked, &short, &wishes)));
                let (found, others) = found.unwrap_or_default();
                Done::Looked { found, others }
            }
            Self::Test { card, wants } => {
                let ((), result) = with_parts((), |()| {
                    let wants = wants.map_err(Refusal::Driver)?;
                    if wants.is_empty() {
                        return Ok(());
                    }
                    #[cfg(feature = "test-control")]
                    trouble::test(&wants).map_err(Refusal::Driver)?;
                    let ask = |plain| answer(&card, || trial::ask(&card, &wants, plain).map_err(|it| it.to_string()));
                    match ask(false) {
                        Err(Refusal::Driver(_)) => ask(true),
                        answer => answer,
                    }
                });
                Done::Tested { result }
            }
            Self::Prepare(from) => {
                let (from, result, took) = rested(from, |from| prepare(from));
                Done::Prepared { from, result, took }
            }
            Self::Light { connector, crtc, compositor, card, mut first, lock, panel } => {
                first.iter().for_each(Drawn::wait);
                let (compositor, result, took) = rested(compositor, |compositor| {
                    // Whatever it showed before, its next frame counts on nothing.
                    if let Err(error) = compositor.reset_state() {
                        tracing::error!(%error, "the state of a display is not known");
                    }
                    if let Err(error) = monitor::reset(&card, connector, crtc) {
                        if panel {
                            return Err(if ours(&card) { Refusal::Driver(error.to_string()) } else { Refusal::Taken });
                        }
                        tracing::warn!(%error, "what was left on a display stays");
                    }
                    answer(&card, || light(compositor, card.clone(), &mut first, &lock))
                });
                Done::Lit { connector, crtc, compositor, result, took }
            }
            Self::Darken { connector, crtc, compositor, card, restore } => {
                let (compositor, result, took) = rested(compositor, |compositor| {
                    answer(&card, || {
                        #[cfg(feature = "test-control")]
                        trouble::darken()?;
                        compositor.clear().map_err(|error| error.to_string())?;
                        if let Some(panel) = restore
                            && let Err(error) = panel.restore(&card)
                        {
                            tracing::warn!(%error, "the dark panel kept its HDR metadata");
                        }
                        Ok(())
                    })
                });
                Done::Darkened { connector, crtc, compositor, result, took }
            }
            Self::PutOut { crtc, compositor, picture, card, restore } => {
                let (unrestored, result) = with_parts(restore, |pending| {
                    // Dropping it switches the pipe off and waits until the kernel has. It says nothing of a failure.
                    drop(compositor);
                    drop(picture);
                    match card.get_crtc(crtc) {
                        Ok(pipe) if pipe.mode().is_some() && !ours(&card) => Err(Refusal::Taken),
                        Ok(pipe) if pipe.mode().is_some() => Err(Refusal::Driver("its pipe is still on".into())),
                        _ => {
                            if let Some(panel) = restore {
                                // A dark pipe is safe to lock even if its colour properties need another reset.
                                match panel.restore(&card) {
                                    Ok(()) => *pending = None,
                                    Err(error) => tracing::warn!(%error, "the departing panel kept its HDR metadata"),
                                }
                            }
                            Ok(())
                        }
                    }
                });
                Done::PutOut { result, unrestored }
            }
            Self::Open { fd } => {
                let opened = catch_unwind(AssertUnwindSafe(|| gpus::open(fd).map(Box::new)));
                let broken = |_| Err(BackendError::Unavailable("the thread for it has broken off".into()));
                Done::Opened(opened.unwrap_or_else(broken))
            }
            Self::Close(card) => Done::Closed { is_free: card.finish() },
        }
    }
}

fn clear(device: &mut DrmDevice, takes_over: bool) -> Result<Vec<Left>, Refusal> {
    let card = device.device_fd().clone();
    if takes_over {
        let ready = if device.is_active() { Ok(()) } else { device.activate(false) };
        let left = ready.map_err(|error| error.to_string());
        match left.and_then(|()| takeover::take(&card).map_err(|error| error.to_string())) {
            Ok(left) => return Ok(left),
            Err(error) => tracing::info!(%error, "nothing of another session stays lit"),
        }
    }
    let cleared = if device.is_active() { device.reset_state() } else { device.activate(true) };
    if let Err(error) = cleared {
        return Err(if ours(&card) { Refusal::Driver(error.to_string()) } else { Refusal::Taken });
    }
    Ok(Vec::new())
}

/// What a mode is set with. The kernel has it until the next picture is seen.
#[expect(dead_code, reason = "each is only kept")]
pub enum Picture {
    Black(Black),
    Drawn(Drawn),
}

/// The first picture of a display that comes, in a buffer like its own.
pub struct Drawn {
    picture: GbmFramebuffer,
    /// Reached when the GPU is done with it.
    fence: Option<OwnedFd>,
    drawn_under: u64,
}

impl Drawn {
    /// Has it drawn into a new buffer.
    pub fn new<E: std::error::Error + 'static>(
        compositor: &Compositor,
        card: &DrmDeviceFd,
        gbm: &GbmDevice<DrmDeviceFd>,
        lock: &Lock,
        (width, height): (i32, i32),
        draw: impl FnOnce(&mut Dmabuf) -> Result<SyncPoint, E>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let drawn_under = lock.number();
        let mut buffers = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let buffer = buffers.create_buffer(width as u32, height as u32, compositor.format(), compositor.modifiers())?;
        let sync = draw(&mut buffer.export()?)?;
        let fence = sync.export();
        if fence.is_none() {
            sync.wait().map_err(|_| "the wait for the GPU was interrupted")?;
        }
        let picture = framebuffer_from_bo(card, &buffer, true)?;
        Ok(Self { picture, fence, drawn_under })
    }

    /// Another handle of what says when the GPU is done with it, unless it is.
    pub fn fence(&self) -> Option<OwnedFd> {
        self.fence.as_ref()?.try_clone().ok()
    }

    /// Waits for the GPU, before the kernel's locks are taken that other displays need for their frames.
    fn wait(&self) {
        let Some(fence) = &self.fence else { return };
        let mut fences = [PollFd::new(fence, PollFlags::IN)];
        if !matches!(poll(&mut fences, Some(&HANGS)), Ok(1)) {
            tracing::warn!("the GPU is not done with the first picture of a display");
        }
    }
}

/// How long the GPU may take for the first picture of a display. The kernel waits for it as well where it can.
const HANGS: Timespec = Timespec { tv_sec: 1, tv_nsec: 0 };

/// A black picture in ordinary memory, which every driver can show. The kernel clears it, so it costs the GPU and the main
/// thread nothing. A mode that is set anew under a picture of the session is set with this: whatever a driver does with it, and
/// for how long, nothing of the session is seen in it.
pub struct Black {
    card: DrmDeviceFd,
    buffer: DumbBuffer,
    picture: framebuffer::Handle,
}

impl Black {
    pub fn new(card: DrmDeviceFd, (width, height): (u16, u16)) -> std::io::Result<Self> {
        let buffer = card.create_dumb_buffer((width.into(), height.into()), Fourcc::Xrgb8888, 32)?;
        match card.add_framebuffer(&buffer, 24, 32) {
            Ok(picture) => Ok(Self { card, buffer, picture }),
            Err(error) => {
                let _ = card.destroy_dumb_buffer(buffer);
                Err(error)
            }
        }
    }
}

impl Black {
    pub fn picture(&self) -> framebuffer::Handle {
        self.picture
    }
}

impl Drop for Black {
    fn drop(&mut self) {
        let _ = self.card.close_framebuffer(self.picture);
        let _ = self.card.destroy_dumb_buffer(self.buffer);
    }
}

/// What was drawn is tried once. If the driver does not take that, or the session was locked since, it is black.
fn light(
    compositor: &Compositor,
    card: DrmDeviceFd,
    first: &mut Option<Drawn>,
    lock: &Lock,
) -> Result<Picture, String> {
    let surface = compositor.surface();
    #[cfg(feature = "test-control")]
    trouble::light(&card, surface.pending_connectors(), surface.pending_mode())?;
    let (width, height) = surface.pending_mode().size();
    let (picture, fb) = match first.take().filter(|drawn| drawn.drawn_under == lock.number()) {
        Some(drawn) => {
            let fb = *drawn.picture.as_ref();
            (Picture::Drawn(drawn), fb)
        }
        None => {
            let black = Black::new(card, (width, height)).map_err(|error| error.to_string())?;
            let fb = black.picture;
            (Picture::Black(black), fb)
        }
    };
    let (w, h) = (i32::from(width), i32::from(height));
    let config = PlaneConfig {
        src: Rectangle::from_size((f64::from(w), f64::from(h)).into()),
        dst: Rectangle::from_size((w, h).into()),
        transform: Transform::Normal,
        alpha: 1.,
        damage_clips: None,
        fb,
        fence: None,
    };
    // What another session has on more planes goes with its picture.
    let more = planes(surface.device_fd()).map_err(|error| error.to_string())?;
    let more = more.into_iter().filter(|plane| plane.now == Some(surface.crtc()) && plane.handle != surface.plane());
    let more = more.map(|plane| PlaneState { handle: plane.handle, config: None });
    let own = PlaneState { handle: surface.plane(), config: Some(config) };
    surface.commit(more.chain([own]), true).map_err(|error| error.to_string())?;
    Ok(picture)
}

/// A swapchain frame or a separately drawn one that changes the panel's colour space.
pub enum Flip {
    Frame(u64),
    Colour { card: DrmDeviceFd, panel: Panel, picture: Drawn, white: Option<f32> },
}

/// Hands over a frame when a call to the driver can take a long time.
pub fn flip(
    device: DeviceId,
    crtc: crtc::Handle,
    compositor: Box<Compositor>,
    flip: Flip,
    lock: Lock,
    tell: Sender<(DeviceId, Done)>,
) {
    let drawn_under = lock.number();
    let work = move || {
        let began = now();
        let (compositor, result) = with_parts(compositor, |compositor| {
            if let Flip::Colour { picture, .. } = &flip {
                picture.wait();
            }
            lock.pass(drawn_under, || {
                #[cfg(feature = "test-control")]
                trouble::frame().map_err(Refusal::Driver)?;
                match flip {
                    Flip::Frame(number) => {
                        compositor.queue_frame(number).map_err(|error| Refusal::Driver(error.to_string()))?;
                        Ok(None)
                    }
                    Flip::Colour { card, panel, picture, white } => {
                        compositor.reset_state().map_err(|error| Refusal::Driver(error.to_string()))?;
                        compositor.reset_buffer_ages();
                        let mode = compositor.surface().pending_mode();
                        let fb = *picture.picture.as_ref();
                        let request = trial::colour(&card, panel, crtc, compositor.plane(), mode, fb, white.is_some())
                            .map_err(|error| Refusal::Driver(error.to_string()))?;
                        lock.pass(drawn_under, || {
                            // Only after it was asked again whether the session was locked during the test.
                            request
                                .commit(AtomicCommitFlags::ALLOW_MODESET | AtomicCommitFlags::PAGE_FLIP_EVENT)
                                .map_err(|error| Refusal::Driver(error.to_string()))
                        })?;
                        Ok(Some((picture, white)))
                    }
                }
            })
        });
        drop(tell.send((device, Done::Flipped { crtc, compositor, result, took: now() - began })));
    };
    apart(Box::new(work), on_a_thread("flip"));
}

fn look(
    card: &DrmDeviceFd,
    known: &[connector::Handle],
    asked: &[connector::Handle],
    short: &[connector::Handle],
    wishes: &[(String, Wish)],
) -> (Vec<(connector::Handle, Found, Duration)>, bool) {
    let now = match monitor::connected(card) {
        Ok(now) => now,
        Err(error) => {
            tracing::warn!(%error, "the connectors cannot be read");
            return Default::default();
        }
    };
    let gone = known.iter().filter(|old| !now.contains(old)).map(|old| (*old, Found::Nothing, Duration::ZERO));
    let (ask, others) = monitor::to_ask(&now, known, asked);
    let wish = |name: &str| wishes.iter().find(|(other, _)| other == name).map(|(_, wish)| *wish);
    let probe = |connector| {
        let began = self::now();
        let found = monitor::probe(card, connector, wish, short.contains(&connector));
        #[cfg(feature = "test-control")]
        let found = trouble::hidden(found);
        (connector, found, self::now() - began)
    };
    (gone.chain(ask.into_iter().map(probe)).collect(), others)
}

/// The names of the displays that would be lit on a card. It needs no seat and lights nothing.
#[cfg(feature = "test-control")]
pub fn would_light(card: &std::path::Path) -> std::io::Result<Vec<String>> {
    let file = std::fs::File::options().read(true).write(true).open(card)?;
    let card = DrmDeviceFd::new(smithay::utils::DeviceFd::from(std::os::fd::OwnedFd::from(file)));
    let name = |(_, found, _)| if let Found::Monitor(monitor) = found { Some(monitor.name) } else { None };
    Ok(look(&card, &[], &[], &[], &[]).0.into_iter().filter_map(name).collect())
}

fn prepare(from: &mut Preparation) -> Result<Box<Ready>, Refusal> {
    let Preparation { what, device, gbm, formats } = from;
    let card = device.device_fd().clone();
    let panel = Panel::find(&card, what.connector, &what.monitor);
    let mut refused = Refusal::Driver("it has no mode".into());
    for (place, mode) in what.monitor.modes.iter().enumerate().skip(what.first) {
        match answer(&card, || compositor(device, gbm, formats, what.connector, what.crtc, *mode, panel.is_some())) {
            Ok(mut compositor) => {
                let mut vrr = Vrr::new(what.vary);
                vrr.sync(&what.monitor.name, now(), &mut Display(&mut compositor, what.connector, false));
                return Ok(Box::new(Ready { compositor, mode: place, vrr, panel }));
            }
            Err(Refusal::Taken) => return Err(Refusal::Taken),
            Err(error) => {
                tracing::warn!(?mode, ?error, "the driver does not take a mode");
                if what.crowded {
                    return Err(Refusal::Room);
                }
                refused = error;
                if what.beside {
                    break;
                }
            }
        }
    }
    Err(refused)
}

/// What a display's compositor has to know of it: the size of its mode, and how it is turned.
pub fn mode_source(size: (i32, i32), transform: Transform) -> OutputModeSource {
    OutputModeSource::Static { size: size.into(), scale: 1.0.into(), transform }
}

fn compositor(
    device: &mut DrmDevice,
    gbm: &GbmDevice<DrmDeviceFd>,
    formats: &[Format],
    connector: connector::Handle,
    crtc: crtc::Handle,
    mode: Mode,
    wide: bool,
) -> Result<Compositor, String> {
    let surface = device.create_surface(crtc, mode, &[connector]).map_err(|error| error.to_string())?;
    let (width, height) = mode.size();
    DrmCompositor::new(
        mode_source((width.into(), height.into()), Transform::Normal),
        surface,
        None,
        GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        GbmFramebufferExporter::new(gbm.clone(), NodeFilter::All),
        primary_formats(crate::driver(device.device_fd()) == "apple", wide),
        formats.iter().copied(),
        device.cursor_size(),
        Some(gbm.clone()),
    )
    .map_err(|error: FrameError<_, _, _>| error.to_string())
}

/// What a test has a driver do, by `DWERG_TROUBLE`: `slow=300` for as many milliseconds that each mode set takes, and
/// `refuse=1920x1080` for a size that passes the test and fails when it is set, `doubt=1920x1080` for one that does not pass
/// that of a whole set, or `refuse=off` for a pipe that stays on, and `only=eDP-1` for a room in which no other display may be
/// lit. `link=bad` is for a link that has failed while there is a file of that name in the runtime directory, and `frames=bad`
/// for frames that are refused for as long. A mode set takes the file away. `gpu=bad` is for a GPU that can neither be used nor
/// be left to a thread to close while there is that file.
#[cfg(feature = "test-control")]
pub mod trouble {
    use std::{path::PathBuf, time::Duration};

    use smithay::{
        backend::drm::DrmDeviceFd,
        reexports::drm::control::{Device as _, Mode, connector},
    };

    use crate::{monitor::Found, trial::Want};

    fn planted() -> Vec<(String, String)> {
        let text = std::env::var("DWERG_TROUBLE").unwrap_or_default();
        text.split(',').filter_map(|part| part.split_once('=').map(|(what, how)| (what.into(), how.into()))).collect()
    }

    fn only() -> Option<String> {
        planted().into_iter().find(|(what, _)| what == "only").map(|(_, name)| name)
    }

    fn bad(part: &str) -> Option<PathBuf> {
        let (_, name) = planted().into_iter().find(|(what, _)| what == part)?;
        Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(name)).filter(|path| path.exists())
    }

    pub fn hidden(mut found: Found) -> Found {
        if let Found::Monitor(monitor) = &mut found {
            monitor.link_failed |= bad("link").is_some();
        }
        match (&found, only()) {
            (Found::Monitor(monitor), Some(name)) if monitor.name != name => Found::NoDesktop,
            _ => found,
        }
    }

    pub fn frame() -> Result<(), String> {
        if bad("frames").is_some() { Err("a test wants to see this".into()) } else { Ok(()) }
    }

    pub fn gpu() -> Result<(), String> {
        if bad("gpu").is_some() { Err("a test wants to see this".into()) } else { Ok(()) }
    }

    pub fn darken() -> Result<(), String> {
        let refused = planted().iter().any(|(what, how)| what == "refuse" && how == "off");
        if refused { Err("a test wants to see this".into()) } else { Ok(()) }
    }

    pub fn test(wants: &[Want]) -> Result<(), String> {
        let doubted = |mode: Mode| {
            let (width, height) = mode.size();
            planted().iter().any(|(what, how)| what == "doubt" && *how == format!("{width}x{height}"))
        };
        let doubted = wants.iter().filter_map(|want| want.mode).any(|(_, mode)| doubted(mode));
        if doubted { Err("a test wants to see this".into()) } else { Ok(()) }
    }

    /// Ends the process when a display is about to be lit that may not be.
    pub fn light(
        card: &DrmDeviceFd,
        connectors: impl IntoIterator<Item = connector::Handle>,
        mode: Mode,
    ) -> Result<(), String> {
        let name = |connector: connector::Handle| {
            let info = card.get_connector(connector, false).ok()?;
            Some(format!("{}-{}", info.interface().as_str(), info.interface_id()))
        };
        if let Some(only) = only()
            && let Some(other) = connectors.into_iter().map(name).find(|name| name.as_ref() != Some(&only))
        {
            tracing::error!(?other, only, "a display that has to stay dark was about to be lit");
            std::process::abort();
        }
        ["link", "frames"].into_iter().filter_map(bad).for_each(|path| drop(std::fs::remove_file(path)));
        for (what, how) in planted() {
            let (width, height) = mode.size();
            match what.as_str() {
                "slow" => std::thread::sleep(Duration::from_millis(how.parse().unwrap_or_default())),
                "refuse" if how == format!("{width}x{height}") => return Err("a test wants to see this".into()),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_prefers_explicit_alpha_before_either_eight_bit_x_format() {
        use Fourcc::*;
        assert_eq!(primary_formats(false, false).collect::<Vec<_>>(), FORMATS);
        let apple = primary_formats(true, false).collect::<Vec<_>>();
        assert_eq!(apple, [Argb8888, Abgr8888, Xrgb8888, Xbgr8888]);
        assert_eq!(primary_formats(true, true).next(), Some(Xrgb2101010));
        assert_eq!(apple.into_iter().filter(|code| needs_alpha(*code)).collect::<Vec<_>>(), [Xrgb8888, Xbgr8888]);
        assert!(!needs_alpha(Xrgb2101010));
    }

    #[test]
    fn what_breaks_off_gives_its_parts_back() {
        let (parts, result) = with_parts(vec![1], |parts| -> Result<(), Refusal> {
            parts.push(2);
            std::panic::panic_any("a test wants to see this")
        });
        assert_eq!(parts, [1, 2]);
        assert!(matches!(result, Err(Refusal::Driver(_))));
    }

    #[test]
    fn work_is_done_once_with_a_thread_and_without_one() {
        let done = Arc::new(AtomicU64::new(0));
        let job = || {
            let done = done.clone();
            Box::new(move || {
                done.fetch_add(1, Ordering::SeqCst);
            }) as Job
        };
        apart(job(), |_| Err(std::io::Error::other("no thread")));
        assert_eq!(done.load(Ordering::SeqCst), 1);
        apart(job(), |job| {
            job();
            Ok(())
        });
        assert_eq!(done.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn nothing_from_before_the_lock_is_handed_over() {
        let lock = Lock::default();
        let before = lock.number();
        assert!(lock.pass(before, || Ok(())).is_ok());
        lock.raise();
        assert!(matches!(lock.pass(before, || Ok(())), Err(Refusal::Old)));
        assert!(lock.pass(lock.number(), || Ok(())).is_ok());
    }
}
