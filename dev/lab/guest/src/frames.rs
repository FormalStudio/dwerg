//! Watches what reaches the screen, from outside either desktop.
//!
//! The kernel reports every completed flip through the `drm_vblank_event_delivered` tracepoint, with
//! the time the display took the frame. After each one the scanout buffer is read back, so a frame
//! that changed nothing visible is told apart from one that did. Cursor movement does not count: the
//! cursor is a plane of its own and leaves the primary buffer alone.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::clock;
#[cfg(target_env = "gnu")]
use crate::gpu::{Buffer, Gpu, Plane};
#[cfg(target_env = "gnu")]
use std::{cell::OnceCell, path::PathBuf};

const TRACE: &str = "/sys/kernel/tracing/instances/lab";
/// Rows compared for changes: one in this many. Anything the desktops draw is taller than this.
const ROW_STEP: usize = 8;
/// A recording keeps one pixel in this many, each way.
pub const RECORD_STEP: usize = 4;

const fn iowr(nr: u32, size: usize) -> libc::c_ulong {
    ((3 << 30) | ((size as u32) << 16) | (0x64 << 8) | nr) as libc::c_ulong
}

#[repr(C)]
#[derive(Default)]
struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync: [u16; 2],
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync: [u16; 2],
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct GetCrtc {
    connectors: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

#[repr(C)]
#[derive(Default)]
struct Resources {
    ptrs: [u64; 4],
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    size: [u32; 4],
}

#[repr(C)]
#[derive(Default)]
struct GetFb2 {
    fb_id: u32,
    width: u32,
    height: u32,
    format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifier: [u64; 4],
}

#[repr(C)]
#[derive(Default)]
struct MapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

/// What reads a card's buffers.
enum Reader {
    /// They are ordinary memory: a virtual card without a GPU behind it.
    Map,
    /// The GPU that drew them. Set up at the first use, because it then belongs to that thread.
    #[cfg(target_env = "gnu")]
    Gpu(PathBuf, OnceCell<Box<Gpu>>),
}

struct Card {
    file: File,
    reader: Reader,
}

// SAFETY: a card is handed to its thread before its reader is set up, and stays there.
unsafe impl Send for Card {}

impl Card {
    /// Every graphics card, in the kernel's order.
    fn all() -> io::Result<Vec<Self>> {
        let mut paths: Vec<_> = fs::read_dir("/dev/dri")?.flatten().map(|e| e.path()).collect();
        paths.retain(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("card")));
        paths.sort();
        paths.iter().map(|p| Self::open(p)).collect()
    }

    fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        // Whoever opens a card nobody holds becomes its master and would keep the desktop off it.
        // SAFETY: DROP_MASTER takes no argument.
        unsafe { libc::ioctl(file.as_raw_fd(), 0x641f) };
        let mut card = Self { file, reader: Reader::Map };
        let mut answer = 0i32;
        // VIRTGPU_GETPARAM of VIRTGPU_PARAM_3D_FEATURES, which only a virtio card knows.
        let virtio = card.call(0x43, &mut [1u64, &raw mut answer as u64]).is_ok();
        if !virtio || answer != 0 {
            card.reader = Reader::gpu(path)?;
        }
        Ok(card)
    }

    fn call<T>(&self, nr: u32, arg: &mut T) -> io::Result<()> {
        // SAFETY: the request encodes the size of the structure it is given.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), iowr(nr, size_of::<T>()) as _, arg as *mut T) };
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    fn crtcs(&self) -> io::Result<Vec<u32>> {
        let mut ids = [0u32; 16];
        let mut res = Resources { count_crtcs: ids.len() as u32, ..Default::default() };
        res.ptrs[1] = ids.as_mut_ptr() as u64;
        self.call(0xA0, &mut res)?;
        Ok(ids[..res.count_crtcs as usize].to_vec())
    }

    fn crtc(&self, id: u32) -> io::Result<GetCrtc> {
        let mut c = GetCrtc { crtc_id: id, ..Default::default() };
        self.call(0xA1, &mut c)?;
        Ok(c)
    }

    /// The buffer's pixels, or at least one in `step` of them each way.
    #[cfg_attr(not(target_env = "gnu"), allow(unused_variables))]
    fn read(&self, fb_id: u32, step: (usize, usize)) -> io::Result<Pixels> {
        let mut fb = GetFb2 { fb_id, ..Default::default() };
        self.call(0xCE, &mut fb)?;
        let pixels = match &self.reader {
            Reader::Map => {
                let len = fb.offsets[0] as usize + fb.pitches[0] as usize * fb.height as usize;
                self.map_handle(fb.handles[0], len).map(|ptr| Data::Mapped { ptr, len })
            }
            #[cfg(target_env = "gnu")]
            Reader::Gpu(path, gpu) => self.through_gpu(path, gpu, &fb, step).map(|data| Data::Copied { data, step }),
        };
        // GETFB2 made handles for this file, which would otherwise keep the buffer alive. Planes of one
        // buffer share a handle, and closing it a second time only fails.
        for handle in fb.handles.into_iter().filter(|h| *h != 0) {
            let mut close = [handle, 0];
            // SAFETY: GEM_CLOSE takes a structure of two u32.
            unsafe { libc::ioctl(self.file.as_raw_fd(), 0x4008_6409u32 as _, close.as_mut_ptr()) };
        }
        Ok(Pixels { data: pixels?, fb })
    }

    fn export(&self, handle: u32) -> io::Result<OwnedFd> {
        let mut prime = [handle, libc::O_CLOEXEC as u32, u32::MAX];
        self.call(0x2d, &mut prime)?;
        // SAFETY: the kernel just made this descriptor for us.
        Ok(unsafe { OwnedFd::from_raw_fd(prime[2] as i32) })
    }

    #[cfg(target_env = "gnu")]
    fn through_gpu(
        &self,
        path: &Path,
        gpu: &OnceCell<Box<Gpu>>,
        fb: &GetFb2,
        step: (usize, usize),
    ) -> io::Result<Vec<u32>> {
        if gpu.get().is_none() {
            let _ = gpu.set(Box::new(Gpu::open(path)?));
        }
        let used = fb.handles.iter().take_while(|h| **h != 0).count();
        let files: Vec<OwnedFd> = fb.handles[..used].iter().map(|h| self.export(*h)).collect::<Result<_, _>>()?;
        let planes = files.iter().enumerate().map(|(n, f)| Plane {
            fd: f.as_raw_fd(),
            offset: fb.offsets[n],
            pitch: fb.pitches[n],
        });
        let buffer = Buffer {
            width: fb.width,
            height: fb.height,
            format: fb.format,
            // DRM_MODE_FB_MODIFIERS
            modifier: (fb.flags & 2 != 0).then_some(fb.modifier[0]),
            planes: planes.collect(),
        };
        gpu.get().unwrap().read(&buffer, step)
    }

    fn map_handle(&self, handle: u32, len: usize) -> io::Result<*mut u8> {
        let mut dumb = MapDumb { handle, ..Default::default() };
        // A buffer imported from somewhere else can only be mapped through its dma-buf.
        let exported = match self.call(0xB3, &mut dumb) {
            Ok(()) => None,
            Err(_) => Some(self.export(handle)?),
        };
        let fd = exported.as_ref().map_or(self.file.as_raw_fd(), |f| f.as_raw_fd());
        // SAFETY: a fresh read-only mapping of a buffer of at least `len` bytes.
        let p =
            unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, dumb.offset as _) };
        if p == libc::MAP_FAILED { Err(io::Error::last_os_error()) } else { Ok(p.cast()) }
    }
}

impl Reader {
    #[cfg(target_env = "gnu")]
    fn gpu(card: &Path) -> io::Result<Self> {
        Ok(Self::Gpu(card.to_owned(), OnceCell::new()))
    }

    #[cfg(not(target_env = "gnu"))]
    fn gpu(card: &Path) -> io::Result<Self> {
        Err(io::Error::other(format!("{} has a GPU, and this build of labd cannot use one", card.display())))
    }
}

enum Data {
    Mapped {
        ptr: *mut u8,
        len: usize,
    },
    /// Only one pixel in `step` each way is there, as R, G, B, A bytes.
    #[cfg_attr(not(target_env = "gnu"), allow(dead_code))]
    Copied {
        data: Vec<u32>,
        step: (usize, usize),
    },
}

struct Pixels {
    data: Data,
    fb: GetFb2,
}

impl Pixels {
    /// Row `y` of the screen, which has to be one that was read.
    fn row(&self, y: usize) -> &[u32] {
        match &self.data {
            Data::Mapped { ptr, len } => {
                let start = self.fb.offsets[0] as usize + y * self.fb.pitches[0] as usize;
                assert!(start + self.fb.width as usize * 4 <= *len);
                // SAFETY: in bounds by the assertion, and pitches of 32-bit formats are multiples of four.
                unsafe { std::slice::from_raw_parts(ptr.add(start).cast(), self.fb.width as usize) }
            }
            Data::Copied { data, step } => {
                let w = self.fb.width as usize / step.0;
                &data[y / step.1 * w..][..w]
            }
        }
    }

    /// The function that turns this buffer's pixels into R, G, B.
    fn decoder(&self) -> io::Result<fn(u32) -> [u8; 3]> {
        if matches!(self.data, Data::Copied { .. }) {
            return Ok(|p| [p as u8, (p >> 8) as u8, (p >> 16) as u8]);
        }
        Ok(match &self.fb.format.to_le_bytes() {
            b"XR24" | b"AR24" => |p| [(p >> 16) as u8, (p >> 8) as u8, p as u8],
            b"XB24" | b"AB24" => |p| [p as u8, (p >> 8) as u8, (p >> 16) as u8],
            b"XR30" | b"AR30" => |p| [(p >> 22) as u8, (p >> 12) as u8, (p >> 2) as u8],
            b"XB30" | b"AB30" => |p| [(p >> 2) as u8, (p >> 12) as u8, (p >> 22) as u8],
            other => {
                let name = String::from_utf8_lossy(other).into_owned();
                return Err(io::Error::other(format!("scanout format {name} is not known")));
            }
        })
    }

    /// One pixel in `step` each way, which is what the pixels were read with.
    fn picture(&self, step: usize) -> io::Result<Picture> {
        let rgb = self.decoder()?;
        let (w, h) = (self.fb.width as usize / step, self.fb.height as usize / step);
        let skip = if matches!(self.data, Data::Copied { .. }) { 1 } else { step };
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            data.extend(self.row(y * step).iter().step_by(skip).take(w).flat_map(|p| rgb(*p)));
        }
        Ok(Picture { width: w as u32, height: h as u32, data })
    }
}

impl Drop for Pixels {
    fn drop(&mut self) {
        if let Data::Mapped { ptr, len } = self.data {
            // SAFETY: the mapping made in `map_handle`, unmapped once.
            unsafe { libc::munmap(ptr.cast(), len) };
        }
    }
}

pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Picture {
    pub fn png(&self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, self.width, self.height);
        e.set_color(png::ColorType::Rgb);
        e.set_compression(png::Compression::Fast);
        e.write_header().and_then(|mut w| w.write_image_data(&self.data)).map_err(io::Error::other)?;
        Ok(out)
    }
}

#[derive(Clone, Copy, serde::Serialize)]
pub struct Frame {
    /// When the display took it, nanoseconds of CLOCK_MONOTONIC.
    pub t: u64,
    pub output: usize,
    /// Changed pixels, in millionths of the output.
    pub ppm: u32,
    /// The rows between which something changed.
    pub rows: [u32; 2],
    /// What looking at this frame cost the guest, in microseconds.
    pub cost: u32,
}

#[derive(Default)]
struct Log {
    frames: Vec<Frame>,
    recording: Option<Vec<(u64, usize, Picture)>>,
    error: Option<String>,
}

#[derive(Clone, serde::Serialize)]
pub struct Output {
    /// Its place among the output slots of all cards. A slot without a screen counts too.
    pub slot: usize,
    pub crtc: u32,
    pub width: u16,
    pub height: u16,
    pub hz: f64,
}

pub struct Watcher {
    shared: Arc<(Mutex<Log>, Condvar)>,
    cards: Vec<Card>,
}

/// Every output slot of every card. Its place in here is the number an output goes by.
fn slots(cards: &[Card]) -> io::Result<Vec<(&Card, u32)>> {
    let mut all = Vec::new();
    for card in cards {
        all.extend(card.crtcs()?.into_iter().map(|id| (card, id)));
    }
    Ok(all)
}

struct Seen {
    fb: u32,
    rows: Vec<u32>,
}

impl Watcher {
    pub fn start() -> io::Result<Self> {
        fs::create_dir_all(TRACE)?;
        let set = |name: &str, value: &str| fs::write(format!("{TRACE}/{name}"), value);
        set("tracing_on", "0")?;
        set("trace", "")?;
        set("trace_clock", "mono")?;
        set("events/drm/drm_vblank_event_delivered/enable", "1")?;
        set("tracing_on", "1")?;
        let pipe = BufReader::new(File::open(format!("{TRACE}/trace_pipe"))?);

        let shared: Arc<(Mutex<Log>, Condvar)> = Arc::default();
        let (log, cards) = (shared.clone(), Card::all()?);
        std::thread::Builder::new().name("frames".into()).spawn(move || {
            let mut seen: Vec<Seen> = Vec::new();
            for line in pipe.lines() {
                let result = line.and_then(|line| match stamp(&line) {
                    Some(t) => look(&cards, t, &mut seen, &log),
                    None => Ok(()),
                });
                if let Err(e) = result {
                    log.0.lock().unwrap().error = Some(e.to_string());
                }
            }
        })?;
        Ok(Self { shared, cards: Card::all()? })
    }

    pub fn outputs(&self) -> io::Result<Vec<Output>> {
        let mut out = Vec::new();
        for (slot, (card, id)) in slots(&self.cards)?.into_iter().enumerate() {
            let c = card.crtc(id)?;
            if c.mode_valid != 0 {
                let m = &c.mode;
                let total = m.htotal as f64 * m.vtotal as f64;
                let hz = if total > 0.0 { m.clock as f64 * 1000.0 / total } else { m.vrefresh as f64 };
                out.push(Output { slot, crtc: id, width: m.hdisplay, height: m.vdisplay, hz });
            }
        }
        Ok(out)
    }

    /// Waits until nothing visible has changed for `quiet`, counted from `after` or the last change,
    /// then returns every frame since `after`. With `expect` set, waits for a first change as well.
    /// The flag says whether that happened within `timeout`.
    pub fn settle(
        &self,
        after: u64,
        quiet: Duration,
        floor: u32,
        expect: bool,
        timeout: Duration,
    ) -> (bool, Vec<Frame>) {
        let deadline = Instant::now() + timeout;
        let mut log = self.shared.0.lock().unwrap();
        loop {
            let last = log.frames.iter().rev().find(|f| f.t > after && f.ppm > floor).map(|f| f.t);
            let since = Duration::from_nanos(clock().saturating_sub(last.unwrap_or(after)));
            let done = since >= quiet && (last.is_some() || !expect);
            let left = deadline.saturating_duration_since(Instant::now());
            if done || left.is_zero() {
                return (done, log.frames.iter().filter(|f| f.t > after).copied().collect());
            }
            let nap = if since < quiet { quiet - since } else { left };
            log = self.shared.1.wait_timeout(log, nap.min(left)).unwrap().0;
        }
    }

    pub fn record(&self) {
        self.shared.0.lock().unwrap().recording = Some(Vec::new());
    }

    pub fn recorded(&self) -> Vec<(u64, usize, Picture)> {
        self.shared.0.lock().unwrap().recording.take().unwrap_or_default()
    }

    /// The last thing that went wrong while watching, once.
    pub fn error(&self) -> Option<String> {
        self.shared.0.lock().unwrap().error.take()
    }

    pub fn forget(&self) {
        self.shared.0.lock().unwrap().frames.clear();
    }

    pub fn picture(&self, output: usize) -> io::Result<Picture> {
        let (card, id) = *slots(&self.cards)?.get(output).ok_or_else(|| io::Error::other("no such output"))?;
        // The buffer can be flipped away and freed between the two calls.
        for _ in 0..5 {
            let fb = card.crtc(id)?.fb_id;
            if fb != 0
                && let Ok(m) = card.read(fb, (1, 1))
            {
                return m.picture(1);
            }
        }
        Err(io::Error::other("the output shows nothing"))
    }
}

/// `  comm-pid  [cpu] flags  seconds.micros: drm_vblank_event_delivered: ...` to nanoseconds.
fn stamp(line: &str) -> Option<u64> {
    let head = line.split(": drm_vblank_event_delivered").next().filter(|h| h.len() < line.len())?;
    let (s, us) = head.rsplit(' ').next()?.split_once('.')?;
    Some(s.parse::<u64>().ok()? * 1_000_000_000 + us.parse::<u64>().ok()? * 1000)
}

fn look(cards: &[Card], t: u64, seen: &mut Vec<Seen>, shared: &(Mutex<Log>, Condvar)) -> io::Result<()> {
    for (output, (card, id)) in slots(cards)?.into_iter().enumerate() {
        if seen.len() <= output {
            seen.push(Seen { fb: 0, rows: Vec::new() });
        }
        let last = &mut seen[output];
        let fb = card.crtc(id)?.fb_id;
        if fb == last.fb {
            continue;
        }
        last.fb = fb;
        if fb == 0 {
            continue;
        }
        let begin = Instant::now();
        let Ok(m) = card.read(fb, (1, ROW_STEP)) else { continue };
        let (w, h) = (m.fb.width as usize, m.fb.height as usize);
        let fresh = last.rows.len() != w * h.div_ceil(ROW_STEP);
        if fresh {
            last.rows = vec![0; w * h.div_ceil(ROW_STEP)];
        }
        let (mut changed, mut rows) = (0usize, [u32::MAX, 0]);
        for (y, old) in (0..h).step_by(ROW_STEP).zip(last.rows.chunks_exact_mut(w)) {
            let new = m.row(y);
            let n = new.iter().zip(old.iter()).filter(|(a, b)| a != b).count();
            if n > 0 {
                changed += n;
                rows = [rows[0].min(y as u32), y as u32];
                old.copy_from_slice(new);
            }
        }
        let ppm = if fresh { 1_000_000 } else { (changed * 1_000_000).div_ceil(last.rows.len()) as u32 };
        let mut log = shared.0.lock().unwrap();
        if ppm > 0 && log.recording.is_some() {
            let picture = card.read(fb, (RECORD_STEP, RECORD_STEP))?.picture(RECORD_STEP)?;
            log.recording.as_mut().unwrap().push((t, output, picture));
        }
        log.frames.push(Frame { t, output, ppm, rows, cost: begin.elapsed().as_micros() as u32 });
        shared.1.notify_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_have_the_kernels_sizes() {
        assert_eq!(size_of::<ModeInfo>(), 68);
        assert_eq!(size_of::<GetCrtc>(), 104);
        assert_eq!(size_of::<GetFb2>(), 104);
        assert_eq!(size_of::<Resources>(), 64);
    }

    #[test]
    fn trace_lines_give_their_time() {
        let line = "  <idle>-0       [002] d.h1.   123.456789: drm_vblank_event_delivered: file=0, crtc=1, seq=9";
        assert_eq!(stamp(line), Some(123_456_789_000));
        assert_eq!(stamp("CPU:2 [LOST 3 EVENTS]"), None);
    }
}
