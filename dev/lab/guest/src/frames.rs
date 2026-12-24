//! Watches what reaches the screen, from outside either desktop.
//!
//! The kernel reports every completed flip through the `drm_vblank_event_delivered` tracepoint, with
//! the time the display took the frame. After each one the scanout buffer is read back, so a frame
//! that changed nothing visible is told apart from one that did. Cursor movement does not count: the
//! cursor is a plane of its own and leaves the primary buffer alone.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::clock;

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

struct Card(File);

impl Card {
    fn open() -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open("/dev/dri/card0")?;
        // Whoever opens a card nobody holds becomes its master and would keep the desktop off it.
        // SAFETY: DROP_MASTER takes no argument.
        unsafe { libc::ioctl(file.as_raw_fd(), 0x641f) };
        Ok(Self(file))
    }

    fn call<T>(&self, nr: u32, arg: &mut T) -> io::Result<()> {
        // SAFETY: the request encodes the size of the structure it is given.
        let r = unsafe { libc::ioctl(self.0.as_raw_fd(), iowr(nr, size_of::<T>()) as _, arg as *mut T) };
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

    fn map(&self, fb_id: u32) -> io::Result<Mapped<'_>> {
        let mut fb = GetFb2 { fb_id, ..Default::default() };
        self.call(0xCE, &mut fb)?;
        let len = fb.offsets[0] as usize + fb.pitches[0] as usize * fb.height as usize;
        let mapped = self.map_handle(fb.handles[0], len);
        // GETFB2 made a handle for this file, which would otherwise keep the buffer alive.
        let mut close = [fb.handles[0], 0];
        // SAFETY: GEM_CLOSE takes a structure of two u32.
        unsafe { libc::ioctl(self.0.as_raw_fd(), 0x4008_6409u32 as _, close.as_mut_ptr()) };
        Ok(Mapped { ptr: mapped?, len, fb, _card: self })
    }

    fn map_handle(&self, handle: u32, len: usize) -> io::Result<*mut u8> {
        let mut dumb = MapDumb { handle, ..Default::default() };
        let (fd, offset, owned) = match self.call(0xB3, &mut dumb) {
            Ok(()) => (self.0.as_raw_fd(), dumb.offset, false),
            // A buffer imported from somewhere else can only be mapped through its dma-buf.
            Err(_) => {
                let mut prime = [handle, libc::O_CLOEXEC as u32, u32::MAX];
                self.call(0x2d, &mut prime)?;
                (prime[2] as i32, 0, true)
            }
        };
        // SAFETY: a fresh read-only mapping of a buffer of at least `len` bytes.
        let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, offset as _) };
        let result = if p == libc::MAP_FAILED { Err(io::Error::last_os_error()) } else { Ok(p.cast()) };
        if owned {
            // SAFETY: the descriptor came from PRIME_HANDLE_TO_FD above and nothing else has it.
            unsafe { libc::close(fd) };
        }
        result
    }
}

struct Mapped<'a> {
    ptr: *mut u8,
    len: usize,
    fb: GetFb2,
    _card: &'a Card,
}

impl Mapped<'_> {
    fn row(&self, y: usize) -> &[u32] {
        let start = self.fb.offsets[0] as usize + y * self.fb.pitches[0] as usize;
        assert!(start + self.fb.width as usize * 4 <= self.len);
        // SAFETY: in bounds by the assertion, and pitches of 32-bit formats are multiples of four.
        unsafe { std::slice::from_raw_parts(self.ptr.add(start).cast(), self.fb.width as usize) }
    }

    /// The function that turns this buffer's pixels into R, G, B.
    fn decoder(&self) -> io::Result<fn(u32) -> [u8; 3]> {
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

    fn picture(&self, step: usize) -> io::Result<Picture> {
        let rgb = self.decoder()?;
        let (w, h) = (self.fb.width as usize / step, self.fb.height as usize / step);
        let mut data = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            data.extend(self.row(y * step).iter().step_by(step).take(w).flat_map(|p| rgb(*p)));
        }
        Ok(Picture { width: w as u32, height: h as u32, data })
    }
}

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map_handle`, unmapped once.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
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
    pub crtc: u32,
    pub width: u16,
    pub height: u16,
    pub hz: f64,
}

pub struct Watcher {
    shared: Arc<(Mutex<Log>, Condvar)>,
    card: Card,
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
        let (log, card) = (shared.clone(), Card::open()?);
        std::thread::Builder::new().name("frames".into()).spawn(move || {
            let mut seen: Vec<Seen> = Vec::new();
            for line in pipe.lines() {
                let result = line.and_then(|line| match stamp(&line) {
                    Some(t) => look(&card, t, &mut seen, &log),
                    None => Ok(()),
                });
                if let Err(e) = result {
                    log.0.lock().unwrap().error = Some(e.to_string());
                }
            }
        })?;
        Ok(Self { shared, card: Card::open()? })
    }

    pub fn outputs(&self) -> io::Result<Vec<Output>> {
        let mut out = Vec::new();
        for id in self.card.crtcs()? {
            let c = self.card.crtc(id)?;
            if c.mode_valid != 0 {
                let m = &c.mode;
                let total = m.htotal as f64 * m.vtotal as f64;
                let hz = if total > 0.0 { m.clock as f64 * 1000.0 / total } else { m.vrefresh as f64 };
                out.push(Output { crtc: id, width: m.hdisplay, height: m.vdisplay, hz });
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
        let id = *self.card.crtcs()?.get(output).ok_or_else(|| io::Error::other("no such output"))?;
        // The buffer can be flipped away and freed between the two calls.
        for _ in 0..5 {
            let fb = self.card.crtc(id)?.fb_id;
            if fb != 0
                && let Ok(m) = self.card.map(fb)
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

fn look(card: &Card, t: u64, seen: &mut Vec<Seen>, shared: &(Mutex<Log>, Condvar)) -> io::Result<()> {
    for (output, id) in card.crtcs()?.into_iter().enumerate() {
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
        let Ok(m) = card.map(fb) else { continue };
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
            let picture = m.picture(RECORD_STEP)?;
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
