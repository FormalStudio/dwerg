//! Pictures at half their size and less, for windows that are shown small.

use smithay::{
    backend::renderer::{
        Texture as _,
        gles::{GlesError, GlesRenderer, GlesTexture, ffi},
        utils::CommitCounter,
    },
    utils::Size,
};

use dwerg_scene::Time;

use crate::{Picture, blur::half, element::copy, tools::Tools};

/// A window at a 64th of its size is a dot, so smaller ones are never looked at.
const LEVELS: u32 = 6;

#[derive(Debug)]
pub(crate) struct Small {
    /// Half the size, with half of that and so on as its mipmaps. Turned like the picture's own pixels.
    pub(crate) texture: GlesTexture,
    commit: Option<CommitCounter>,
    pub(crate) used: Time,
}

impl Small {
    /// Has the driver compile what it makes mipmaps with. It does that at the first ones, which takes 12 ms on an M4, and
    /// those are in the first frame of an overview.
    pub(crate) fn prepare(gles: &mut GlesRenderer) -> Result<(), GlesError> {
        // Fewer levels can be another shader.
        for side in [1 << LEVELS, 4] {
            let texture = empty(gles, (side, side))?;
            let pixels = vec![0_u8; (4 * side * side) as usize];
            gles.with_context(|gl| {
                // It makes none of a texture that nobody has written to.
                // SAFETY: the context is current, the texture belongs to it, and there are as many pixels as it reads.
                unsafe {
                    gl.BindTexture(ffi::TEXTURE_2D, texture.tex_id());
                    let (format, kind) = (ffi::RGBA, ffi::UNSIGNED_BYTE);
                    gl.TexSubImage2D(ffi::TEXTURE_2D, 0, 0, 0, side, side, format, kind, pixels.as_ptr().cast());
                    gl.BindTexture(ffi::TEXTURE_2D, 0);
                }
            })?;
            mipmaps(gles, &texture)?;
        }
        Ok(())
    }

    /// Makes it, or makes it again when the picture has changed since.
    pub(crate) fn update(
        small: &mut Option<Self>,
        gles: &mut GlesRenderer,
        tools: &Tools,
        picture: &Picture,
        commit: CommitCounter,
        now: Time,
    ) -> Result<(), GlesError> {
        let from = picture.texture.size();
        let size = (half(from.w), half(from.h));
        let fits = |small: &Self| small.texture.size() == Size::from(size);
        if !small.as_ref().is_some_and(fits) {
            *small = Some(Self { texture: empty(gles, size)?, commit: None, used: now });
            tools.counts.add(|c| c.objects += 1);
        }
        let Some(small) = small else { return Ok(()) };
        small.used = now;
        if small.commit == Some(commit) {
            return Ok(());
        }
        tools.paint(gles, &small.texture, size, |frame, whole| copy(frame, tools, &picture.texture, whole))?;
        mipmaps(gles, &small.texture)?;
        // The driver draws each of them from the one before.
        let mut level = size;
        for _ in 1..levels(size) {
            level = ((level.0 / 2).max(1), (level.1 / 2).max(1));
            tools.counts.pass(level);
        }
        small.commit = Some(commit);
        Ok(())
    }
}

/// Whether a picture of which so many texels fall on a pixel of the screen is drawn from its mipmaps.
pub(crate) fn is_for(texels: f64) -> bool {
    texels > 2.001
}

/// How many texels of the picture the filter takes one of them beyond its place then, along each axis of the texture. It is
/// in one texel of the coarser of the two mipmaps that are mixed, which goes on to half of the next one.
pub(crate) fn reach(size: (f64, f64), texels: f64) -> (f64, f64) {
    let first = (half(size.0 as i32), half(size.1 as i32));
    // Drivers do not work out the level to the last bit.
    let level = ((texels / 2.).log2() + 0.01).ceil().clamp(0., f64::from(levels(first) - 1)) as u32;
    let side = |whole: f64, first: i32| whole / f64::from((first >> level).max(1));
    (1.5 * side(size.0, first.0), 1.5 * side(size.1, first.1))
}

fn mipmaps(gles: &mut GlesRenderer, of: &GlesTexture) -> Result<(), GlesError> {
    gles.with_context(|gl| {
        // SAFETY: the context is current and the texture belongs to it.
        unsafe {
            gl.BindTexture(ffi::TEXTURE_2D, of.tex_id());
            gl.GenerateMipmap(ffi::TEXTURE_2D);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
        }
    })
}

fn levels(size: (i32, i32)) -> u32 {
    (size.0.max(size.1).max(1).ilog2() + 1).min(LEVELS)
}

fn empty(gles: &mut GlesRenderer, size: (i32, i32)) -> Result<GlesTexture, GlesError> {
    let levels = levels(size);
    let texture = gles.with_context(|gl| {
        let mut texture = 0;
        // SAFETY: the context is current.
        unsafe {
            gl.GenTextures(1, &mut texture);
            gl.BindTexture(ffi::TEXTURE_2D, texture);
            gl.TexStorage2D(ffi::TEXTURE_2D, levels as i32, ffi::RGBA8, size.0.max(1), size.1.max(1));
            gl.BindTexture(ffi::TEXTURE_2D, 0);
        }
        texture
    })?;
    // SAFETY: it was made just now, in this context, with this format and size.
    Ok(unsafe { GlesTexture::from_raw(gles, Some(ffi::RGBA8), false, texture, size.into()) })
}
