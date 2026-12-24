//! What may wait in the kernel, away from the main thread. The `display` thread asks monitors what they are, sets modes and
//! switches displays off, one thing after the other. While it holds the kernel's locks for that, the frames of the displays
//! that stay go through a `flip` thread each. A thread lives as long as its piece of work.
//!
//! What a piece of work needs is handed over to it and comes back with [`Done`], so nothing is locked on this side.

use std::{
    io::ErrorKind,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use dwerg_render::Time;
use smithay::{
    backend::{
        allocator::{
            Format, Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, PlaneConfig, PlaneState,
            compositor::{DrmCompositor, FrameError},
            exporter::gbm::{GbmFramebufferExporter, NodeFilter},
        },
    },
    output::OutputModeSource,
    reexports::{
        calloop::channel::Sender,
        drm::{
            Device as _,
            control::{Device as _, Mode, connector, crtc, dumbbuffer::DumbBuffer, framebuffer},
        },
    },
    utils::{Clock, Monotonic, Rectangle, Size, Transform},
};

use crate::{
    monitor::{self, Monitor, Wish},
    vrr::{Display, Vrr},
};

/// What puts the pictures of one display on its planes. Each frame carries its number.
pub type Compositor = DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, u64, DrmDeviceFd>;

/// The formats a display's own buffers can have, the best one first.
const FORMATS: [Fourcc; 4] = [Fourcc::Xrgb8888, Fourcc::Xbgr8888, Fourcc::Argb8888, Fourcc::Abgr8888];

/// Something for the `display` thread.
pub enum Work {
    /// Asks what hangs on the connectors: on those that differ from what was known, or else on all.
    Look { card: DrmDeviceFd, known: Vec<(connector::Handle, bool)>, wishes: Vec<(String, Wish)> },
    /// Makes a display ready in one of these modes, the first the driver takes.
    Prepare(Box<Preparation>),
    /// Sets the mode, with a black picture.
    Light { connector: connector::Handle, compositor: Box<Compositor>, card: DrmDeviceFd },
    /// Switches a display off. Its black picture may still be seen, so that goes after it.
    PutOut { connector: connector::Handle, compositor: Option<Box<Compositor>>, black: Option<Black> },
}

/// What a display is made of.
pub struct Preparation {
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
    pub modes: Vec<Mode>,
    pub device: DrmDevice,
    pub gbm: GbmDevice<DrmDeviceFd>,
    pub formats: Vec<Format>,
    pub name: String,
    /// Its rate is variable all the time, if it can be.
    pub builtin: bool,
    /// Another display uses overlay planes, which it could do without.
    pub crowded: bool,
}

/// What became of it.
pub enum Done {
    /// With how long each took to answer.
    Looked(Vec<(connector::Handle, Option<Monitor>, Duration)>),
    Prepared {
        connector: connector::Handle,
        took: Duration,
        device: Box<DrmDevice>,
        compositor: Result<Box<(Compositor, Mode, Vrr)>, Refusal>,
    },
    /// The mode is set, or the driver has refused it. The time is what the kernel took.
    Lit {
        connector: connector::Handle,
        compositor: Box<Compositor>,
        result: Result<Black, Refusal>,
        took: Duration,
    },
    PutOut {
        connector: connector::Handle,
    },
    /// A frame of a display that stays was handed over by its `flip` thread.
    Flipped {
        connector: connector::Handle,
        compositor: Box<Compositor>,
        result: Result<(), Refusal>,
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

impl Work {
    /// Whether the kernel's modeset locks are taken by it.
    pub fn sets_modes(&self) -> bool {
        !matches!(self, Self::Look { .. })
    }

    /// Does it on a thread of its own.
    pub fn start(self, tell: Sender<Done>) -> std::io::Result<()> {
        std::thread::Builder::new().name("display".into()).spawn(move || drop(tell.send(self.run()))).map(drop)
    }

    fn run(self) -> Done {
        match self {
            Self::Look { card, known, wishes } => Done::Looked(look(&card, &known, &wishes)),
            Self::Prepare(what) => prepare(*what),
            Self::Light { connector, compositor, card } => {
                let began = now();
                if let Err(error) = monitor::without_hdr(&card, connector) {
                    tracing::warn!(%error, "what another session has left on a display stays");
                }
                let result = answer(&card, || light(&compositor, card.clone()));
                let took = now() - began;
                if let Err(Refusal::Taken) = result {
                    std::thread::sleep(AGAIN);
                }
                Done::Lit { connector, compositor, result, took }
            }
            Self::PutOut { connector, compositor, black } => {
                // Dropping it switches the pipe off and waits until the kernel has.
                drop(compositor);
                drop(black);
                Done::PutOut { connector }
            }
        }
    }
}

/// A black picture in ordinary memory, which every driver can show. The kernel clears it, so it costs the GPU and the main
/// thread nothing, and whatever a driver does with the picture that sets a mode, and for how long, nothing of the session is
/// seen in it.
pub struct Black {
    card: DrmDeviceFd,
    buffer: DumbBuffer,
    picture: framebuffer::Handle,
}

impl Black {
    fn new(card: DrmDeviceFd, (width, height): (u16, u16)) -> std::io::Result<Self> {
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

impl Drop for Black {
    fn drop(&mut self) {
        let _ = self.card.close_framebuffer(self.picture);
        let _ = self.card.destroy_dumb_buffer(self.buffer);
    }
}

fn light(compositor: &Compositor, card: DrmDeviceFd) -> Result<Black, String> {
    let surface = compositor.surface();
    let (width, height) = surface.pending_mode().size();
    let black = Black::new(card, (width, height)).map_err(|error| error.to_string())?;
    let (w, h) = (i32::from(width), i32::from(height));
    let config = PlaneConfig {
        src: Rectangle::from_size((f64::from(w), f64::from(h)).into()),
        dst: Rectangle::from_size((w, h).into()),
        transform: Transform::Normal,
        alpha: 1.,
        damage_clips: None,
        fb: black.picture,
        fence: None,
    };
    let plane = PlaneState { handle: surface.plane(), config: Some(config) };
    surface.commit([plane], true).map_err(|error| error.to_string())?;
    Ok(black)
}

/// Hands over the frame of a display that stays, while the `display` thread holds the kernel's locks.
pub fn flip(
    connector: connector::Handle,
    mut compositor: Box<Compositor>,
    number: u64,
    lock: Lock,
    tell: Sender<Done>,
) -> std::io::Result<()> {
    let drawn_under = lock.number();
    let work = move || {
        let began = now();
        let hand_over = || compositor.queue_frame(number).map_err(|error| Refusal::Driver(error.to_string()));
        let result = lock.pass(drawn_under, hand_over);
        drop(tell.send(Done::Flipped { connector, compositor, result, took: now() - began }));
    };
    std::thread::Builder::new().name("flip".into()).spawn(work).map(drop)
}

fn look(
    card: &DrmDeviceFd,
    known: &[(connector::Handle, bool)],
    wishes: &[(String, Wish)],
) -> Vec<(connector::Handle, Option<Monitor>, Duration)> {
    let now = match monitor::connected(card) {
        Ok(now) => now,
        Err(error) => {
            tracing::warn!(%error, "the connectors cannot be read");
            return Vec::new();
        }
    };
    let gone = known.iter().filter(|(old, was)| *was && !now.iter().any(|(new, _)| new == old)).map(|(old, _)| *old);
    let news: Vec<_> = now.iter().filter(|new| !known.contains(new)).map(|(connector, _)| *connector).collect();
    // The kernel said that something is different and not what, and some drivers only find out when they are asked.
    let ask = if news.is_empty() { now.iter().map(|(connector, _)| *connector).collect() } else { news };
    let wish = |name: &str| wishes.iter().find(|(other, _)| other == name).map(|(_, wish)| *wish);
    let probe = |connector| {
        let began = self::now();
        (connector, monitor::probe(card, connector, wish), self::now() - began)
    };
    gone.map(|connector| (connector, None, Duration::ZERO)).chain(ask.into_iter().map(probe)).collect()
}

fn prepare(what: Preparation) -> Done {
    let Preparation { connector, crtc, modes, mut device, gbm, formats, name, builtin, crowded } = what;
    let began = now();
    let card = device.device_fd().clone();
    let mut refused = Refusal::Driver("it has no mode".into());
    for mode in modes {
        match answer(&card, || compositor(&mut device, &gbm, &formats, connector, crtc, mode)) {
            Ok(mut compositor) => {
                let mut vrr = Vrr::new(builtin);
                vrr.sync(&name, &mut Display(&mut compositor, connector));
                return Done::Prepared {
                    connector,
                    took: now() - began,
                    device: Box::new(device),
                    compositor: Ok(Box::new((compositor, mode, vrr))),
                };
            }
            Err(Refusal::Taken) => {
                std::thread::sleep(AGAIN);
                refused = Refusal::Taken;
                break;
            }
            Err(error) => {
                tracing::warn!(?mode, ?error, "the driver does not take a mode");
                refused = if crowded { Refusal::Room } else { error };
                if crowded {
                    break;
                }
            }
        }
    }
    Done::Prepared { connector, took: now() - began, device: Box::new(device), compositor: Err(refused) }
}

fn compositor(
    device: &mut DrmDevice,
    gbm: &GbmDevice<DrmDeviceFd>,
    formats: &[Format],
    connector: connector::Handle,
    crtc: crtc::Handle,
    mode: Mode,
) -> Result<Compositor, String> {
    let surface = device.create_surface(crtc, mode, &[connector]).map_err(|error| error.to_string())?;
    let (width, height) = mode.size();
    let source = OutputModeSource::Static {
        size: Size::from((i32::from(width), i32::from(height))),
        scale: 1.0.into(),
        transform: Transform::Normal,
    };
    DrmCompositor::new(
        source,
        surface,
        None,
        GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        GbmFramebufferExporter::new(gbm.clone(), NodeFilter::All),
        FORMATS,
        formats.iter().copied(),
        device.cursor_size(),
        Some(gbm.clone()),
    )
    .map_err(|error: FrameError<_, _, _>| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
