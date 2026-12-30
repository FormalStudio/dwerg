//! The cards of the seat: which there are, which one apps draw with, and what it takes to open one and to close it.
//!
//! The first one is open for as long as the session lasts. Another one is opened when something is connected to it and closed
//! when nothing has been for a while. Each time it is a new [`DeviceId`], so that nothing made on the last one can be used.

use std::{
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use dwerg_comp::{backend::BackendError, surface::Buffers};
use dwerg_render::{DeviceId, REHEARSAL, Renderer};
use rustix::{
    fs::{Dev, OFlags},
    io::Errno,
};
use smithay::backend::{
    allocator::{
        Allocator as _, Format, Modifier,
        dmabuf::AsDmabuf as _,
        format::FormatSet,
        gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
    },
    drm::{DrmDevice, DrmDeviceFd, DrmDeviceNotifier},
    egl::{EGLContext, EGLDevice, EGLDisplay, context::ContextPriority},
    renderer::{ImportDma as _, gles::GlesRenderer},
    session::{AsErrno as _, Session as _, libseat::LibSeatSession},
    udev,
};

use crate::work::{FORMATS, ours};

/// The one that apps draw with.
pub const MAIN: DeviceId = DeviceId(0);

/// How long a card stays open without a display. Longer than a display that is lost is waited for.
pub const KEEP: Duration = Duration::from_secs(10);

/// A card of the seat, open or not.
pub struct Place {
    pub path: PathBuf,
    pub id: Dev,
    /// Whether it is part of the processor, which has no bus for it or the first one.
    pub integrated: bool,
    pub now: Now,
    /// Whether it is in the machine.
    pub there: bool,
    /// What it was open as when it was taken out. It can be back before that is closed.
    pub lost: Option<DeviceId>,
    /// The file that the seat has opened, for as long as it is to know of that. All work is done with a copy of it, so it can go
    /// back whoever still has one.
    pub seat: Option<OwnedFd>,
    /// Another program has it, and that was said.
    pub waits: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    Closed,
    /// A thread opens it, or closes it. The seat gives it to nobody twice.
    Away(DeviceId),
    Open(DeviceId),
}

impl Place {
    /// None if there is nothing at this path.
    pub fn new(path: PathBuf) -> Option<Self> {
        let id = rustix::fs::stat(&path).ok()?.st_rdev;
        let integrated = is_integrated(&path);
        Some(Self { path, id, integrated, now: Now::Closed, there: true, lost: None, seat: None, waits: false })
    }

    /// Whether something hangs on it, by what the kernel saw last. That does not wake it. What the kernel did not look for yet
    /// may be there.
    pub fn has_display(&self) -> bool {
        let status = |connector: PathBuf| std::fs::read_to_string(connector.join("status")).unwrap_or_default();
        connectors(&self.path).into_iter().any(|connector| matches!(status(connector).trim(), "connected" | "unknown"))
    }

    /// Another program has it.
    pub fn found_busy(&mut self) {
        if !std::mem::replace(&mut self.waits, true) {
            tracing::info!(path = %self.path.display(), "another program has a GPU, which is asked for until it lets go of it");
        }
    }

    /// Whether the text of the terminals is on its displays, so that something else is seen there when the session goes.
    pub fn has_console(&self) -> bool {
        sysfs(&self.path).join("device/graphics/fb0").exists()
    }
}

fn is_integrated(card: &Path) -> bool {
    let device = sysfs(card).join("device");
    let is_pci = std::fs::read_link(device.join("subsystem")).is_ok_and(|bus| bus.ends_with("pci"));
    let place = std::fs::canonicalize(device).unwrap_or_default();
    !is_pci || place.file_name().and_then(|name| name.to_str()?.split(':').nth(1)) == Some("00")
}

fn sysfs(card: &Path) -> PathBuf {
    Path::new("/sys/class/drm").join(card.file_name().unwrap_or_default())
}

fn connectors(card: &Path) -> Vec<PathBuf> {
    let name = card.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let all = std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
    let own = all.filter(|entry| entry.file_name().to_string_lossy().starts_with(&format!("{name}-")));
    own.map(|entry| entry.path()).collect()
}

/// The only cards that may be used, if a test says so.
fn named() -> Option<Vec<PathBuf>> {
    let all = std::env::var("DWERG_GPU").ok()?;
    Some(all.split(',').map(PathBuf::from).collect())
}

/// Whether a card that has come can be used.
pub fn may_use(path: &Path) -> bool {
    named().is_none_or(|named| named.iter().any(|named| named == path))
}

/// All cards that can show something, the one that apps are to draw with first: one that is part of the processor, or else
/// the one that the firmware chose.
pub fn find(seat: &str) -> Vec<Place> {
    if let Some(named) = named() {
        return named.into_iter().filter_map(Place::new).collect();
    }
    let first = udev::primary_gpu(seat).ok().flatten();
    let mut all = udev::all_gpus(seat).unwrap_or_default();
    all.retain(|path| !connectors(path).is_empty());
    let mut all: Vec<_> = all.into_iter().filter_map(Place::new).collect();
    all.sort_by_key(|place| (!place.integrated, Some(&place.path) != first.as_ref()));
    all
}

/// Why the seat gives no card.
#[derive(Debug)]
pub enum Untaken {
    /// Another program shows something on it, such as the one that is seen while the machine starts. It will let go of it.
    Busy,
    Failed(String),
}

impl std::fmt::Display for Untaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "another program shows something on it",
            Self::Failed(error) => error,
        })
    }
}

/// Has the seat give a card. The right to show something comes with the file or never: the seat asks the kernel for it when it
/// opens one and when the session gets the seat, and says nothing when it was refused.
pub fn take(session: &mut LibSeatSession, path: &Path) -> Result<(OwnedFd, DrmDeviceFd), Untaken> {
    let failed = |error: &dyn std::fmt::Display| Untaken::Failed(error.to_string());
    let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
    let seat = session.open(path, flags).map_err(|error| match error.as_errno() {
        Some(errno) if errno == Errno::BUSY.raw_os_error() => Untaken::Busy,
        _ => failed(&error),
    })?;
    let taken = seat.try_clone().map(|fd| DrmDeviceFd::new(fd.into())).map_err(|error| failed(&error));
    let taken = taken.and_then(|fd| if session.is_active() && !ours(&fd) { Err(Untaken::Busy) } else { Ok(fd) });
    match taken {
        Ok(fd) => Ok((seat, fd)),
        Err(error) => {
            give_back(session, seat);
            Err(error)
        }
    }
}

/// The seat closes a card.
pub fn give_back(session: &mut LibSeatSession, seat: OwnedFd) {
    if let Err(error) = session.close(seat) {
        tracing::warn!(%error, "the seat keeps a GPU that is closed");
    }
}

/// The part of an open card that shows something. It comes anew with each file that the seat gives.
pub struct Shows {
    pub fd: DrmDeviceFd,
    pub id: Dev,
    pub device: Box<DrmDevice>,
    pub flips: DrmDeviceNotifier,
    pub gbm: GbmDevice<DrmDeviceFd>,
}

fn failed(what: &str, error: &dyn std::fmt::Display) -> BackendError {
    BackendError::Unavailable(format!("{what}: {error}"))
}

pub fn shows(fd: DrmDeviceFd) -> Result<Shows, BackendError> {
    let (device, flips) = DrmDevice::new(fd.clone(), false).map_err(|e| failed("the GPU", &e))?;
    if !device.is_atomic() {
        return Err(failed("the GPU", &"its driver has no atomic commits"));
    }
    let gbm = GbmDevice::new(fd.clone()).map_err(|e| failed("GBM", &e))?;
    Ok(Shows { fd, id: device.device_id(), device: Box::new(device), flips, gbm })
}

/// What an open card is made of.
pub struct Opened {
    pub shows: Shows,
    pub formats: Vec<Format>,
    /// What clients draw with: its render node, or the card where there is none.
    pub node: Dev,
    /// What the renderer reads.
    pub readable: FormatSet,
    pub renderer: Moved,
}

/// A renderer on its way to another thread.
pub struct Moved(Renderer);

// SAFETY: `new` has let go of the context, so it is current on no thread, and it is current on the next one that draws. All that
// the renderer shares inside of itself moves with it, for nothing else has a part of it yet, or any more.
unsafe impl Send for Moved {}

impl Moved {
    /// Nothing else may have a part of it.
    pub fn new(mut renderer: Renderer) -> Result<Self, String> {
        renderer.gles().egl_context().unbind().map_err(|error| error.to_string())?;
        Ok(Self(renderer))
    }

    pub fn arrive(self) -> Renderer {
        self.0
    }
}

/// Makes all that is needed to draw and show on a card. It takes as long as its driver does to wake it and to compile the
/// shaders.
pub fn open(fd: DrmDeviceFd) -> Result<Opened, BackendError> {
    let shows = shows(fd)?;
    let gbm = &shows.gbm;
    // SAFETY: no other display is made from this device, and Smithay keeps it as long as the context.
    let display = unsafe { EGLDisplay::new(gbm.clone()) }.map_err(|e| failed("EGL", &e))?;
    let context = EGLContext::new_with_priority(&display, ContextPriority::High).map_err(|e| failed("EGL", &e))?;
    let formats: Vec<_> = context.dmabuf_render_formats().iter().copied().collect();
    // SAFETY: the context is new, so it is current on no other thread.
    let gles = unsafe { GlesRenderer::new(context) }.map_err(|e| failed("GLES", &e))?;
    let readable = gles.dmabuf_formats();
    let render_node =
        EGLDevice::device_for_display(&display).ok().and_then(|it| it.try_get_render_node().ok().flatten());
    let mut renderer = Renderer::new(gles)?;
    if let Err(error) = rehearse(&mut renderer, gbm, &formats) {
        tracing::warn!(%error, "the first of each kind of picture will take longer to draw");
    }
    Ok(Opened {
        formats,
        node: render_node.map_or(shows.id, |node| node.dev_id()),
        readable,
        renderer: Moved::new(renderer).map_err(|e| failed("EGL", &e))?,
        shows,
    })
}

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

/// Makes buffers for the copies between two cards. It has a device of GBM's of its own, since it is used on another thread.
pub fn buffers(fd: DrmDeviceFd) -> Buffers {
    let mut own = None;
    Box::new(move |(width, height), format| {
        let device = match own.take() {
            Some(device) => device,
            None => GbmDevice::new(fd.clone()).map_err(|error| error.to_string())?,
        };
        let device = own.insert(device);
        let mut usage = GbmBufferFlags::RENDERING;
        usage.set(GbmBufferFlags::LINEAR, format.modifier == Modifier::Linear);
        let (width, height) = (width.unsigned_abs(), height.unsigned_abs());
        let buffer = GbmAllocator::new(device.clone(), usage)
            .create_buffer(width, height, format.code, &[format.modifier])
            .map_err(|error| error.to_string())?;
        buffer.export().map_err(|error| error.to_string())
    })
}

/// How long a card that is closed waits for the other thread that draws with it.
const PATIENCE: Duration = Duration::from_secs(2);

/// What is left of a card that is closed.
pub struct Closing {
    pub fd: DrmDeviceFd,
    /// The file it was drawn with.
    pub drawn: DrmDeviceFd,
    pub device: Option<Box<DrmDevice>>,
    pub gbm: GbmDevice<DrmDeviceFd>,
    /// None if it is gone already.
    pub renderer: Option<Moved>,
}

impl Closing {
    /// Lets go of everything, and waits until the thread for large pictures has let go of it too. Says whether it has.
    pub fn finish(self) -> bool {
        let Self { fd, drawn, device, gbm, renderer } = self;
        drop(renderer.map(Moved::arrive));
        drop(gbm);
        // One that is not paused sets what was on the card before the session.
        if let Some(mut device) = device {
            device.pause();
        }
        let mut file = fd.device_fd();
        drop((fd, drawn));
        let until = Instant::now() + PATIENCE;
        loop {
            match TryInto::<OwnedFd>::try_into(file) {
                Ok(_) => return true,
                Err(_) if Instant::now() >= until => return false,
                Err(still) => file = still,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
