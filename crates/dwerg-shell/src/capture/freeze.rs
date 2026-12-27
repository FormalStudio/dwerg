//! One upright, native-size picture from the shell's own connection.

use std::{
    fs::File,
    future::poll_fn,
    os::{fd::AsFd, unix::fs::FileExt},
    pin::Pin,
    sync::Arc,
    task::Poll,
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use async_io::Timer;
use image::RgbaImage;
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::GlobalList,
    protocol::{
        wl_buffer::WlBuffer,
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

#[derive(Default)]
struct Shot {
    name: String,
    output: Option<WlOutput>,
    size: Option<(u32, u32)>,
    xrgb: bool,
    told: bool,
    stopped: bool,
    ready: Option<bool>,
}

pub(super) fn take((connection, globals, shm): Source, name: &str, pointer: bool) -> Result<RgbaImage> {
    let mut queue = connection.new_event_queue::<Shot>();
    let handle = queue.handle();
    let outputs = globals
        .contents()
        .clone_list()
        .into_iter()
        .filter(|global| global.interface == WlOutput::interface().name && global.version >= 4)
        .map(|global| globals.registry().bind::<WlOutput, _, _>(global.name, 4, &handle, ()))
        .collect::<Vec<_>>();
    let mut shot = Shot { name: name.into(), ..Shot::default() };
    let result = shot.capture(&connection, &globals, &shm, &mut queue, pointer);
    for output in outputs {
        output.release();
    }
    crate::surface::wake_gpui(&connection)?;
    result
}

impl Shot {
    // GPUI reads the socket. A second blocking reader could sleep just as GPUI queued our last event.
    fn wait(&mut self, queue: &mut EventQueue<Self>, until: impl Fn(&Self) -> bool) -> Result<()> {
        queue.flush()?;
        let mut timeout = Timer::after(Duration::from_secs(3));
        async_io::block_on(poll_fn(|cx| {
            if let Poll::Ready(Err(error)) = queue.poll_dispatch_pending(cx, self) {
                return Poll::Ready(Err(error.into()));
            }
            if until(self) {
                Poll::Ready(Ok(()))
            } else if self.stopped {
                Poll::Ready(Err(anyhow::anyhow!("the display stopped sharing")))
            } else if Pin::new(&mut timeout).poll(cx).is_ready() {
                Poll::Ready(Err(anyhow::anyhow!("the display did not send a picture")))
            } else {
                Poll::Pending
            }
        }))
    }

    fn capture(
        &mut self,
        connection: &Connection,
        globals: &GlobalList,
        shm: &WlShm,
        queue: &mut EventQueue<Self>,
        pointer: bool,
    ) -> Result<RgbaImage> {
        let handle = queue.handle();
        self.wait(queue, |shot| shot.output.is_some())?;
        let output = self.output.as_ref().context("the display is gone")?;
        let outputs: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&handle, 1..=1, ())?;
        let source = outputs.create_source(output, &handle, ());
        outputs.destroy();
        let copies: Result<ExtImageCopyCaptureManagerV1, _> = globals.bind(&handle, 1..=1, ());
        let options = if pointer { Options::PaintCursors } else { Options::empty() };
        let session = copies.map(|copies| {
            let session = copies.create_session(&source, options, &handle, ());
            copies.destroy();
            session
        });
        source.destroy();
        let session = session?;
        let result = self.copy(shm, queue, &session);
        session.destroy();
        connection.flush()?;
        result
    }

    fn copy(
        &mut self,
        shm: &WlShm,
        queue: &mut EventQueue<Self>,
        session: &ExtImageCopyCaptureSessionV1,
    ) -> Result<RgbaImage> {
        self.wait(queue, |shot| shot.told)?;
        ensure!(self.xrgb && !self.stopped, "no XRGB picture is available");
        let (width, height) = self.size.context("the display has no size")?;
        let bytes = length(width, height)?;
        let file = File::from(memfd_create("dwerg-screenshot", MemfdFlags::CLOEXEC)?);
        file.set_len(bytes as u64)?;
        let handle = queue.handle();
        let pool = shm.create_pool(file.as_fd(), bytes, &handle, ());
        let (w, h) = (width.cast_signed(), height.cast_signed());
        let buffer = pool.create_buffer(0, w, h, w * 4, Format::Xrgb8888, &handle, ());
        pool.destroy();
        let frame = session.create_frame(&handle, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, w, h);
        frame.capture();
        let result = self.wait(queue, |shot| shot.ready.is_some());
        frame.destroy();
        buffer.destroy();
        result?;
        ensure!(self.ready == Some(true), "the picture could not be taken");
        let mut pixels = vec![0; bytes as usize];
        file.read_exact_at(&mut pixels, 0)?;
        opaque(&mut pixels);
        RgbaImage::from_raw(width, height, pixels).context("the picture has the wrong size")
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

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for Shot {
    fn event(
        shot: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event::*;
        match event {
            BufferSize { width, height } => shot.size = Some((width, height)),
            ShmFormat { format: WEnum::Value(Format::Xrgb8888) } => shot.xrgb = true,
            Done => shot.told = true,
            Stopped => shot.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for Shot {
    fn event(
        shot: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::Event::*;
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
