//! Textures that are drawn into and used again. Making or freeing one in the middle of a motion makes NVIDIA's driver
//! wait for the GPU, so what is given back is kept for a while.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use dwerg_scene::Time;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Offscreen as _,
            gles::{GlesError, GlesRenderer, GlesTexture, ffi},
        },
    },
    utils::{Buffer as Pixels, Size},
};

use crate::tools::Counts;

/// How long something that nobody uses stays.
pub(crate) const KEEP: Duration = Duration::from_secs(10);
/// Nothing is made smaller than this, so that something small that grows a little fits into the same texture.
const LEAST: i32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// For what is blurred: no alpha to speak of, and finer steps than the screen's.
    Fine,
    /// For what is drawn over something later.
    Alpha,
}

#[derive(Debug)]
struct Target {
    texture: GlesTexture,
    framebuffer: u32,
    format: Format,
    size: (i32, i32),
    used: Time,
}

#[derive(Debug)]
pub(crate) struct Pool {
    free: RefCell<Vec<Target>>,
    now: Cell<Time>,
    counts: Rc<Counts>,
    /// Of all of them, also those that are lent.
    bytes: Cell<u64>,
    /// No more than this is made.
    pub(crate) limit: Cell<u64>,
}

/// A texture that goes back to its pool when it is dropped. It is as large as asked for, or larger.
#[derive(Debug)]
pub(crate) struct Lease {
    /// Only none while it is dropped.
    target: Option<Target>,
    pool: Rc<Pool>,
}

impl Pool {
    pub(crate) fn new(counts: Rc<Counts>) -> Self {
        let (now, bytes, limit) = (Cell::new(Time::ZERO), Cell::new(0), Cell::new(u64::MAX));
        Self { free: RefCell::default(), now, counts, bytes, limit }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes.get()
    }

    pub(crate) fn take(
        self: &Rc<Self>,
        gles: &mut GlesRenderer,
        format: Format,
        size: (i32, i32),
    ) -> Result<Lease, GlesError> {
        let size = (whole(size.0), whole(size.1));
        let mut free = self.free.borrow_mut();
        let fits = |target: &Target| target.format == format && target.size.0 >= size.0 && target.size.1 >= size.1;
        let found = (0..free.len()).filter(|i| fits(&free[*i])).min_by_key(|i| free[*i].size.0 * free[*i].size.1);
        let target = match found {
            Some(i) => free.swap_remove(i),
            None => self.make(gles, format, size)?,
        };
        Ok(Lease { target: Some(target), pool: self.clone() })
    }

    #[expect(clippy::disallowed_methods, reason = "nothing is drawn")]
    fn make(&self, gles: &mut GlesRenderer, format: Format, size: (i32, i32)) -> Result<Target, GlesError> {
        let bytes = self.bytes.get() + bytes(size);
        if bytes > self.limit.get() {
            return Err(GlesError::FramebufferBindingError);
        }
        let code = match format {
            Format::Fine => Fourcc::Abgr2101010,
            Format::Alpha => Fourcc::Abgr8888,
        };
        let texture: GlesTexture = gles.create_buffer(code, Size::<i32, Pixels>::from(size))?;
        let framebuffer = gles.with_context(|gl| {
            let mut framebuffer = 0;
            // SAFETY: the context is current, and the texture belongs to it and has storage.
            let status = unsafe {
                gl.GenFramebuffers(1, &mut framebuffer);
                gl.BindFramebuffer(ffi::FRAMEBUFFER, framebuffer);
                let (at, to) = (ffi::COLOR_ATTACHMENT0, ffi::TEXTURE_2D);
                gl.FramebufferTexture2D(ffi::FRAMEBUFFER, at, to, texture.tex_id(), 0);
                gl.CheckFramebufferStatus(ffi::FRAMEBUFFER)
            };
            if status == ffi::FRAMEBUFFER_COMPLETE {
                return Some(framebuffer);
            }
            // SAFETY: as above, and nothing names it.
            unsafe { gl.DeleteFramebuffers(1, &framebuffer) };
            None
        })?;
        let framebuffer = framebuffer.ok_or(GlesError::FramebufferBindingError)?;
        self.counts.add(|c| c.objects += 2);
        self.bytes.set(bytes);
        Ok(Target { texture, framebuffer, format, size, used: self.now.get() })
    }

    /// Frees what nobody has used for so long before `now`.
    pub(crate) fn trim(&self, gles: &mut GlesRenderer, now: Time, keep: Duration) -> Result<(), GlesError> {
        self.now.set(now);
        let mut free = self.free.borrow_mut();
        let old = |target: &mut Target| now >= target.used + keep;
        let old: Vec<Target> = free.extract_if(.., old).collect();
        if old.is_empty() {
            return Ok(());
        }
        self.bytes.set(self.bytes.get() - old.iter().map(|target| bytes(target.size)).sum::<u64>());
        gles.with_context(|gl| {
            for target in old {
                // SAFETY: the context is current and nothing names the framebuffer any more.
                unsafe { gl.DeleteFramebuffers(1, &target.framebuffer) };
            }
        })
    }
}

/// Both formats have four bytes for a pixel.
pub(crate) fn bytes(size: (i32, i32)) -> u64 {
    4 * u64::from(size.0.unsigned_abs()) * u64::from(size.1.unsigned_abs())
}

/// The length of a texture for this many pixels. Of powers of two alone, a texel of a larger texture is at the same place
/// to the last bit, but for the exponent, and a picture does not depend on which texture was left for it.
fn whole(length: i32) -> i32 {
    length.max(LEAST).unsigned_abs().next_power_of_two() as i32
}

impl Lease {
    #[expect(clippy::unwrap_used, reason = "it is there until the drop")]
    fn target(&self) -> &Target {
        self.target.as_ref().unwrap()
    }

    pub(crate) fn texture(&self) -> &GlesTexture {
        &self.target().texture
    }

    pub(crate) fn framebuffer(&self) -> u32 {
        self.target().framebuffer
    }

    /// Of the whole texture, in pixels.
    pub(crate) fn size(&self) -> (i32, i32) {
        self.target().size
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(mut target) = self.target.take() {
            target.used = self.pool.now.get();
            self.pool.free.borrow_mut().push(target);
        }
    }
}
