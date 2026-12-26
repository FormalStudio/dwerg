//! The buffers of a cast: memory that the compositor writes and the reader maps, as PipeWire asks for it.

use std::{
    fs::File,
    os::fd::{AsFd, AsRawFd},
    ptr::NonNull,
    slice,
};

use pipewire::{spa::sys, sys::pw_buffer};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use wayland_client::{
    QueueHandle,
    protocol::{wl_buffer::WlBuffer, wl_shm::Format as Order, wl_shm::WlShm},
};

use super::{
    format::{BYTES, Format, POINTER, RECTANGLES},
    pointer::Seen,
    state::State,
};

/// A rectangle of a picture: left, top, right and bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Part {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Part {
    fn whole((width, height): (u32, u32)) -> Self {
        Self { left: 0, top: 0, right: width.cast_signed(), bottom: height.cast_signed() }
    }

    fn with(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// A buffer of PipeWire's by its address, which is its name for as long as it is in the pool.
pub(super) type Raw = NonNull<pw_buffer>;

struct Buffer {
    raw: Raw,
    wayland: WlBuffer,
    _memory: File,
    /// What changed since a picture was written into it.
    old: Option<Part>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.wayland.destroy();
    }
}

/// What a picture is told with.
pub(super) struct About<'a> {
    /// When it was shown, in nanoseconds.
    pub at: i64,
    pub sequence: u64,
    /// What is different in it, or none when there is no new picture and only the pointer moved.
    pub changed: Option<&'a [Part]>,
    pub pointer: Option<&'a Seen>,
}

pub(super) struct Pool {
    shm: WlShm,
    handle: QueueHandle<State>,
    pub format: Option<Format>,
    buffers: Vec<Buffer>,
}

impl Pool {
    pub fn new(shm: WlShm, handle: QueueHandle<State>) -> Self {
        Self { shm, handle, format: None, buffers: Vec::new() }
    }

    /// PipeWire wants memory behind a buffer.
    pub fn add(&mut self, raw: *mut pw_buffer) {
        let Some((raw, format)) = NonNull::new(raw).zip(self.format) else { return };
        if let Err(error) = self.make(raw, format) {
            tracing::error!("a cast has a buffer less: {error}");
        }
    }

    fn make(&mut self, raw: Raw, format: Format) -> rustix::io::Result<()> {
        let bytes = format.bytes();
        let memory = File::from(memfd_create("dwerg-cast", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?);
        rustix::fs::ftruncate(&memory, u64::from(bytes))?;
        // The reader is another program. If it could make the memory smaller, a write would end the compositor.
        fcntl_add_seals(&memory, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        // SAFETY: PipeWire calls this with a buffer of its own that has one block, as was agreed on, and nobody else has
        // it until this returns.
        let Some(data) = (unsafe { raw.as_ref().buffer.as_ref().and_then(|buffer| buffer.datas.as_mut()) }) else {
            return Err(rustix::io::Errno::INVAL);
        };
        data.type_ = sys::SPA_DATA_MemFd;
        data.flags = sys::SPA_DATA_FLAG_READABLE | sys::SPA_DATA_FLAG_MAPPABLE;
        data.fd = i64::from(memory.as_raw_fd());
        (data.mapoffset, data.maxsize) = (0, bytes);
        data.data = std::ptr::null_mut();

        let [width, height, stride, bytes] =
            [format.size.0, format.size.1, format.stride(), bytes].map(u32::cast_signed);
        let order = if format.alpha { Order::Argb8888 } else { Order::Xrgb8888 };
        let pool = self.shm.create_pool(memory.as_fd(), bytes, &self.handle, ());
        let wayland = pool.create_buffer(0, width, height, stride, order, &self.handle, ());
        pool.destroy();
        self.buffers.push(Buffer { raw, wayland, _memory: memory, old: Some(Part::whole(format.size)) });
        Ok(())
    }

    pub fn remove(&mut self, raw: *mut pw_buffer) {
        self.buffers.retain(|buffer| buffer.raw.as_ptr() != raw);
    }

    fn get(&self, raw: Raw) -> Option<&Buffer> {
        self.buffers.iter().find(|buffer| buffer.raw == raw)
    }

    pub fn has(&self, raw: Raw) -> bool {
        self.get(raw).is_some()
    }

    /// The buffer as the compositor knows it, and what is old in it.
    pub fn wayland(&self, raw: Raw) -> Option<(WlBuffer, Option<Part>)> {
        self.get(raw).map(|buffer| (buffer.wayland.clone(), buffer.old))
    }

    /// A buffer has the newest picture, in which these parts are different from the one before.
    pub fn written(&mut self, raw: Raw, changed: &[Part]) {
        let all = changed.iter().copied().reduce(Part::with);
        for buffer in &mut self.buffers {
            buffer.old = match (buffer.old, all) {
                _ if buffer.raw == raw => None,
                (Some(old), Some(new)) => Some(old.with(new)),
                (old, new) => old.or(new),
            };
        }
    }

    /// Nobody knows what is in a buffer, and all of it is written next.
    pub fn is_unknown(&mut self, raw: Raw) {
        let whole = self.format.map(|format| Part::whole(format.size));
        self.buffers.iter_mut().filter(|buffer| buffer.raw == raw).for_each(|buffer| buffer.old = whole);
    }

    /// Writes beside the pixels what the reader is told of them.
    pub fn tell(&self, raw: Raw, about: &About<'_>) {
        let (Some(_), Some(format)) = (self.get(raw), self.format) else { return };
        // SAFETY: the buffer is in the pool, so PipeWire still has it, and it was taken from the stream, so it is ours
        // until it goes back. Its metadata is as long as `size` says, which is looked at before each write.
        unsafe {
            let Some(buffer) = raw.as_ref().buffer.as_ref() else { return };
            if let Some(chunk) = buffer.datas.as_ref().and_then(|data| data.chunk.as_mut()) {
                let new = about.changed.is_some();
                chunk.offset = 0;
                chunk.stride = format.stride().cast_signed();
                // Without a new picture a reader takes only what is beside it.
                chunk.size = if new { format.bytes() } else { 0 };
                chunk.flags = if new { sys::SPA_CHUNK_FLAG_NONE } else { sys::SPA_CHUNK_FLAG_CORRUPTED } as i32;
            }
            if buffer.metas.is_null() {
                return;
            }
            for meta in
                slice::from_raw_parts(buffer.metas, buffer.n_metas as usize).iter().filter(|m| !m.data.is_null())
            {
                let size = meta.size as usize;
                match meta.type_ {
                    sys::SPA_META_Header if size >= size_of::<sys::spa_meta_header>() => {
                        let header = sys::spa_meta_header {
                            flags: if about.changed.is_some() { 0 } else { sys::SPA_META_HEADER_FLAG_CORRUPTED },
                            offset: 0,
                            pts: about.at,
                            dts_offset: 0,
                            seq: about.sequence,
                        };
                        meta.data.cast::<sys::spa_meta_header>().write(header);
                    }
                    sys::SPA_META_VideoDamage => {
                        let room = (size / size_of::<sys::spa_meta_region>()).min(RECTANGLES);
                        let regions = slice::from_raw_parts_mut(meta.data.cast::<sys::spa_meta_region>(), room);
                        damage(regions, about.changed.unwrap_or_default());
                    }
                    sys::SPA_META_Cursor => {
                        let bytes = slice::from_raw_parts_mut(meta.data.cast::<u8>(), size);
                        point(bytes, about.pointer);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Writes what is different, as one rectangle when there is no room for all. One of no size ends the list.
fn damage(regions: &mut [sys::spa_meta_region], changed: &[Part]) {
    let one = changed.iter().copied().reduce(Part::with);
    let parts = if changed.len() > regions.len() { one.as_slice() } else { changed };
    let end = Part { left: 0, top: 0, right: 0, bottom: 0 };
    for (region, part) in regions.iter_mut().zip(parts.iter().copied().chain([end])) {
        region.region = sys::spa_region {
            position: sys::spa_point { x: part.left, y: part.top },
            size: sys::spa_rectangle {
                width: (part.right - part.left).cast_unsigned(),
                height: (part.bottom - part.top).cast_unsigned(),
            },
        };
    }
}

/// Writes where the pointer is and what it looks like. Without one it is there and has no picture.
fn point(bytes: &mut [u8], pointer: Option<&Seen>) {
    const HEAD: usize = size_of::<sys::spa_meta_cursor>();
    const PICTURE: usize = HEAD + size_of::<sys::spa_meta_bitmap>();
    if bytes.len() < PICTURE {
        return;
    }
    let seen = pointer.filter(|seen| {
        let (width, height) = seen.size;
        width <= POINTER && height <= POINTER && bytes.len() >= PICTURE + seen.pixels.len()
    });
    let at = |(x, y): (i32, i32)| sys::spa_point { x, y };
    let cursor = sys::spa_meta_cursor {
        id: 1,
        flags: 0,
        position: at(seen.map(|seen| seen.at).unwrap_or_default()),
        hotspot: at(seen.map(|seen| seen.hotspot).unwrap_or_default()),
        bitmap_offset: HEAD as u32,
    };
    let (width, height) = seen.map(|seen| seen.size).unwrap_or_default();
    let bitmap = sys::spa_meta_bitmap {
        format: sys::SPA_VIDEO_FORMAT_BGRA,
        size: sys::spa_rectangle { width, height },
        stride: (width * BYTES).cast_signed(),
        offset: if seen.is_some() { size_of::<sys::spa_meta_bitmap>() as u32 } else { 0 },
    };
    // SAFETY: there is room for both, which was looked at above, and neither has to be aligned for this.
    unsafe {
        bytes.as_mut_ptr().cast::<sys::spa_meta_cursor>().write_unaligned(cursor);
        bytes.as_mut_ptr().add(HEAD).cast::<sys::spa_meta_bitmap>().write_unaligned(bitmap);
    }
    if let Some(seen) = seen {
        bytes[PICTURE..PICTURE + seen.pixels.len()].copy_from_slice(&seen.pixels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_rectangles_than_there_is_room_for_are_one() {
        let mut regions = [const {
            sys::spa_meta_region {
                region: sys::spa_region {
                    position: sys::spa_point { x: 9, y: 9 },
                    size: sys::spa_rectangle { width: 9, height: 9 },
                },
            }
        }; 2];
        let part = |at: i32| Part { left: at, top: 0, right: at + 10, bottom: 5 };
        damage(&mut regions, &[part(0), part(20), part(40)]);
        let sizes = regions.map(|region| (region.region.size.width, region.region.size.height));
        assert_eq!(sizes, [(50, 5), (0, 0)]);
        damage(&mut regions, &[part(20)]);
        assert_eq!(regions[0].region.position.x, 20);
        assert_eq!(regions[1].region.size.width, 0);
    }

    #[test]
    fn a_pointer_that_does_not_fit_has_no_picture() {
        let seen = Seen { at: (3, 4), hotspot: (1, 2), size: (2, 2), pixels: vec![7; 16] };
        let head = size_of::<sys::spa_meta_cursor>() + size_of::<sys::spa_meta_bitmap>();
        let offset = head - size_of::<u32>();
        let mut bytes = vec![0; head + 16];
        point(&mut bytes, Some(&seen));
        assert_eq!(bytes[head..], [7; 16]);
        assert_ne!(bytes[offset..head], [0; 4]);
        let mut bytes = vec![0; head + 15];
        point(&mut bytes, Some(&seen));
        assert_eq!(bytes[offset..], [0; 19]);
    }
}
