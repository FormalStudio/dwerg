//! The pointer of a cast by itself, for a reader that draws it.

use std::{fs::File, os::fd::AsFd, os::unix::fs::FileExt};

use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    QueueHandle,
    protocol::{wl_buffer::WlBuffer, wl_shm::Format as Order, wl_shm::WlShm},
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1,
    ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
    ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
};

use super::{
    format::BYTES,
    state::{Of, State},
};

/// What the reader is told of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    pub at: (i32, i32),
    pub hotspot: (i32, i32),
    pub size: (u32, u32),
    /// Four bytes each in the order blue, green, red and alpha, which the others are multiplied with.
    pub pixels: Vec<u8>,
}

/// Memory for its picture.
struct Memory {
    file: File,
    buffer: WlBuffer,
    size: (u32, u32),
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

pub(super) struct Pointer {
    follows: ExtImageCopyCaptureCursorSessionV1,
    session: ExtImageCopyCaptureSessionV1,
    /// The size that its next picture has.
    pub size: (u32, u32),
    memory: Option<Memory>,
    frame: Option<ExtImageCopyCaptureFrameV1>,
    is_there: bool,
    seen: Seen,
    /// Whether it is different from what the reader was told.
    pub is_new: bool,
}

impl Drop for Pointer {
    fn drop(&mut self) {
        self.frame.take().iter().for_each(ExtImageCopyCaptureFrameV1::destroy);
        self.session.destroy();
        self.follows.destroy();
    }
}

impl Pointer {
    pub fn new(follows: ExtImageCopyCaptureCursorSessionV1, stream: usize, handle: &QueueHandle<State>) -> Self {
        let session = follows.get_capture_session(handle, Of::Pointer(stream));
        Self {
            follows,
            session,
            size: (0, 0),
            memory: None,
            frame: None,
            is_there: false,
            seen: Seen::default(),
            is_new: true,
        }
    }

    /// It, when it is over what is cast and its picture is known.
    pub fn seen(&self) -> Option<&Seen> {
        Some(&self.seen).filter(|seen| self.is_there && !seen.pixels.is_empty())
    }

    pub fn enters(&mut self, is_there: bool) {
        (self.is_there, self.is_new) = (is_there, true);
    }

    pub fn moves(&mut self, at: (i32, i32)) {
        self.is_new |= self.seen.at != at;
        self.seen.at = at;
    }

    pub fn is_held_at(&mut self, hotspot: (i32, i32)) {
        self.is_new |= self.seen.hotspot != hotspot;
        self.seen.hotspot = hotspot;
    }

    /// Asks for its picture, which comes when that is another one. One that is asked for already is enough.
    pub fn ask(&mut self, stream: usize, shm: &WlShm, handle: &QueueHandle<State>) {
        if self.frame.is_some() || self.size.0 == 0 || self.size.1 == 0 {
            return;
        }
        if self.memory.as_ref().is_none_or(|memory| memory.size != self.size) {
            self.memory = make(self.size, shm, handle)
                .inspect_err(|error| tracing::error!("a cast has no pointer: {error}"))
                .ok();
        }
        let Some(memory) = &self.memory else { return };
        let [width, height] = [self.size.0, self.size.1].map(u32::cast_signed);
        let frame = self.session.create_frame(handle, Of::Pointer(stream));
        frame.attach_buffer(&memory.buffer);
        frame.damage_buffer(0, 0, width, height);
        frame.capture();
        self.frame = Some(frame);
    }

    /// The picture that was asked for is there, or there is none this time.
    pub fn comes(&mut self, is_there: bool) {
        self.frame.take().iter().for_each(ExtImageCopyCaptureFrameV1::destroy);
        let Some(memory) = self.memory.as_ref().filter(|_| is_there) else { return };
        let mut pixels = vec![0; (memory.size.0 * memory.size.1 * BYTES) as usize];
        if let Err(error) = memory.file.read_exact_at(&mut pixels, 0) {
            tracing::error!("the picture of the pointer is not read: {error}");
            return;
        }
        (self.seen.size, self.seen.pixels, self.is_new) = (memory.size, pixels, true);
    }
}

fn make(size: (u32, u32), shm: &WlShm, handle: &QueueHandle<State>) -> rustix::io::Result<Memory> {
    let [width, height, stride] = [size.0, size.1, size.0 * BYTES].map(u32::cast_signed);
    let file = File::from(memfd_create("dwerg-cast-pointer", MemfdFlags::CLOEXEC)?);
    rustix::fs::ftruncate(&file, u64::from(size.0 * size.1 * BYTES))?;
    let pool = shm.create_pool(file.as_fd(), stride * height, handle, ());
    let buffer = pool.create_buffer(0, width, height, stride, Order::Argb8888, handle, ());
    pool.destroy();
    Ok(Memory { file, buffer, size })
}
