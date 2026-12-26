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
/// In texels of the coarser mipmap.
const REACH: f64 = 2.;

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
/// in one texel of the coarser of the two mipmaps that are mixed, which goes on to half of the next one. Half a texel more is
/// for sides that are odd, of which a mipmap has no whole half, and for how a driver rounds and makes mipmaps.
pub(crate) fn reach(size: (f64, f64), texels: f64) -> (f64, f64) {
    let first = (half(size.0 as i32), half(size.1 as i32));
    // An odd side is more than halved into the first one, and drivers do not work out the level to the last bit.
    let texels = texels * (f64::from(first.0) / size.0).max(f64::from(first.1) / size.1);
    let level = (texels.log2() + 0.01).ceil().clamp(0., f64::from(levels(first) - 1)) as u32;
    let side = |whole: f64, first: i32| whole / f64::from((first >> level).max(1));
    (REACH * side(size.0, first.0), REACH * side(size.1, first.1))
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

#[cfg(test)]
mod tests {
    use dwerg_scene::{Color, Content, ContentId, Node, OutputId, Rect, Scene, Snap};
    use smithay::{
        backend::{allocator::Fourcc, renderer::ImportMem as _},
        utils::{Rectangle, Transform},
    };

    use super::*;
    use crate::Renderer;

    /// Shows a picture of some size, black but for a white rectangle, and returns the pixels of the output.
    fn draw(
        renderer: &mut Renderer,
        size: (i32, i32),
        shown: Rect,
        white: Rectangle<i32, smithay::utils::Buffer>,
    ) -> crate::Image {
        let inside = |i: i32| white.contains((i % size.0, i / size.0));
        let pixels: Vec<u8> =
            (0..size.0 * size.1).flat_map(|i| if inside(i) { [255; 4] } else { [0, 0, 0, 255] }).collect();
        let picture = Picture {
            texture: renderer.gles().import_memory(&pixels, Fourcc::Argb8888, size.into(), false).unwrap(),
            context: renderer.context(),
            size: size.into(),
            transform: Transform::Normal,
            opaque: Vec::new(),
            buffer: None,
            memory: None,
            blank: false,
        };
        let id = ContentId(1);
        renderer.set_picture(id, picture);
        let (mut scene, output) = (Scene::new(), OutputId::new(1).unwrap());
        let whole = ((shown.x + shown.width).ceil() as i32 + 2, (shown.y + shown.height).ceil() as i32 + 2);
        let root = scene.set_output(output, whole, 1., Color::default());
        let source = Rect::new(0., 0., f64::from(size.0), f64::from(size.1));
        let content = Content::Picture { id, source: source.into() };
        scene.insert(root, Node { snap: Snap::Off, ..Node::new(shown, content) }).unwrap();
        let mut target = renderer.offscreen(whole).unwrap();
        renderer.draw(&scene.sample(output, Time::ZERO).unwrap(), &mut target).unwrap();
        renderer.read(&mut target).unwrap()
    }

    #[test]
    fn a_change_is_seen_no_further_than_it_is_said_to_reach() {
        let mut renderer = Renderer::software().unwrap();
        // For each size how far, of what is said, and where.
        let mut all = Vec::new();
        for size in [(21, 37), (75, 75), (75, 128), (128, 75), (131, 90), (255, 301), (601, 77), (320, 256)] {
            let mut most = (0., String::new());
            for texels in [2.1, 2.6, 3.3, 3.99, 4.01, 5.7, 7.97, 8.2, 11., 15.9, 16.3, 23., 31.7, 40.] {
                for of_height in [texels, 1.3] {
                    let (width, height) = (f64::from(size.0) / texels, f64::from(size.1) / of_height);
                    if width < 2. || height < 2. {
                        continue;
                    }
                    let shown = Rect::new(3.3, 2.6, width, height);
                    let before = draw(&mut renderer, size, shown, Rectangle::default());
                    let reach = reach((size.0.into(), size.1.into()), texels);
                    for part in (1..=12).map(|part| f64::from(part) / 13.) {
                        let along = |side: i32, more: i32| {
                            let from = (f64::from(side) * part) as i32 + more;
                            (from, (texels * (1. + 2. * part)).ceil().min(f64::from(side - from)) as i32)
                        };
                        let ((x, w), (y, h)) = (along(size.0, 0), along(size.1, 1));
                        let after = draw(&mut renderer, size, shown, Rectangle::new((x, y).into(), (w, h).into()));
                        let pixels = before.pixels.as_chunks::<4>().0.iter().zip(after.pixels.as_chunks::<4>().0);
                        for (i, _) in pixels.enumerate().filter(|(_, (before, after))| before != after) {
                            let i = i as u32;
                            let u = (f64::from(i % before.width) + 0.5 - shown.x) * texels;
                            let v = (f64::from(i / before.width) + 0.5 - shown.y) * of_height;
                            let beside = |at: f64, from: i32, length: i32| {
                                (f64::from(from) - at).max(at - f64::from(from + length)).max(0.)
                            };
                            let share = (beside(u, x, w) / reach.0).max(beside(v, y, h) / reach.1);
                            if share > most.0 {
                                let what =
                                    format!("{size:?} at {texels} and {of_height}, {w}x{h} at {x},{y}: {u}, {v}");
                                most = (share, what);
                            }
                        }
                    }
                }
            }
            all.push(most);
        }
        assert!(all.iter().all(|(share, _)| (0.5..=1.).contains(share)), "{all:#?}");
    }
}
