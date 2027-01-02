//! The pictures of the compositor, one after another from one session.

use std::{
    future::{Future, poll_fn},
    os::fd::AsFd,
    pin::{Pin, pin},
    ptr::NonNull,
    sync::{Arc, mpsc::Sender},
    task::Poll,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use async_channel::Receiver;
use async_io::Timer;
use rustix::{
    fs::{MemfdFlags, ftruncate, memfd_create},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::WlOutput,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::{
    ext::{
        image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        image_copy_capture::v1::client::{
            ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
            ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
            ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
        },
    },
    xdg::xdg_output::zv1::client::{
        zxdg_output_manager_v1::ZxdgOutputManagerV1,
        zxdg_output_v1::{self, ZxdgOutputV1},
    },
};

use crate::{Ask, Heard, RATE, picture::Part};

/// One is written, one is read, and one waits between them.
const BUFFERS: usize = 3;

/// How long the first picture may take.
const PATIENCE: Duration = Duration::from_secs(3);

/// The number of a session, and that of one of its buffers.
pub(crate) type Place = (u32, usize);

/// A picture in memory that the compositor does not write to before its place is given back.
pub(crate) struct Shot {
    pub place: Place,
    memory: Arc<Memory>,
    pub size: (usize, usize),
    /// What of it is filmed.
    pub region: Part,
    /// What is different from the one before. All of it when the size or the region is.
    pub changed: Part,
    pub at: Duration,
}

impl Shot {
    /// Rows of blue, green, red and a byte that means nothing.
    pub fn pixels(&self) -> &[u8] {
        // SAFETY: the mapping has this length and lives as long as `memory`. The compositor wrote it before it said so, and is
        // asked to write again only after `place` came back, which drops the shot.
        unsafe { std::slice::from_raw_parts(self.memory.start.as_ptr(), self.memory.length) }
    }

    #[cfg(test)]
    pub fn of(pixels: &[u8], size: (usize, usize), region: Part, changed: Part) -> Self {
        let memory = Memory::new(pixels.len()).unwrap().1;
        // SAFETY: it is as long as the pixels, and nobody else has it.
        unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), memory.start.as_ptr(), pixels.len()) };
        Self { place: (0, 0), memory: Arc::new(memory), size, region, changed, at: Duration::ZERO }
    }
}

struct Memory {
    start: NonNull<u8>,
    length: usize,
}

// SAFETY: it is plain memory that is not bound to a thread. Who may read it when is said in `Shot::pixels`.
unsafe impl Send for Memory {}
// SAFETY: as above.
unsafe impl Sync for Memory {}

impl Memory {
    fn new(length: usize) -> Result<(rustix::fd::OwnedFd, Self)> {
        let file = memfd_create("dwerg-film", MemfdFlags::CLOEXEC)?;
        ftruncate(&file, length as u64)?;
        // SAFETY: a new mapping at a place of the kernel's choice.
        let start = unsafe {
            mmap(std::ptr::null_mut(), length, ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED, &file, 0)?
        };
        let start = NonNull::new(start.cast()).context("no memory")?;
        Ok((file, Self { start, length }))
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: it was mapped with this length, and nothing has a reference into it any more.
        if let Err(error) = unsafe { munmap(self.start.as_ptr().cast(), self.length) } {
            tracing::warn!("a buffer stays mapped: {error}");
        }
    }
}

struct Buffer {
    wayland: WlBuffer,
    memory: Arc<Memory>,
    /// What has changed since it was written.
    old: Part,
}

impl Buffer {
    fn new((width, height): (u32, u32), shm: &WlShm, handle: &QueueHandle<State>) -> Result<Self> {
        let bytes = width.checked_mul(height).and_then(|pixels| pixels.checked_mul(4)).filter(|bytes| *bytes > 0);
        let bytes = i32::try_from(bytes.context("the picture has no size")?)?;
        let (file, memory) = Memory::new(bytes as usize)?;
        let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
        let (width, height) = (width.cast_signed(), height.cast_signed());
        let wayland = pool.create_buffer(0, width, height, width * 4, Format::Xrgb8888, handle, ());
        pool.destroy();
        Ok(Self { wayland, memory: Arc::new(memory), old: Part::whole((width as usize, height as usize)) })
    }
}

/// What the compositor has said.
#[derive(Default)]
struct State {
    /// Something since it was looked at last.
    is_new: bool,
    /// The name and the logical size of each display.
    displays: Vec<(String, (i32, i32))>,
    /// The number of the session that is heard.
    number: u32,
    said: Said,
}

/// The same of a session.
#[derive(Default)]
struct Said {
    size: (u32, u32),
    has_order: bool,
    is_told: bool,
    is_over: bool,
    /// Of the picture that was asked for.
    is_ready: Option<bool>,
    changed: Part,
    at: Duration,
}

/// Which buffer is written next, and when. It has no clock of its own.
struct Turns {
    /// Those of this session that can be written.
    free: Vec<usize>,
    /// The one that is written.
    writes: Option<usize>,
    has_buffers: bool,
    /// Pictures that have not come back, those of sessions before this one too. They keep their memory until then.
    away: usize,
    due: Instant,
}

impl Turns {
    fn new(now: Instant) -> Self {
        Self { free: Vec::new(), writes: None, has_buffers: false, away: 0, due: now }
    }

    /// Another session begins, without buffers.
    fn anew(&mut self) {
        self.free.clear();
        (self.writes, self.has_buffers) = (None, false);
    }

    /// Whether the session gets its buffers now. Those before it are all gone then, however often the size changes.
    fn fill(&mut self) -> bool {
        if self.has_buffers || self.away > 0 {
            return false;
        }
        self.free.extend(0..BUFFERS);
        self.has_buffers = true;
        true
    }

    /// The buffer to ask for a picture in, if it is time for one.
    fn next(&mut self, now: Instant) -> Option<usize> {
        if self.wakes()? > now {
            return None;
        }
        self.writes = Some(self.free.swap_remove(0));
        // In step with the last ones, so that there are never more in a second.
        self.due = (self.due + Duration::from_secs(1) / RATE).max(now);
        self.writes
    }

    /// When the next picture is asked for, if that waits for nothing else.
    fn wakes(&self) -> Option<Instant> {
        (self.writes.is_none() && !self.free.is_empty()).then_some(self.due)
    }

    /// The picture is there and goes on its way.
    fn sent(&mut self) -> Option<usize> {
        let written = self.writes.take()?;
        self.away += 1;
        Some(written)
    }

    fn back(&mut self, number: usize, is_of_this_session: bool) {
        self.away -= 1;
        if is_of_this_session {
            self.free.push(number);
        }
    }
}

struct Session {
    object: ExtImageCopyCaptureSessionV1,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    buffers: Vec<Buffer>,
    /// The size of the buffers and what of it is filmed.
    takes: Option<((u32, u32), Part)>,
    is_first: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(frame) = &self.frame {
            frame.destroy();
        }
        self.object.destroy();
        self.buffers.iter().for_each(|buffer| buffer.wayland.destroy());
    }
}

/// What goes back to the compositor at the end.
struct Objects {
    source: ExtImageCaptureSourceV1,
    copies: ExtImageCopyCaptureManagerV1,
    displays: Vec<(WlOutput, ZxdgOutputV1)>,
}

impl Objects {
    fn new(ask: &Ask, state: &mut State, handle: &QueueHandle<State>) -> Result<Self> {
        let copies = ask.globals.bind(handle, 1..=1, ())?;
        let source = ask.desktop.recording_source(ask.output, ask.window.unwrap_or(0), handle, ());
        let mut objects = Self { source, copies, displays: Vec::new() };
        if ask.region.is_some() {
            // Before the session, so that what it says of a display comes first at each change as well.
            let sizes: ZxdgOutputManagerV1 = ask.globals.bind(handle, 3..=3, ())?;
            let all = ask.globals.contents().clone_list();
            for global in all.iter().filter(|global| global.interface == WlOutput::interface().name) {
                let display = ask.globals.registry().bind(global.name, global.version.min(4), handle, ());
                let size = sizes.get_xdg_output(&display, handle, state.displays.len());
                state.displays.push(Default::default());
                objects.displays.push((display, size));
            }
            sizes.destroy();
        }
        Ok(objects)
    }

    /// Begins anew, and nothing of the session before is heard any more.
    fn session(&self, state: &mut State, handle: &QueueHandle<State>) -> Session {
        state.number += 1;
        state.said = Said::default();
        Session {
            object: self.copies.create_session(&self.source, Options::PaintCursors, handle, state.number),
            frame: None,
            buffers: Vec::new(),
            takes: None,
            is_first: true,
        }
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        self.source.destroy();
        self.copies.destroy();
        for (display, size) in &self.displays {
            size.destroy();
            if display.version() >= 3 {
                display.release();
            }
        }
    }
}

/// Sends pictures until `freed` is closed or there are no more.
pub(crate) fn run(ask: &Ask, tell: &Sender<Heard>, freed: &Receiver<Place>) -> Result<()> {
    let mut queue = ask.connection.new_event_queue::<State>();
    let result = pictures(ask, &mut queue, tell, freed);
    // What was given back has to arrive, also when nobody else writes to the socket.
    queue.flush()?;
    (ask.wake)(&ask.connection)?;
    result
}

fn pictures(ask: &Ask, queue: &mut EventQueue<State>, tell: &Sender<Heard>, freed: &Receiver<Place>) -> Result<()> {
    let handle = queue.handle();
    ensure!(ask.desktop.version() >= 9, "filming needs a newer compositor");
    let mut state = State::default();
    // One source for all sessions: the compositor gives none for a window that no workspace shows at the moment.
    let objects = Objects::new(ask, &mut state, &handle)?;
    let mut session = objects.session(&mut state, &handle);
    let patience = Instant::now() + PATIENCE;
    let (mut turns, mut is_first) = (Turns::new(Instant::now()), true);
    loop {
        if state.said.is_over {
            ensure!(!is_first, "what was to be filmed is gone");
            return Ok(());
        }
        if state.said.is_told {
            let size = state.said.size;
            let region = match &ask.region {
                Some(region) => {
                    let display = state.displays.iter().find(|(name, _)| *name == region.display);
                    region.within(display.context("the display is gone")?.1, size)
                }
                None => Part::whole((size.0 as usize, size.1 as usize)),
            };
            if session.takes.is_some_and(|takes| takes != (size, region)) {
                // What is on its way is of the old size or place.
                session = objects.session(&mut state, &handle);
                turns.anew();
            } else if turns.fill() {
                ensure!(state.said.has_order, "no picture in shared memory");
                for _ in 0..BUFFERS {
                    session.buffers.push(Buffer::new(size, &ask.shm, &handle)?);
                }
                session.takes = Some((size, region));
            }
        }
        if let Some(is_ready) = state.said.is_ready.take() {
            if let Some(frame) = session.frame.take() {
                frame.destroy();
            }
            if !is_ready {
                ensure!(!is_first, "the picture could not be taken");
                return Ok(());
            }
            let ((width, height), region) = session.takes.context("a picture without a size")?;
            let size = (width as usize, height as usize);
            let mut changed = std::mem::take(&mut state.said.changed).within(Part::whole(size));
            if std::mem::take(&mut session.is_first) {
                changed = Part::whole(size);
            }
            is_first = false;
            for buffer in &mut session.buffers {
                buffer.old = buffer.old.with(changed);
            }
            let number = turns.sent().context("a picture that was not asked for")?;
            let written = &mut session.buffers[number];
            written.old = Part::default();
            let (place, memory) = ((state.number, number), written.memory.clone());
            let shot = Shot { place, memory, size, region, changed, at: state.said.at };
            if tell.send(Heard::Shot(shot)).is_err() {
                return Ok(());
            }
        }
        let now = Instant::now();
        if let Some(number) = turns.next(now) {
            let Buffer { wayland, old, .. } = &session.buffers[number];
            let frame = session.object.create_frame(&handle, state.number);
            frame.attach_buffer(wayland);
            // The compositor takes nothing at all for all of it.
            let old = if old.is_empty() { Part { left: 0, top: 0, right: 1, bottom: 1 } } else { *old };
            let [left, top, right, bottom] = [old.left, old.top, old.right, old.bottom].map(|side| side as i32);
            frame.damage_buffer(left, top, right - left, bottom - top);
            frame.capture();
            session.frame = Some(frame);
            queue.flush()?;
            (ask.wake)(&ask.connection)?;
        }
        let until = turns.wakes().or(is_first.then_some(patience));
        if is_first && now >= patience {
            bail!("no picture came");
        }
        queue.flush()?;
        if !wait(queue, &mut state, freed, &mut turns, until)? {
            return Ok(());
        }
    }
}

/// Waits for the compositor, for a buffer or for a time. Returns false when nobody wants pictures any more.
///
/// Another thread reads the socket. Whoever else read it could sleep just as that one had sorted the last event.
fn wait(
    queue: &mut EventQueue<State>,
    state: &mut State,
    freed: &Receiver<Place>,
    turns: &mut Turns,
    until: Option<Instant>,
) -> Result<bool> {
    let mut timer = until.map(Timer::at);
    let mut back = pin!(freed.recv());
    async_io::block_on(poll_fn(|cx| {
        if let Poll::Ready(Err(error)) = queue.poll_dispatch_pending(cx, state) {
            return Poll::Ready(Err(error.into()));
        }
        match back.as_mut().poll(cx) {
            Poll::Ready(Ok((session, number))) => {
                turns.back(number, session == state.number);
                return Poll::Ready(Ok(true));
            }
            Poll::Ready(Err(_)) => return Poll::Ready(Ok(false)),
            Poll::Pending => {}
        }
        let is_due = timer.as_mut().is_some_and(|timer| Pin::new(timer).poll(cx).is_ready());
        if std::mem::take(&mut state.is_new) || is_due { Poll::Ready(Ok(true)) } else { Poll::Pending }
    }))
}

delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ZxdgOutputManagerV1);
delegate_noop!(State: ignore WlOutput);
delegate_noop!(State: ignore WlBuffer);

impl Dispatch<ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        number: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zxdg_output_v1::Event::*;
        let (name, size) = &mut state.displays[*number];
        match event {
            Name { name: new } => *name = new,
            LogicalSize { width, height } => (state.is_new, *size) = (true, (width, height)),
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event::*;
        if *number != state.number {
            return;
        }
        state.is_new = true;
        match event {
            BufferSize { width, height } => state.said.size = (width, height),
            ShmFormat { format: WEnum::Value(Format::Xrgb8888) } => state.said.has_order = true,
            Done => state.said.is_told = true,
            Stopped => state.said.is_over = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        number: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event::*;
        if *number != state.number {
            return;
        }
        match event {
            Damage { x, y, width, height } => {
                let [left, top, right, bottom] =
                    [x, y, x.saturating_add(width), y.saturating_add(height)].map(|side| side.max(0) as usize);
                state.said.changed = state.said.changed.with(Part { left, top, right, bottom });
            }
            PresentationTime { tv_sec_hi, tv_sec_lo, tv_nsec } => {
                state.said.at = Duration::new(u64::from(tv_sec_hi) << 32 | u64::from(tv_sec_lo), tv_nsec);
            }
            Ready => (state.is_new, state.said.is_ready) = (true, Some(true)),
            Failed { .. } => (state.is_new, state.said.is_ready) = (true, Some(false)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        process::Command,
        sync::{
            Weak,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
    };

    use super::*;
    use crate::{
        Work,
        child::Child,
        encode::{Encoder, Kind},
    };

    const MS: Duration = Duration::from_millis(1);

    type New = fn(&Sender<Heard>) -> Result<Encoder>;

    /// How many pictures are asked for in ten seconds of a display that shows this many in one. Its first refresh comes
    /// after `phase`, and each picture is encoded for 8 ms. The time is counted here, so how fast this runs changes nothing.
    fn asked(shown: u32, phase: Duration) -> usize {
        let (begin, period) = (Instant::now(), Duration::from_secs(1) / shown);
        let (mut turns, mut now, mut count) = (Turns::new(begin), begin, 0);
        let (mut ready, mut encoded) = (None, VecDeque::new());
        assert!(turns.fill());
        while now < begin + Duration::from_secs(10) {
            if ready.take_if(|at| *at <= now).is_some() {
                encoded.push_back((now + 8 * MS, turns.sent().unwrap()));
            }
            while let Some((_, number)) = encoded.pop_front_if(|(at, _)| *at <= now) {
                turns.back(number, true);
            }
            if turns.next(now).is_some() {
                count += 1;
                let refreshes = (now - begin).saturating_sub(phase).as_nanos() / period.as_nanos();
                let shows = begin + phase + period * refreshes as u32;
                ready = Some(if shows > now { shows } else { shows + period });
            }
            let next = [ready, encoded.front().map(|(at, _)| *at), turns.wakes()];
            now = next.into_iter().flatten().min().unwrap();
        }
        count
    }

    #[test]
    fn as_many_pictures_are_asked_for_as_a_display_shows_up_to_60_in_a_second() {
        for phase in [0, 5, 16] {
            for (shown, wanted) in [(30, 300), (50, 500), (60, 600), (144, 600)] {
                let count = asked(shown, phase * MS);
                assert!(count.abs_diff(wanted) <= 3, "{count} in 10 s of {shown} Hz, {phase} ms later");
            }
        }
    }

    /// Films with an encoder that takes the pictures and says nothing, and with OpenH264 after it. Returns what `pictures`
    /// does until the first packet, and how long that took.
    fn falls_back<T: Send>(
        pictures: impl FnOnce(&Sender<Heard>, &Receiver<Place>, &AtomicBool) -> T + Send,
    ) -> (T, Duration) {
        const SIZE: (usize, usize) = (16, 16);
        let (tell, heard) = mpsc::channel();
        let (free, freed) = async_channel::unbounded();
        let (stop, is_over, mut packets) = (AtomicBool::new(false), AtomicBool::new(false), 0);
        thread::scope(|scope| {
            let (told, is_over, stop) = (tell.clone(), &is_over, &stop);
            let made = scope.spawn(move || pictures(&told, &freed, is_over));
            scope.spawn(move || {
                let limit = Instant::now() + PATIENCE * 4;
                while !is_over.load(Ordering::Acquire) && Instant::now() < limit {
                    thread::sleep(20 * MS);
                }
                stop.store(true, Ordering::Release);
            });
            let sink = |_| {
                packets += 1;
                Ok(())
            };
            let (waiting, times) = (VecDeque::new(), VecDeque::new());
            let mut work = Work { stop, heard, tell, free, waiting, times, last: None, sink };
            let all: [(&str, New); 2] = [
                ("that is silent", |tell| {
                    let script = "cat > /dev/null; exit";
                    Child::start(Command::new("sh").args(["-c", script]), tell).map(Encoder::Child)
                }),
                ("of its own", |tell| Encoder::new(&Kind::OpenH264, SIZE, tell)),
            ];
            let first = Shot::of(&[0; 16 * 16 * 4], SIZE, Part::whole(SIZE), Part::whole(SIZE));
            let begin = Instant::now();
            let film = work.begin_with(&first, all.into_iter());
            let took = begin.elapsed();
            is_over.store(true, Ordering::Release);
            let made = made.join().unwrap();
            assert!(film.unwrap().is_some(), "no other encoder was taken in {took:?}");
            drop(work);
            assert_eq!(packets, 1);
            (made, took)
        })
    }

    #[test]
    fn pictures_that_keep_coming_do_not_hold_the_next_encoder_back() {
        let ((), took) = falls_back(|tell, _, is_over| {
            while !is_over.load(Ordering::Acquire) {
                let (size, whole) = ((16, 16), Part::whole((16, 16)));
                tell.send(Heard::Shot(Shot::of(&[0; 16 * 16 * 4], size, whole, whole))).unwrap();
                thread::sleep(100 * MS);
            }
        });
        assert!(took >= PATIENCE, "{took:?}");
    }

    #[test]
    fn sizes_in_turn_take_no_more_memory_while_an_encoder_is_silent() {
        let (most, _) = falls_back(|tell, freed, is_over| {
            let mut turns = Turns::new(Instant::now());
            // The first picture is there already.
            turns.away = 1;
            let (mut number, mut buffers, mut all) = (0, Vec::new(), Vec::<Weak<Memory>>::new());
            let (mut changes, mut most) = (Instant::now(), 0);
            while !is_over.load(Ordering::Acquire) {
                while let Ok((session, buffer)) = freed.try_recv() {
                    turns.back(buffer, session == number);
                }
                let now = Instant::now();
                if now >= changes {
                    (number, changes) = (number + 1, now + 200 * MS);
                    buffers.clear();
                    turns.anew();
                }
                let size = if number % 2 == 0 { (2560, 1440) } else { (1440, 2560) };
                if turns.fill() {
                    buffers.extend((0..BUFFERS).map(|_| Arc::new(Memory::new(size.0 * size.1 * 4).unwrap().1)));
                    all.extend(buffers.iter().map(Arc::downgrade));
                }
                if turns.next(now).is_some() {
                    let buffer = turns.sent().unwrap();
                    let (place, memory, region) = ((number, buffer), buffers[buffer].clone(), Part::whole(size));
                    let shot = Shot { place, memory, size, region, changed: region, at: Duration::ZERO };
                    tell.send(Heard::Shot(shot)).unwrap();
                }
                most = most.max(all.iter().filter(|memory| memory.strong_count() > 0).count());
                thread::sleep(5 * MS);
            }
            most
        });
        assert!((1..=BUFFERS).contains(&most), "{most} buffers at once");
    }
}
