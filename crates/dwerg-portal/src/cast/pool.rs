//! The buffers of a cast, which the compositor writes and the reader has, as PipeWire asks for them.

use std::{
    cmp::Reverse,
    io,
    os::fd::{AsFd, AsRawFd},
    ptr::NonNull,
    slice,
    sync::atomic::{AtomicU32, Ordering},
};

use pipewire::{spa::sys, sys::pw_buffer};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop, event_created_child,
    protocol::{wl_buffer::WlBuffer, wl_shm::Format as Order, wl_shm::WlShm},
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self, Flags, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

use super::{
    format::{BYTES, Format, POINTER, RECTANGLES},
    gpu::{Gpu, Made, Plane, code},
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

/// A buffer of PipeWire's by its address. The next one can have the same, so it is no name for what waits.
pub(super) type Raw = NonNull<pw_buffer>;

struct Buffer {
    raw: Raw,
    /// Counts all that there ever were.
    number: u64,
    wayland: WlBuffer,
    planes: Vec<Plane>,
    /// What changed since a picture was written into it.
    old: Option<Part>,
    /// The sequence of the picture that it went out with last.
    sent: u64,
    /// How many readers have it and give it back to nobody, as far as is known.
    hung: i32,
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
    dmabuf: Option<(Connection, ZwpLinuxDmabufV1)>,
    handle: QueueHandle<State>,
    /// Where the buffers come from that are the GPU's, if the compositor has one and this can make them.
    pub gpu: Option<Gpu>,
    pub format: Option<Format>,
    buffers: Vec<Buffer>,
    last: u64,
}

impl Pool {
    pub fn new(shm: WlShm, dmabuf: Option<(Connection, ZwpLinuxDmabufV1)>, handle: QueueHandle<State>) -> Self {
        Self { shm, dmabuf, handle, gpu: None, format: None, buffers: Vec::new(), last: 0 }
    }

    /// PipeWire wants memory behind a buffer.
    pub fn add(&mut self, raw: *mut pw_buffer) {
        let Some((raw, format)) = NonNull::new(raw).zip(self.format.clone()) else { return };
        if let Err(error) = self.make(raw, &format) {
            tracing::error!("a cast has a buffer less: {error}");
        }
    }

    fn make(&mut self, raw: Raw, format: &Format) -> io::Result<()> {
        let (kind, flags) = match format.modifiers.is_empty() {
            true => (sys::SPA_DATA_MemFd, sys::SPA_DATA_FLAG_READABLE | sys::SPA_DATA_FLAG_MAPPABLE),
            false => (sys::SPA_DATA_DmaBuf, sys::SPA_DATA_FLAG_READABLE),
        };
        let (wayland, planes) = if kind == sys::SPA_DATA_MemFd { self.shared(format)? } else { self.drawn(format)? };
        let old = Some(Part::whole(format.size));
        self.last += 1;
        let buffer = Buffer { raw, number: self.last, wayland, planes, old, sent: 0, hung: 0 };
        // SAFETY: PipeWire calls this with a buffer of its own that nobody else has until this returns, and with as many
        // blocks as it says.
        let blocks = unsafe {
            match raw.as_ref().buffer.as_ref().filter(|buffer| !buffer.datas.is_null()) {
                Some(buffer) => slice::from_raw_parts_mut(buffer.datas, buffer.n_datas as usize),
                None => &mut [],
            }
        };
        if blocks.len() != buffer.planes.len() {
            return Err(io::Error::other("it has other parts than was agreed on"));
        }
        for (data, plane) in blocks.iter_mut().zip(&buffer.planes) {
            (data.type_, data.flags) = (kind, flags);
            data.fd = i64::from(plane.memory.as_raw_fd());
            (data.mapoffset, data.maxsize) = (0, plane.length);
            data.data = std::ptr::null_mut();
        }
        self.buffers.push(buffer);
        Ok(())
    }

    /// Memory that both sides map.
    fn shared(&self, format: &Format) -> io::Result<(WlBuffer, Vec<Plane>)> {
        let (bytes, stride) = (format.bytes(), format.stride());
        let memory = memfd_create("dwerg-cast", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
        rustix::fs::ftruncate(&memory, u64::from(bytes))?;
        // The reader is another program. If it could make the memory smaller, a write would end the compositor.
        fcntl_add_seals(&memory, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        let [width, height, row, all] = [format.size.0, format.size.1, stride, bytes].map(u32::cast_signed);
        let order = if format.alpha { Order::Argb8888 } else { Order::Xrgb8888 };
        let pool = self.shm.create_pool(memory.as_fd(), all, &self.handle, ());
        let wayland = pool.create_buffer(0, width, height, row, order, &self.handle, ());
        pool.destroy();
        Ok((wayland, vec![Plane { memory, offset: 0, stride, bytes, length: bytes }]))
    }

    /// Memory of the GPU, which nobody has to copy.
    fn drawn(&self, format: &Format) -> io::Result<(WlBuffer, Vec<Plane>)> {
        let Some((gpu, (_, dmabuf))) = self.gpu.as_ref().zip(self.dmabuf.as_ref()) else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let made = gpu.make(format.size, format.alpha, &format.modifiers)?;
        let params = dmabuf.create_params(&self.handle, ());
        add(&params, &made);
        let [width, height] = [format.size.0, format.size.1].map(u32::cast_signed);
        let code = code(format.alpha) as u32;
        let wayland = params.create_immed(width, height, code, Flags::empty(), &self.handle, ());
        params.destroy();
        Ok((wayland, made.planes))
    }

    /// Makes a buffer to see which layout the driver takes, and has the compositor say whether it takes that. A buffer that it
    /// can not read would end the whole cast later.
    pub fn tries(&self, format: &Format) -> io::Result<Made> {
        let Some((gpu, (connection, dmabuf))) = self.gpu.as_ref().zip(self.dmabuf.as_ref()) else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let made = gpu.make(format.size, format.alpha, &format.modifiers)?;
        // In a queue of its own. PipeWire goes on as soon as this returns, so the answer has to be there by then.
        let mut queue = connection.new_event_queue::<Trial>();
        let params = dmabuf.create_params(&queue.handle(), ());
        add(&params, &made);
        let [width, height] = [format.size.0, format.size.1].map(u32::cast_signed);
        params.create(width, height, code(format.alpha) as u32, Flags::empty());
        let mut trial = Trial::default();
        while trial.can.is_none() {
            queue.blocking_dispatch(&mut trial).map_err(io::Error::other)?;
        }
        params.destroy();
        match trial.can {
            Some(true) => Ok(made),
            _ => Err(io::Error::other(format!("the compositor does not take the layout {:#x}", made.modifier))),
        }
    }

    pub fn remove(&mut self, raw: *mut pw_buffer) {
        self.buffers.retain(|buffer| buffer.raw.as_ptr() != raw);
    }

    fn get(&self, raw: Raw) -> Option<&Buffer> {
        self.buffers.iter().find(|buffer| buffer.raw == raw)
    }

    /// Whether a buffer is still the one with this number.
    pub fn has(&self, raw: Raw, number: u64) -> bool {
        self.get(raw).is_some_and(|buffer| buffer.number == number)
    }

    /// The buffer as the compositor knows it, its number, and what is old in it.
    pub fn wayland(&self, raw: Raw) -> Option<(WlBuffer, u64, Option<Part>)> {
        self.get(raw).map(|buffer| (buffer.wayland.clone(), buffer.number, buffer.old))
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
        let whole = self.format.as_ref().map(|format| Part::whole(format.size));
        self.buffers.iter_mut().filter(|buffer| buffer.raw == raw).for_each(|buffer| buffer.old = whole);
    }

    pub fn count(&self) -> usize {
        self.buffers.len()
    }

    /// After a wait, takes back one that nobody has given back, but not the one that is being written. False when there is
    /// none.
    ///
    /// A program fails when it gets a buffer that it still has. What it keeps is one that went out long ago, so this is the
    /// one that went out last of those that the fewest have, and never the only one, which there is with a reader that takes
    /// two. The very last stays too, which can be on its way still, or on somebody's screen.
    pub fn take_back(&mut self, but: Option<Raw>) -> bool {
        let last = self.last_sent();
        let others = self.buffers.iter_mut().filter(|buffer| Some(buffer.raw) != but && buffer.sent != last);
        let mut had: Vec<_> = others.filter_map(|buffer| Some((had(buffer)?, buffer))).collect();
        had.sort_by_key(|(readers, buffer)| (*readers, Reverse(buffer.sent)));
        let [(readers, buffer), _, ..] = &mut had[..] else { return false };
        let readers = *readers;
        if !gives_up(buffer, readers) {
            return false;
        }
        // Whoever hangs has the last one as well. These two go round from now on, and the others stay where they are.
        let hung = readers.max(1);
        buffer.hung = hung;
        self.buffers.iter_mut().filter(|buffer| buffer.sent == last).for_each(|buffer| buffer.hung = hung);
        true
    }

    /// Takes back those that nobody has but the readers that hang. False when there are none.
    pub fn take_back_known(&self, but: Option<Raw>) -> bool {
        let last = self.last_sent();
        let known =
            self.buffers.iter().filter(|buffer| buffer.hung > 0 && Some(buffer.raw) != but && buffer.sent != last);
        let taken = known
            .filter(|buffer| had(buffer).is_some_and(|readers| readers <= buffer.hung && gives_up(buffer, readers)));
        taken.count() > 0
    }

    /// No reader hangs any more.
    pub fn none_hangs(&mut self) {
        self.buffers.iter_mut().for_each(|buffer| buffer.hung = 0);
    }

    fn last_sent(&self) -> u64 {
        self.buffers.iter().map(|buffer| buffer.sent).max().unwrap_or_default()
    }

    /// Only this side has it. A reader that gives back later what was taken from it would leave the number too low.
    pub fn is_ours(&self, raw: Raw) {
        if let Some(count) = self.get(raw).and_then(had_by) {
            count.store(1, Ordering::SeqCst);
        }
    }

    /// Writes beside the pixels what the reader is told of them.
    pub fn tell(&mut self, raw: Raw, about: &About<'_>) {
        let Some(own) = self.buffers.iter_mut().find(|buffer| buffer.raw == raw) else { return };
        own.sent = about.sequence;
        // SAFETY: the buffer is in the pool, so PipeWire still has it, and it was taken from the stream, so it is ours
        // until it goes back. Its metadata is as long as `size` says, which is looked at before each write.
        unsafe {
            let Some(buffer) = raw.as_ref().buffer.as_ref() else { return };
            // As many as there are planes, which was looked at when it was made.
            for (number, plane) in own.planes.iter().enumerate() {
                let Some(chunk) = (*buffer.datas.add(number)).chunk.as_mut() else { continue };
                let new = about.changed.is_some();
                chunk.offset = plane.offset;
                chunk.stride = plane.stride.cast_signed();
                // Without a new picture a reader takes only what is beside it.
                chunk.size = if new { plane.bytes } else { 0 };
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
                        // Marked as corrupt here, readers such as OBS throw all of it away, the pointer too.
                        let header = sys::spa_meta_header {
                            flags: 0,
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

/// How many readers have a buffer, if it is not free. Less than none when one gave back what was taken from it.
fn had(buffer: &Buffer) -> Option<i32> {
    let count = had_by(buffer)?.load(Ordering::SeqCst).cast_signed();
    (count != 0).then_some(count)
}

/// Frees a buffer that still so many have.
fn gives_up(buffer: &Buffer, readers: i32) -> bool {
    let free = |count: &AtomicU32| {
        count.compare_exchange(readers.cast_unsigned(), 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    };
    had_by(buffer).is_some_and(free)
}

/// How many have a buffer of the pool, which every stream of PipeWire counts beside its pixels.
fn had_by(buffer: &Buffer) -> Option<&AtomicU32> {
    // SAFETY: the buffer is in the pool, so PipeWire still has it with its metadata, and the number is as long as `size`
    // says. The readers count in it at any time, all of them atomically.
    unsafe {
        let buffer = buffer.raw.as_ref().buffer.as_ref().filter(|buffer| !buffer.metas.is_null())?;
        let metas = slice::from_raw_parts(buffer.metas, buffer.n_metas as usize);
        let is_it = |meta: &&sys::spa_meta| {
            meta.type_ == sys::SPA_META_Busy && meta.size as usize >= size_of::<sys::spa_meta_busy>()
        };
        let busy = NonNull::new(metas.iter().find(is_it)?.data.cast::<sys::spa_meta_busy>())?;
        Some(AtomicU32::from_ptr(&raw mut (*busy.as_ptr()).count))
    }
}

/// What the compositor says to a buffer that is tried.
#[derive(Default)]
struct Trial {
    can: Option<bool>,
}

delegate_noop!(Trial: ignore WlBuffer);

impl Dispatch<ZwpLinuxBufferParamsV1, ()> for Trial {
    fn event(
        trial: &mut Self,
        _: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        trial.can = Some(false);
        if let zwp_linux_buffer_params_v1::Event::Created { buffer } = event {
            buffer.destroy();
            trial.can = Some(true);
        }
    }

    event_created_child!(Self, ZwpLinuxBufferParamsV1, [
        zwp_linux_buffer_params_v1::EVT_CREATED_OPCODE => (WlBuffer, ()),
    ]);
}

fn add(params: &ZwpLinuxBufferParamsV1, made: &Made) {
    let (high, low) = ((made.modifier >> 32) as u32, made.modifier as u32);
    for (number, plane) in (0..).zip(&made.planes) {
        params.add(plane.memory.as_fd(), number, plane.offset, plane.stride, high, low);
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

/// Writes where the pointer is and what it looks like. The number 0 says that there is none.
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
        id: seen.is_some().into(),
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
        assert_eq!(bytes[..4], [0; 4], "it says that it is there");
    }
}
