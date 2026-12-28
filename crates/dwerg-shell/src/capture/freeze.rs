//! The display and each window on it, at native size, from the shell's own connection.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    future::poll_fn,
    os::{fd::AsFd, unix::fs::FileExt},
    pin::Pin,
    sync::Arc,
    task::Poll,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use async_io::Timer;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use image::RgbaImage;
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::GlobalList,
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_display::WlDisplay,
        wl_output::{self, WlOutput},
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};

/// The registry and wl_shm live as long as GPUI does. Neither can always be released after a shot.
pub(crate) type Source = (Connection, Arc<GlobalList>, WlShm);

// The compositor accepts at most sixteen pending pictures per client.
const BATCH: usize = 16;
const WINDOW_BYTES: usize = 128 * 1024 * 1024;

/// None is the display. A missing window is never replaced with a piece of it.
type Target = Option<u32>;
type Pictures = (RgbaImage, BTreeMap<u32, RgbaImage>);

struct Shot {
    name: String,
    output: Option<WlOutput>,
    display: WlDisplay,
    synced: bool,
    batch: Vec<Session>,
    budget: Budget,
    deadline: Instant,
}

struct Session {
    id: Target,
    object: ExtImageCopyCaptureSessionV1,
    size: Option<(u32, u32)>,
    xrgb: bool,
    told: bool,
    ready: Option<bool>,
    copy: Option<Copying>,
}

struct Copying {
    frame: ExtImageCopyCaptureFrameV1,
    buffer: WlBuffer,
    file: File,
    size: (u32, u32),
    bytes: usize,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(copy) = &self.copy {
            copy.frame.destroy();
            copy.buffer.destroy();
        }
        self.object.destroy();
    }
}

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Still(Option<u32>),
    Video(u32, Option<u32>),
}

pub(super) fn take(
    (connection, globals, shm): Source,
    name: &str,
    desktop: Option<DwergDesktopV1>,
    windows: Vec<u32>,
    purpose: Purpose,
) -> Result<Pictures> {
    let mut queue = connection.new_event_queue::<Shot>();
    let handle = queue.handle();
    let outputs = globals
        .contents()
        .clone_list()
        .into_iter()
        .filter(|global| global.interface == WlOutput::interface().name && global.version >= 4)
        .map(|global| globals.registry().bind::<WlOutput, _, _>(global.name, 4, &handle, ()))
        .collect::<Vec<_>>();
    let mut shot = Shot {
        name: name.into(),
        output: None,
        display: connection.display(),
        synced: false,
        batch: Vec::with_capacity(BATCH),
        budget: Budget { remaining: WINDOW_BYTES, scratch: 0 },
        deadline: Instant::now() + Duration::from_secs(3),
    };
    let result = shot.capture(&globals, &shm, &mut queue, desktop, windows, purpose);
    drop(shot);
    for output in outputs {
        output.release();
    }
    crate::surface::wake_gpui(&connection)?;
    result
}

impl Shot {
    // GPUI reads the socket. A second blocking reader could sleep just as GPUI queued our last event.
    // Share one deadline across all batches. A window that misses it cannot take the display away.
    fn wait(&mut self, queue: &mut EventQueue<Self>, until: impl Fn(&Self) -> bool) -> Result<()> {
        queue.flush()?;
        let mut timeout = Timer::at(self.deadline);
        async_io::block_on(poll_fn(|cx| {
            if let Poll::Ready(Err(error)) = queue.poll_dispatch_pending(cx, self) {
                return Poll::Ready(Err(error.into()));
            }
            if until(self) || Pin::new(&mut timeout).poll(cx).is_ready() { Poll::Ready(Ok(())) } else { Poll::Pending }
        }))
    }

    // Dwerg sends each output name and the constraints of each session at creation.
    // After this reply a missing window can be skipped without delaying the display.
    fn sync(&mut self, queue: &mut EventQueue<Self>) -> Result<()> {
        self.synced = false;
        self.display.sync(&queue.handle(), ());
        self.wait(queue, |shot| shot.synced)
    }

    fn capture(
        &mut self,
        globals: &GlobalList,
        shm: &WlShm,
        queue: &mut EventQueue<Self>,
        desktop: Option<DwergDesktopV1>,
        windows: Vec<u32>,
        purpose: Purpose,
    ) -> Result<Pictures> {
        self.sync(queue)?;
        let output = self.output.as_ref().context("the display is gone")?;
        let handle = queue.handle();
        let source = if let Purpose::Video(id, window) = purpose {
            desktop
                .as_ref()
                .filter(|d| d.version() >= 9)
                .context("recording needs a newer compositor")?
                .recording_source(id, window.unwrap_or(0), &handle, ())
        } else if let Purpose::Still(Some(serial)) = purpose {
            desktop.as_ref().filter(|d| d.version() >= 6).context("no frozen display")?.capture_frozen(
                serial,
                &handle,
                (),
            )
        } else {
            let outputs: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&handle, 1..=1, ())?;
            let source = outputs.create_source(output, &handle, ());
            outputs.destroy();
            source
        };
        let copies: Result<ExtImageCopyCaptureManagerV1, _> = globals.bind(&handle, 1..=1, ());
        let copies = copies.inspect_err(|_| source.destroy())?;
        let mut seen = BTreeSet::new();
        let windows = windows
            .into_iter()
            .filter(|id| seen.insert(*id))
            .filter_map(|id| Some((Some(id), desktop.as_ref()?.capture_window(id, &handle, ()))));
        let mut sources = std::iter::once((None, source)).chain(windows);
        let mut screen = None;
        let mut clients = BTreeMap::new();
        let result = loop {
            for (id, source) in sources.by_ref().take(BATCH) {
                let options =
                    if matches!(purpose, Purpose::Video(..)) { Options::PaintCursors } else { Options::empty() };
                let object = copies.create_session(&source, options, &handle, id);
                source.destroy();
                let session = Session { id, object, size: None, xrgb: false, told: false, ready: None, copy: None };
                self.batch.push(session);
            }
            if self.batch.is_empty() {
                break Ok(());
            }
            if let Err(error) = self.collect(queue, shm, &mut screen, &mut clients) {
                break Err(error);
            }
            if self.budget.remaining == 0 || Instant::now() >= self.deadline {
                break Ok(());
            }
        };
        copies.destroy();
        result?;
        Ok((screen.context("the display did not send a picture")?, clients))
    }

    fn collect(
        &mut self,
        queue: &mut EventQueue<Self>,
        shm: &WlShm,
        screen: &mut Option<RgbaImage>,
        clients: &mut BTreeMap<u32, RgbaImage>,
    ) -> Result<()> {
        self.sync(queue)?;
        self.budget.scratch = 0;
        // Front to back, so the top window has first call on the available space.
        for session in &mut self.batch {
            match session.ask(shm, &queue.handle(), &mut self.budget) {
                Ok(copy) => session.copy = Some(copy),
                Err(error) if session.id.is_none() => return Err(error),
                Err(_) => session.ready = Some(false),
            }
        }
        self.wait(queue, |shot| shot.batch.iter().all(|session| session.ready.is_some()))?;
        for session in self.batch.drain(..) {
            match session.id {
                None => *screen = Some(session.image()?),
                Some(id) => {
                    if let Ok(picture) = session.image() {
                        clients.insert(id, picture);
                    } else if let Some(copy) = &session.copy {
                        self.budget.remaining += copy.bytes;
                    }
                }
            }
        }
        Ok(())
    }
}

struct Budget {
    remaining: usize,
    scratch: usize,
}

impl Budget {
    // Read back one window at a time. Its shared buffer and its RGBA copy briefly coexist.
    fn reserve(&mut self, bytes: usize) -> Result<()> {
        let largest = self.scratch.max(bytes);
        ensure!(bytes + largest <= self.remaining, "window pictures are full");
        self.remaining -= bytes;
        self.scratch = largest;
        Ok(())
    }
}

impl Session {
    fn ask(&self, shm: &WlShm, handle: &QueueHandle<Shot>, budget: &mut Budget) -> Result<Copying> {
        ensure!(self.told && self.xrgb && self.ready.is_none(), "no XRGB picture is available");
        let (width, height) = self.size.context("the display has no size")?;
        let bytes = length(width, height)?;
        let file = File::from(memfd_create("dwerg-screenshot", MemfdFlags::CLOEXEC)?);
        file.set_len(bytes as u64)?;
        if self.id.is_some() {
            budget.reserve(bytes as usize)?;
        }
        let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
        let (w, h) = (width.cast_signed(), height.cast_signed());
        let buffer = pool.create_buffer(0, w, h, w * 4, Format::Xrgb8888, handle, ());
        pool.destroy();
        let frame = self.object.create_frame(handle, self.id);
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, w, h);
        frame.capture();
        Ok(Copying { frame, buffer, file, size: (width, height), bytes: bytes as usize })
    }

    fn image(&self) -> Result<RgbaImage> {
        ensure!(self.ready == Some(true), "the picture could not be taken");
        let copy = self.copy.as_ref().context("the picture has no buffer")?;
        let mut pixels = vec![0; copy.bytes];
        copy.file.read_exact_at(&mut pixels, 0)?;
        opaque(&mut pixels);
        RgbaImage::from_raw(copy.size.0, copy.size.1, pixels).context("the picture has the wrong size")
    }
}

fn length(width: u32, height: u32) -> Result<i32> {
    let bytes = width.checked_mul(height).and_then(|n| n.checked_mul(4)).filter(|n| *n > 0);
    Ok(i32::try_from(bytes.context("invalid screenshot dimensions")?)?)
}

fn opaque(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
}

delegate_noop!(Shot: ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(Shot: ExtImageCaptureSourceV1);
delegate_noop!(Shot: ExtImageCopyCaptureManagerV1);
delegate_noop!(Shot: WlShmPool);
delegate_noop!(Shot: ignore WlBuffer);

impl Dispatch<WlCallback, ()> for Shot {
    fn event(shot: &mut Self, _: &WlCallback, _: wl_callback::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        shot.synced = true;
    }
}

impl Dispatch<WlOutput, ()> for Shot {
    fn event(
        shot: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && name == shot.name
        {
            shot.output = Some(output.clone());
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, Target> for Shot {
    fn event(
        shot: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        id: &Target,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event::*;
        let Some(shot) = shot.batch.iter_mut().find(|session| session.id == *id) else { return };
        match event {
            BufferSize { width, height } => shot.size = Some((width, height)),
            ShmFormat { format: WEnum::Value(Format::Xrgb8888) } => shot.xrgb = true,
            Done => shot.told = true,
            Stopped if shot.ready.is_none() => shot.ready = Some(false),
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, Target> for Shot {
    fn event(
        shot: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        id: &Target,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event::*;
        let Some(shot) = shot.batch.iter_mut().find(|session| session.id == *id) else { return };
        match event {
            Ready => shot.ready = Some(true),
            Failed { .. } => shot.ready = Some(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_window_needs_room_for_both_buffers_at_once() -> Result<()> {
        let mut budget = Budget { remaining: 100, scratch: 0 };
        budget.reserve(30)?;
        assert!(budget.reserve(40).is_err());
        budget.reserve(29)?;
        budget.reserve(11)?;
        assert!(budget.reserve(1).is_err());
        budget.scratch = 0;
        budget.reserve(15)?;
        Ok(())
    }

    #[test]
    fn the_unused_byte_never_dims_blue() {
        let mut pixels = [216, 82, 2, 2, 255, 0, 0, 0, 0, 0, 255, 255];
        opaque(&mut pixels);
        assert_eq!(pixels, [2, 82, 216, 255, 0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn the_buffer_must_fit_wayland_signed_sizes() -> Result<()> {
        assert_eq!(length(3024, 1964)?, 3024 * 1964 * 4);
        for (width, height) in [(0, 1440), (1, 0), (u32::MAX, 2), (1 << 29, 1)] {
            assert!(length(width, height).is_err());
        }
        Ok(())
    }
}
