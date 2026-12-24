//! Watches what reaches the screen, from outside either desktop.
//!
//! The kernel reports every completed flip through the `drm_vblank_event_delivered` tracepoint, with
//! the time the display took the frame. After each one the scanout buffer is read back, so a frame
//! that changed nothing visible is told apart from one that did. Cursor movement does not count: the
//! cursor is a plane of its own and leaves the primary buffer alone.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(target_env = "gnu")]
use crate::gpu::{Buffer, Gpu, Plane};
use crate::{clock, ours};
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
struct CrtcSequence {
    crtc_id: u32,
    active: u32,
    sequence: u64,
    sequence_ns: i64,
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
        // The question below is numbered in the driver's own range, so only virtio may be asked.
        let mut name = [0u8; 16];
        // struct drm_version: the numbers, then a length and an address for each of three texts
        let mut version = [0, 0, name.len() as u64, name.as_mut_ptr() as u64, 0, 0, 0, 0];
        card.call(0x00, &mut version)?;
        let virtio = name.starts_with(b"virtio_gpu\0");
        let mut answer = 0i32;
        if virtio {
            // VIRTGPU_GETPARAM of VIRTGPU_PARAM_3D_FEATURES
            card.call(0x43, &mut [1u64, &raw mut answer as u64])?;
        }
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

    /// The refresh counter of an output, from a driver that has one.
    fn sequence(&self, crtc: u32) -> Option<u64> {
        let mut answer = CrtcSequence { crtc_id: crtc, ..Default::default() };
        self.call(0x3b, &mut answer).ok().map(|()| answer.sequence)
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

/// One completed flip, seen or not. The kernel reports all of them, so nothing is missing here even when
/// looking at the pictures falls behind.
#[derive(Clone, Copy, serde::Serialize)]
pub struct Flip {
    pub t: u64,
    pub output: usize,
    /// The refresh it landed on, counted by the hardware. Always 0 with a driver that does not count.
    pub seq: u32,
}

/// A part of an output, such as a window, whose changes are told apart.
#[derive(Clone, serde::Deserialize)]
pub struct Region {
    name: String,
    output: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

#[derive(Clone, serde::Serialize)]
pub struct Frame {
    /// When the display took it, nanoseconds of CLOCK_MONOTONIC.
    pub t: u64,
    pub output: usize,
    /// Changed pixels, in millionths of the output.
    pub ppm: u32,
    /// The rows between which something changed.
    pub rows: [u32; 2],
    /// The regions in which something changed.
    pub regions: Vec<String>,
    /// What looking at this frame cost the guest, in microseconds.
    pub cost: u32,
}

#[derive(Default)]
struct Log {
    flips: Vec<Flip>,
    frames: Vec<Frame>,
    regions: Vec<Region>,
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

/// What one output showed last.
struct Seen {
    /// Its slot within the card.
    place: usize,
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
        // A thread for each card, because looking at one can take longer than the other's refresh.
        let mut lookers = Vec::new();
        let mut before = 0;
        for card in Card::all()? {
            let (send, flips) = mpsc::channel::<Flip>();
            let (first, count) = (before, card.crtcs()?.len());
            before += count;
            lookers.push((send, first..before));
            let log = shared.clone();
            std::thread::Builder::new().name("looker".into()).spawn(move || {
                let mut seen: Vec<Seen> = (0..count).map(|place| Seen { place, fb: 0, rows: Vec::new() }).collect();
                while let Ok(flip) = flips.recv() {
                    // Of flips that waited, the last of each output is the one on screen now.
                    let mut now = vec![None; count];
                    for f in std::iter::once(flip).chain(flips.try_iter()) {
                        now[f.output - first] = Some(f);
                    }
                    for f in now.into_iter().flatten() {
                        if let Err(e) = look(&card, f, &mut seen[f.output - first], &log) {
                            log.0.lock().unwrap().error = Some(e.to_string());
                        }
                    }
                }
            })?;
        }
        let (log, cards) = (shared.clone(), Card::all()?);
        std::thread::Builder::new().name("flips".into()).spawn(move || {
            let mut files = HashMap::new();
            for line in pipe.lines().map_while(Result::ok) {
                let Some(event) = Event::parse(&line) else { continue };
                let output = match event.output(&cards, &mut files) {
                    Ok(Some(output)) => output,
                    Ok(None) => continue,
                    Err(e) => {
                        log.0.lock().unwrap().error = Some(e.to_string());
                        continue;
                    }
                };
                let flip = Flip { t: event.t, output, seq: event.seq };
                log.0.lock().unwrap().flips.push(flip);
                if let Some((send, _)) = lookers.iter().find(|(_, range)| range.contains(&output)) {
                    let _ = send.send(flip);
                }
            }
        })?;
        Ok(Self { shared, cards: Card::all()? })
    }

    /// The parts of the outputs to tell apart from now on.
    pub fn watch(&self, regions: Vec<Region>) {
        self.shared.0.lock().unwrap().regions = regions;
    }

    /// Every flip since `after`, and every frame that was looked at.
    pub fn since(&self, after: u64) -> (Vec<Flip>, Vec<Frame>) {
        let log = self.shared.0.lock().unwrap();
        (
            log.flips.iter().filter(|f| f.t > after).copied().collect(),
            log.frames.iter().filter(|f| f.t > after).cloned().collect(),
        )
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
                return (done, log.frames.iter().filter(|f| f.t > after).cloned().collect());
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
        let mut log = self.shared.0.lock().unwrap();
        log.frames.clear();
        log.flips.clear();
    }

    pub fn picture(&self, output: usize) -> io::Result<Picture> {
        ours()?;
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

/// What the kernel writes when it hands a completed flip to the program that asked for it.
#[derive(Debug, PartialEq)]
struct Event {
    t: u64,
    /// The descriptor it goes to, by a scrambled address. Each card has its own.
    file: String,
    /// The output slot, counted within its card.
    pipe: usize,
    seq: u32,
}

impl Event {
    /// `  comm-pid  [cpu] flags  seconds.micros: drm_vblank_event_delivered: file=.., crtc=0, seq=1`
    fn parse(line: &str) -> Option<Self> {
        let (head, tail) = line.split_once(": drm_vblank_event_delivered: ")?;
        let (s, us) = head.rsplit(' ').next()?.split_once('.')?;
        let field = |name: &str| tail.split(", ").find_map(|f| f.trim().strip_prefix(name));
        Some(Self {
            t: s.parse::<u64>().ok()? * 1_000_000_000 + us.parse::<u64>().ok()? * 1000,
            file: field("file=")?.into(),
            pipe: field("crtc=")?.parse().ok()?,
            seq: field("seq=")?.parse().ok()?,
        })
    }

    /// The output it is about. The event does not name its card. With several that have a screen at this
    /// slot, it is the one whose refresh counter stands where the event says.
    fn output(&self, cards: &[Card], files: &mut HashMap<String, usize>) -> io::Result<Option<usize>> {
        let (mut first, mut candidates) = (0, Vec::new());
        for (n, card) in cards.iter().enumerate() {
            let crtcs = card.crtcs()?;
            if let Some(id) = crtcs.get(self.pipe) {
                if files.get(&self.file) == Some(&n) {
                    return Ok(Some(first + self.pipe));
                }
                if card.crtc(*id)?.mode_valid != 0 {
                    candidates.push((n, first + self.pipe, card.sequence(*id)));
                }
            }
            first += crtcs.len();
        }
        if let [(n, output, _)] = candidates[..] {
            files.insert(self.file.clone(), n);
            return Ok(Some(output));
        }
        let mut exact = candidates.iter().filter(|c| c.2.is_some_and(|s| s.abs_diff(self.seq as u64) <= 1));
        Ok(match (exact.next(), exact.next()) {
            (Some((n, output, _)), None) => {
                files.insert(self.file.clone(), *n);
                Some(*output)
            }
            _ => None,
        })
    }
}

fn look(card: &Card, flip: Flip, last: &mut Seen, shared: &(Mutex<Log>, Condvar)) -> io::Result<()> {
    // Another session's screen is not looked at.
    if ours().is_err() {
        return Ok(());
    }
    let Some(&id) = card.crtcs()?.get(last.place) else { return Ok(()) };
    let fb = card.crtc(id)?.fb_id;
    if fb == last.fb {
        return Ok(());
    }
    last.fb = fb;
    if fb == 0 {
        return Ok(());
    }
    let begin = Instant::now();
    let m = match card.read(fb, (1, ROW_STEP)) {
        Ok(m) => m,
        // The kernel no longer knows a buffer that was flipped away and freed meanwhile.
        Err(e) if e.raw_os_error().is_some() => return Ok(()),
        Err(e) => return Err(e),
    };
    let regions: Vec<Region> =
        shared.0.lock().unwrap().regions.iter().filter(|r| r.output == flip.output).cloned().collect();
    let mut hit = vec![false; regions.len()];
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
            for (r, hit) in regions.iter().zip(&mut hit).filter(|(r, _)| (r.y..r.y + r.height).contains(&y)) {
                let across = r.x.min(w)..(r.x + r.width).min(w);
                *hit |= new[across.clone()] != old[across];
            }
            old.copy_from_slice(new);
        }
    }
    let ppm = if fresh { 1_000_000 } else { (changed * 1_000_000).div_ceil(last.rows.len()) as u32 };
    let recording = ppm > 0 && shared.0.lock().unwrap().recording.is_some();
    let picture = if recording { Some(card.read(fb, (RECORD_STEP, RECORD_STEP))?.picture(RECORD_STEP)?) } else { None };
    let mut log = shared.0.lock().unwrap();
    if let (Some(picture), Some(film)) = (picture, log.recording.as_mut()) {
        film.push((flip.t, flip.output, picture));
    }
    log.frames.push(Frame {
        t: flip.t,
        output: flip.output,
        ppm,
        rows,
        regions: regions.into_iter().zip(hit).filter(|(_, hit)| *hit).map(|(r, _)| r.name).collect(),
        cost: begin.elapsed().as_micros() as u32,
    });
    shared.1.notify_all();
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
        assert_eq!(Event::parse(line), Some(Event { t: 123_456_789_000, file: "0".into(), pipe: 1, seq: 9 }));
        assert_eq!(Event::parse("CPU:2 [LOST 3 EVENTS]"), None);
    }
}
