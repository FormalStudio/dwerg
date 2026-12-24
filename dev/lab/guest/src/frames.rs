//! Watches what reaches the screen, from outside either desktop.
//!
//! The kernel reports every completed flip through the `drm_vblank_event_delivered` tracepoint, with
//! the time the display took the frame. After each one the scanout buffer is read back, so a frame
//! that changed nothing visible is told apart from one that did. Cursor movement does not count: the
//! cursor is a plane of its own and leaves the primary buffer alone.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(target_env = "gnu")]
use crate::gpu::{Buffer, Gpu, Plane};
use crate::{clock, guarded, ours};
#[cfg(target_env = "gnu")]
use std::{cell::OnceCell, path::PathBuf};

/// `lab` removes this and the probes when labd has ended, however it ended.
const TRACE: &str = "/sys/kernel/tracing/instances/lab";
/// Functions of the kernel that no tracepoint stands for.
const PROBES: [&str; 3] = [
    // Every commit to any screen, right before the new buffer becomes the one GETCRTC names.
    "p:dwerg_lab/commit drm_atomic_helper_swap_state",
    // Right after `drm_vblank_event_delivered`, on the same processor. It has the card, which the event leaves out.
    // Its caller would do as well, but a kernel built with LTO has that one inlined.
    "p:dwerg_lab/sent drm_send_event_helper dev=$arg1",
    // GETCRTC, which tells by what address the kernel knows each card.
    "p:dwerg_lab/asked drm_mode_getcrtc dev=$arg1",
];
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
    /// Whether its picture was looked at. A look that takes too long makes the next flips go by unseen.
    pub looked: bool,
    /// The buffer the output had at `seen`, right after the flip.
    #[serde(skip)]
    fb: u32,
    #[serde(skip)]
    seen: u64,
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
    /// What looking at this frame cost the guest, in microseconds. 0 when there was nothing new to read.
    pub cost: u32,
    /// Whether the change is known to have come with this flip and not with one beside it.
    pub sure: bool,
}

#[derive(Default)]
struct Log {
    flips: Vec<Flip>,
    /// What each look saw, with `sure` for the look alone. `resolve` has the last word.
    frames: Vec<Frame>,
    /// When something was committed to some screen.
    commits: Vec<u64>,
    /// The outputs that a program has flipped since the start.
    drawn: BTreeSet<usize>,
    regions: Vec<Region>,
    recording: Option<Vec<(u64, usize, Picture)>>,
    error: Option<String>,
}

impl Log {
    fn since(&self, after: u64) -> (Vec<Flip>, Vec<Frame>) {
        let flips: Vec<_> = self.flips.iter().filter(|f| f.t > after).copied().collect();
        let frames: Vec<_> = self.frames.iter().filter(|f| f.t > after).cloned().collect();
        let commits: Vec<_> = self.commits.iter().filter(|c| **c > after).copied().collect();
        let (frames, flips) = resolve(&frames, &flips, &commits);
        (flips, frames)
    }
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

/// Decides which flip each change belongs to.
///
/// A look asks for the buffer after its flip was reported, and by then the desktop can have committed the next
/// one, which is not on the screen yet. A commit between the flip and the question shows that. An output takes
/// one commit per flip, so the next flip tells: if it finds the same buffer, the look was early and the change
/// goes to the next flip. It is not sure, because what the first flip brought was never seen. Which screen a
/// commit was for is not known, so a commit to the other screen in that same moment, with a flip that repeats a
/// buffer, is taken for an early look too.
fn resolve(frames: &[Frame], flips: &[Flip], commits: &[u64]) -> (Vec<Frame>, Vec<Flip>) {
    let raced = |f: &Flip| commits.iter().any(|c| (f.t + 1..=f.seen).contains(c));
    let looked = |f: &Flip| frames.iter().any(|s| (s.output, s.t) == (f.output, f.t));
    let mut flips: Vec<Flip> = flips.iter().map(|f| Flip { looked: looked(f), ..*f }).collect();
    let mut out = frames.to_vec();
    let mut early = Vec::new();
    for frame in &mut out {
        let mut own = flips.iter().filter(|f| f.output == frame.output);
        let before = own.clone().take_while(|f| f.t < frame.t).last();
        let Some(flip) = own.find(|f| f.t == frame.t) else { continue };
        // What a flip that went by unseen changed is only noticed here.
        frame.sure &= before.is_none_or(|f| f.looked);
        if let (true, Some(next)) = (raced(flip), own.next()) {
            if raced(next) {
                frame.sure = false;
            } else if next.fb == flip.fb {
                early.push((flip.output, flip.t));
                frame.sure = false;
                frame.t = next.t;
            }
        }
    }
    for flip in &mut flips {
        flip.looked &= !early.contains(&(flip.output, flip.t));
    }
    (out, flips)
}

/// What one output showed last.
#[derive(Default)]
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
        // Opened to append, because anything else takes away the probes of others.
        let mut probes = OpenOptions::new().append(true).open("/sys/kernel/tracing/kprobe_events")?;
        for probe in PROBES {
            let name = probe[2..].split(' ').next().unwrap();
            if !Path::new(TRACE).join("events").join(name).exists() {
                writeln!(probes, "{probe}")?;
            }
        }
        let cards = Card::all()?;
        set("events/dwerg_lab/asked/enable", "1")?;
        set("tracing_on", "1")?;
        for card in &cards {
            // There is no output 0. The kernel only has to be asked.
            let _ = card.crtc(0);
        }
        set("tracing_on", "0")?;
        set("events/dwerg_lab/asked/enable", "0")?;
        // SAFETY: gettid takes nothing and cannot fail.
        let devices = asked(&fs::read_to_string(format!("{TRACE}/trace"))?, unsafe { libc::gettid() });
        if devices.len() != cards.len() {
            return Err(io::Error::other(format!("{} of {} cards answer", devices.len(), cards.len())));
        }
        set("trace", "")?;
        set("events/dwerg_lab/commit/enable", "1")?;
        set("events/dwerg_lab/sent/enable", "1")?;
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
                let mut seen: Vec<Seen> = (0..count).map(|_| Seen::default()).collect();
                while let Ok(flip) = flips.recv() {
                    // Of flips that waited, only the last of each output is still there to be read.
                    let mut now = vec![(None, 0); count];
                    for f in std::iter::once(flip).chain(flips.try_iter()) {
                        let (last, waited) = &mut now[f.output - first];
                        *last = Some(f);
                        *waited += 1;
                    }
                    for (f, waited) in now {
                        let Some(f) = f else { continue };
                        if let Err(e) = look(&card, f, waited > 1, &mut seen[f.output - first], &log) {
                            log.0.lock().unwrap().error = Some(e.to_string());
                        }
                    }
                }
            })?;
        }
        let log = shared.clone();
        std::thread::Builder::new().name("flips".into()).spawn(move || {
            let mut waiting = HashMap::new();
            for line in pipe.lines().map_while(Result::ok) {
                if let Some(t) = commit(&line) {
                    log.0.lock().unwrap().commits.push(t);
                    continue;
                }
                let Some(event) = delivered(&line, &mut waiting) else { continue };
                // Another session's screen is not looked at.
                if ours().is_err() {
                    continue;
                }
                let flip = event.and_then(|(event, device)| {
                    let card = devices.iter().position(|d| *d == device);
                    Ok(event.flip(&cards, card)?.map(|flip| (flip, event.by_kernel())))
                });
                let (flip, by_kernel) = match flip {
                    Ok(Some(flip)) => flip,
                    Ok(None) => continue,
                    Err(e) => {
                        log.0.lock().unwrap().error = Some(e.to_string());
                        continue;
                    }
                };
                let mut log = log.0.lock().unwrap();
                log.flips.push(flip);
                if !by_kernel {
                    log.drawn.insert(flip.output);
                }
                drop(log);
                if let Some((send, _)) = lookers.iter().find(|(_, range)| range.contains(&flip.output)) {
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
        self.shared.0.lock().unwrap().since(after)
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
    /// then returns every flip and frame since `after`. With `expect` set, waits for a first change as well.
    /// The flag says whether that happened within `timeout`.
    pub fn settle(
        &self,
        after: u64,
        quiet: Duration,
        floor: u32,
        expect: bool,
        timeout: Duration,
    ) -> (bool, Vec<Flip>, Vec<Frame>) {
        let deadline = Instant::now() + timeout;
        let mut log = self.shared.0.lock().unwrap();
        loop {
            let last = log.frames.iter().rev().find(|f| f.t > after && f.ppm > floor).map(|f| f.t);
            let since = Duration::from_nanos(clock().saturating_sub(last.unwrap_or(after)));
            let done = since >= quiet && (last.is_some() || !expect);
            let left = deadline.saturating_duration_since(Instant::now());
            if done || left.is_zero() {
                let (flips, frames) = log.since(after);
                return (done, flips, frames);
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
        log.commits.clear();
    }

    pub fn picture(&self, output: usize) -> io::Result<Picture> {
        ours()?;
        // A screen this session never drew on can still have the owner's last picture.
        if guarded() && !self.shared.0.lock().unwrap().drawn.contains(&output) {
            return Err(io::Error::other("the output shows nothing of this session"));
        }
        let (card, id) = *slots(&self.cards)?.get(output).ok_or_else(|| io::Error::other("no such output"))?;
        // The buffer can be flipped away and freed between the two calls.
        for _ in 0..5 {
            let fb = card.crtc(id)?.fb_id;
            if fb != 0
                && let Ok(m) = card.read(fb, (1, 1))
            {
                let picture = m.picture(1);
                ours()?;
                return picture;
            }
        }
        Err(io::Error::other("the output shows nothing"))
    }
}

/// What the kernel writes when it hands a completed flip to the program that asked for it.
#[derive(Debug, PartialEq)]
struct Event {
    t: u64,
    /// The descriptor it goes to, by a scrambled address.
    file: String,
    /// The output slot, counted within its card.
    pipe: usize,
    seq: u32,
}

impl Event {
    /// `  comm-pid  [cpu] flags  seconds.micros: drm_vblank_event_delivered: file=.., crtc=0, seq=1`
    fn parse(line: &str) -> Option<Self> {
        let (head, tail) = line.split_once(": drm_vblank_event_delivered: ")?;
        let field = |name: &str| tail.split(", ").find_map(|f| f.trim().strip_prefix(name));
        Some(Self {
            t: stamp(head)?,
            file: field("file=")?.into(),
            pipe: field("crtc=")?.parse().ok()?,
            seq: field("seq=")?.parse().ok()?,
        })
    }

    /// Whether nobody asked for it: the kernel's own console, or a commit that waited for its flip.
    fn by_kernel(&self) -> bool {
        self.file.bytes().all(|b| b == b'0')
    }

    /// The flip it reports, with the buffer that is on the output now.
    fn flip(&self, cards: &[Card], card: Option<usize>) -> io::Result<Option<Flip>> {
        let card = card.ok_or_else(|| io::Error::other("a flip of a card that was not there at the start"))?;
        let mut first = 0;
        for other in &cards[..card] {
            first += other.crtcs()?.len();
        }
        let Some(id) = cards[card].crtcs()?.get(self.pipe).copied() else { return Ok(None) };
        let crtc = cards[card].crtc(id)?;
        let output = first + self.pipe;
        let flip = Flip { t: self.t, output, seq: self.seq, looked: false, fb: crtc.fb_id, seen: clock() };
        Ok((crtc.mode_valid != 0).then_some(flip))
    }
}

/// An event with the address of its card, once the line after it on the same processor gives that.
fn delivered(line: &str, waiting: &mut HashMap<String, Event>) -> Option<io::Result<(Event, String)>> {
    // The kernel dropped lines, and one of them can be the other half.
    if line.contains("LOST") {
        waiting.clear();
    }
    let processor = line.split_once('[')?.1.split_once(']')?.0;
    if let Some(event) = Event::parse(line) {
        let before = waiting.insert(processor.into(), event);
        return before.map(|_| Err(io::Error::other("this kernel does not say which card a flip was on")));
    }
    let device = line.split_once(": sent: (")?.1.split_once("dev=")?.1;
    Some(Ok((waiting.remove(processor)?, device.into())))
}

/// The addresses of the cards that thread `tid` asked, in order.
fn asked(trace: &str, tid: i32) -> Vec<String> {
    let own = format!("-{tid}");
    let lines = trace.lines().filter_map(|l| l.split_once(": asked: ("));
    let lines = lines.filter(|(head, _)| head.split('[').next().unwrap().trim_end().ends_with(&own));
    lines.filter_map(|(_, tail)| Some(tail.split_once("dev=")?.1.into())).collect()
}

/// The time of a commit, from the line the probe writes.
fn commit(line: &str) -> Option<u64> {
    stamp(line.split_once(": commit: (")?.0)
}

/// `  comm-pid  [cpu] flags  seconds.micros`
fn stamp(head: &str) -> Option<u64> {
    let (s, us) = head.rsplit(' ').next()?.split_once('.')?;
    Some(s.parse::<u64>().ok()? * 1_000_000_000 + us.parse::<u64>().ok()? * 1000)
}

/// Compares the buffer a flip brought with the one before. `waited` says that flips in between went by unseen.
fn look(card: &Card, flip: Flip, waited: bool, last: &mut Seen, shared: &(Mutex<Log>, Condvar)) -> io::Result<()> {
    if ours().is_err() {
        return Ok(());
    }
    let mut frame =
        Frame { t: flip.t, output: flip.output, ppm: 0, rows: [u32::MAX, 0], regions: Vec::new(), cost: 0, sure: true };
    // The same buffer twice in a row is the same picture. With another in between it can hold a new one.
    let same = flip.fb == last.fb && !waited;
    last.fb = flip.fb;
    if same || flip.fb == 0 {
        shared.0.lock().unwrap().frames.push(frame);
        return Ok(());
    }
    let fb = flip.fb;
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
    frame.ppm = if fresh { 1_000_000 } else { (changed * 1_000_000).div_ceil(last.rows.len()) as u32 };
    let recording = frame.ppm > 0 && shared.0.lock().unwrap().recording.is_some();
    let picture = if recording { Some(card.read(fb, (RECORD_STEP, RECORD_STEP))?.picture(RECORD_STEP)?) } else { None };
    frame.rows = rows;
    frame.regions = regions.into_iter().zip(hit).filter(|(_, hit)| *hit).map(|(r, _)| r.name).collect();
    frame.cost = (begin.elapsed().as_micros() as u32).max(1);
    if ours().is_err() {
        return Ok(());
    }
    let mut log = shared.0.lock().unwrap();
    // The desktop may draw in the buffer again once the next flip has taken it off the screen.
    frame.sure = !log.flips.iter().rev().take_while(|f| f.t > flip.t).any(|f| f.output == flip.output);
    if let (Some(picture), Some(film)) = (picture, log.recording.as_mut()) {
        film.push((flip.t, flip.output, picture));
    }
    log.frames.push(frame);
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
        let line =
            "      KMS thread-5376    [002] d....    73.771367: commit: (drm_atomic_helper_swap_state+0x0/0x3e0)";
        assert_eq!(commit(line), Some(73_771_367_000));
        assert_eq!(Event::parse(line), None);
    }

    /// A flip at `t` on output 0 that found `fb` a tenth of a refresh later, and what the look at it saw.
    fn seen(t: u64, fb: u32, ppm: u32) -> (Flip, Frame) {
        let flip = Flip { t, output: 0, seq: 0, looked: false, fb, seen: t + 10 };
        (flip, Frame { t, output: 0, ppm, rows: [0, 0], regions: Vec::new(), cost: 1, sure: true })
    }

    fn times(looks: &[(Flip, Frame)], commits: &[u64]) -> Vec<(u64, u32, bool)> {
        let (flips, frames): (Vec<_>, Vec<_>) = looks.iter().cloned().unzip();
        resolve(&frames, &flips, commits).0.iter().map(|f| (f.t, f.ppm, f.sure)).collect()
    }

    #[test]
    fn a_look_that_raced_a_commit_gives_its_change_to_the_next_flip() {
        // Buffer 2 is committed at 105, after the flip at 100 and before the look at 110 asks.
        let looks = [seen(100, 2, 500), seen(200, 2, 0), seen(300, 3, 400)];
        assert_eq!(times(&looks, &[90, 105, 280]), [(200, 500, false), (200, 0, true), (300, 400, true)]);
        // What came at 100 was not seen, so that refresh is not a missed one.
        let (flips, frames): (Vec<_>, Vec<_>) = looks.iter().cloned().unzip();
        assert_eq!(
            resolve(&frames, &flips, &[90, 105, 280]).1.iter().map(|f| f.looked).collect::<Vec<_>>(),
            [false, true, true]
        );
        // The same without the race: a desktop that shows one buffer twice.
        assert_eq!(times(&looks, &[90, 180, 280])[0], (100, 500, true));
        // The commit was for the other screen, because this one went on to another buffer.
        let looks = [seen(100, 1, 500), seen(200, 2, 300)];
        assert_eq!(times(&looks, &[90, 105, 180])[0], (100, 500, true));
        // Two races in a row leave it open.
        assert!(!times(&looks, &[90, 105, 205])[0].2);
    }

    #[test]
    fn a_change_after_an_unseen_flip_is_not_sure() {
        let mut looks = [seen(100, 1, 500), seen(200, 2, 300), seen(300, 3, 300)].to_vec();
        let (flips, mut frames): (Vec<_>, Vec<_>) = looks.drain(..).unzip();
        frames.remove(1);
        let (frames, flips) = resolve(&frames, &flips, &[]);
        assert_eq!(frames.iter().map(|f| f.sure).collect::<Vec<_>>(), [true, false]);
        assert_eq!(flips.iter().map(|f| f.looked).collect::<Vec<_>>(), [true, false, true]);
    }

    #[test]
    fn a_flip_finds_its_card() {
        // Two cards whose counters stand at the same refresh, with their events through each other.
        let trace = "\
          <idle>-0       [001] d.h2.     8.351778: drm_vblank_event_delivered: file=0, crtc=0, seq=4
          <idle>-0       [000] d.h2.     8.351779: drm_vblank_event_delivered: file=0, crtc=0, seq=4
          <idle>-0       [001] d.h2.     8.351789: sent: (drm_send_event_helper+0x4/0x160) dev=0xa1
          <idle>-0       [000] d.h2.     8.351790: sent: (drm_send_event_helper+0x4/0x160) dev=0xb2
          <idle>-0       [000] d.h2.     8.400000: drm_vblank_event_delivered: file=0, crtc=0, seq=7
CPU:0 [LOST 3 EVENTS]
          <idle>-0       [000] d.h2.     8.500000: sent: (drm_send_event_helper+0x4/0x160) dev=0xb2";
        let mut waiting = HashMap::new();
        let found: Vec<_> = trace
            .lines()
            .filter_map(|l| delivered(l, &mut waiting))
            .map(|f| f.map(|(e, d)| (e.t, d)).unwrap())
            .collect();
        assert_eq!(found, [(8_351_778_000, "0xa1".into()), (8_351_779_000, "0xb2".into())]);
        // A second event without a card for the first.
        let event = trace.lines().next().unwrap();
        assert!(delivered(event, &mut waiting).is_none());
        assert!(delivered(event, &mut waiting).unwrap().is_err());
    }

    #[test]
    fn the_cards_are_those_this_thread_asked() {
        let trace = "# tracer: nop
            labd-1009    [005] d....     8.148634: asked: (drm_mode_getcrtc+0x0/0x174) dev=0xa1
      KMS thread-420     [000] d..1.     8.148640: asked: (drm_mode_getcrtc+0x0/0x174) dev=0xb2
            labd-1009    [005] d....     8.148671: asked: (drm_mode_getcrtc+0x0/0x174) dev=0xb2";
        assert_eq!(asked(trace, 1009), ["0xa1", "0xb2"]);
    }
}
