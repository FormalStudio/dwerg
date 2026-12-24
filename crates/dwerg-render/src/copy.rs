//! Copies of what was drawn, into buffers of clients. Each of them is ready later, which a [`SyncPoint`] tells: nothing here
//! waits for the GPU.

use smithay::{
    backend::{
        allocator::{Buffer as _, Fourcc, dmabuf::Dmabuf},
        egl::fence::EGLFence,
        renderer::{
            Bind as _, Color32F, ExportMem as _, Frame as _, Renderer as _, gles::GlesMapping, sync::SyncPoint,
        },
    },
    utils::{Buffer as Pixels, Physical, Point, Rectangle, Transform},
};

use crate::{Error, Offscreen, Renderer};

/// Pixels on their way to main memory.
#[derive(Debug)]
pub struct Reading {
    mapping: GlesMapping,
    /// When they are there.
    pub ready: SyncPoint,
}

impl Renderer {
    /// Copies a piece of a picture into a buffer on the same GPU, with its corner at `to`. The rest of the buffer stays.
    pub fn copy_into(
        &mut self,
        from: &Offscreen,
        piece: Rectangle<i32, Pixels>,
        buffer: &mut Dmabuf,
        to: Point<i32, Physical>,
    ) -> Result<SyncPoint, Error> {
        let size = buffer.size();
        let mut target = self.gles.bind(buffer)?;
        #[expect(clippy::disallowed_methods, reason = "counted on the next lines")]
        let mut frame = self.gles.render(&mut target, (size.w, size.h).into(), Transform::Normal)?;
        let whole = Rectangle::new(to, (piece.size.w, piece.size.h).into());
        self.tools.counts.add(|c| c.passes += 1);
        self.tools.counts.drew(&[whole]);
        // What is there would show through where the picture is not opaque.
        frame.clear(Color32F::TRANSPARENT, &[whole])?;
        let all = Rectangle::from_size(whole.size);
        let (texture, normal) = (&from.texture, Transform::Normal);
        frame.render_texture_from_to(texture, piece.to_f64(), whole, &[all], &[], normal, 1., None, &[])?;
        Ok(frame.finish()?)
    }

    /// Begins to read a piece of a picture back, four bytes for each pixel in the order that the format says.
    pub fn begin_read(
        &mut self,
        from: &mut Offscreen,
        piece: Rectangle<i32, Pixels>,
        format: Fourcc,
    ) -> Result<Reading, Error> {
        let target = self.gles.bind(&mut from.texture)?;
        let mapping = self.gles.copy_framebuffer(&target, piece, format)?;
        Ok(Reading { mapping, ready: self.done()? })
    }

    /// When all that was asked of the GPU so far is done, and nothing of it reads a client's buffer any more.
    pub fn done(&mut self) -> Result<SyncPoint, Error> {
        let fence = EGLFence::create(self.gles.egl_context().display()).ok();
        // SAFETY: it takes nothing and gives nothing back. A fence that is not flushed is never reached.
        self.gles.with_context(|gl| unsafe { gl.Flush() })?;
        Ok(fence.map(SyncPoint::from).unwrap_or_default())
    }

    /// The pixels, the upper row first. Waits for them when they are not there yet.
    pub fn pixels<'a>(&mut self, reading: &'a Reading) -> Result<&'a [u8], Error> {
        Ok(self.gles.map_texture(&reading.mapping)?)
    }
}
