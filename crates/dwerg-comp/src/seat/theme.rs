//! The pictures of the user's cursor theme, read and unpacked on a thread of their own.

use std::{sync::mpsc, thread};

use smithay::{
    input::pointer::CursorIcon,
    reexports::calloop::{LoopHandle, RegistrationToken, channel},
};
use xcursor::{
    CursorTheme,
    parser::{Image, parse_xcursor},
};

use crate::State;

/// A shape at a size in device pixels, which is the nominal one of the theme: its pictures are often larger.
pub(super) type Key = (CursorIcon, u32);

/// Asks for pictures. The thread ends with it, and the pictures come to [`State::cursor_read`].
pub(super) struct Theme {
    ask: mpsc::Sender<Key>,
    answers: RegistrationToken,
    handle: LoopHandle<'static, State>,
}

impl Drop for Theme {
    fn drop(&mut self) {
        self.handle.remove(self.answers);
    }
}

impl Theme {
    /// Begins with a theme by its name, or with the one that the system calls `default`.
    pub fn new(name: Option<&str>, handle: LoopHandle<'static, State>) -> std::io::Result<Self> {
        let (ask, asked) = mpsc::channel::<Key>();
        let (tell, told) = channel::channel();
        let name = name.unwrap_or("default").to_owned();
        thread::Builder::new().name("cursors".into()).spawn(move || {
            let themes = [&name, "default", "Adwaita"].map(CursorTheme::load);
            for (icon, size) in asked {
                let images = read(&themes, icon, size).unwrap_or_else(|| vec![arrow(size)]);
                if tell.send(((icon, size), images)).is_err() {
                    return;
                }
            }
        })?;
        let source = handle.insert_source(told, |event, _, state| {
            if let channel::Event::Msg((key, images)) = event {
                state.cursor_read(key, images);
            }
        });
        let answers = source.map_err(|error| std::io::Error::other(error.error))?;
        Ok(Self { ask, answers, handle })
    }

    pub fn ask(&self, key: Key) {
        // Without the thread the pointer keeps the picture it has.
        let _ = self.ask.send(key);
    }
}

/// The pictures of a shape, or of the plain arrow when the first theme that is there has no such shape.
fn read(themes: &[CursorTheme], icon: CursorIcon, size: u32) -> Option<Vec<Image>> {
    let names = std::iter::once(icon.name()).chain(icon.alt_names().iter().copied());
    let names: Vec<_> = names.chain(["default", "left_ptr"]).collect();
    let mut files = themes.iter().flat_map(|theme| names.iter().filter_map(|name| theme.load_icon(name)));
    files.find_map(|file| {
        let images = parse_xcursor(&std::fs::read(file).ok()?)?;
        let nearest = images.iter().map(|image| image.size).min_by_key(|own| own.abs_diff(size))?;
        let whole = |image: &Image| {
            let pixels = u64::from(image.width) * u64::from(image.height);
            pixels > 0 && image.pixels_rgba.len() as u64 == 4 * pixels
        };
        let images: Vec<_> = images.into_iter().filter(|image| image.size == nearest && whole(image)).collect();
        (!images.is_empty()).then_some(images)
    })
}

/// A black arrow with a white edge, for a system without a theme.
fn arrow(size: u32) -> Image {
    /// On a square of 24, with the tip one from its corner.
    const CORNERS: [(f32, f32); 7] =
        [(1., 1.), (1., 17.5), (4.7, 14.), (7.2, 19.8), (9.8, 18.7), (7.3, 13.), (12.4, 13.)];
    const EDGE: f32 = 1.;
    /// Along each side of a pixel.
    const SAMPLES: u32 = 4;
    let scale = 24. / size.max(1) as f32;
    let sides = || CORNERS.iter().copied().zip(CORNERS.iter().copied().cycle().skip(1));
    let inside = |x: f32, y: f32| {
        let crossed = |((ax, ay), (bx, by)): ((f32, f32), (f32, f32))| {
            (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax
        };
        sides().filter(|side| crossed(*side)).count() % 2 == 1
    };
    let distance = |x: f32, y: f32| {
        let to = |((ax, ay), (bx, by)): ((f32, f32), (f32, f32))| {
            let (dx, dy) = (bx - ax, by - ay);
            let along = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
            (x - ax - along * dx).hypot(y - ay - along * dy)
        };
        sides().map(to).fold(f32::MAX, f32::min)
    };
    let pixel = |i: u32| {
        let (mut white, mut all) = (0, 0);
        for sample in 0..SAMPLES * SAMPLES {
            let at = |pixel: u32, part: u32| (pixel as f32 + (part as f32 + 0.5) / SAMPLES as f32) * scale;
            let (x, y) = (at(i % size, sample % SAMPLES), at(i / size, sample / SAMPLES));
            let edge = distance(x, y) < EDGE;
            white += u32::from(edge);
            all += u32::from(edge || inside(x, y));
        }
        let part = |n: u32| (n * 255 / (SAMPLES * SAMPLES)) as u8;
        [part(white), part(white), part(white), part(all)]
    };
    let tip = (1. / scale) as u32;
    Image {
        size,
        width: size,
        height: size,
        xhot: tip,
        yhot: tip,
        delay: 0,
        pixels_rgba: (0..size * size).flat_map(pixel).collect(),
        pixels_argb: Vec::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn the_arrow_points_with_its_white_tip() {
        for size in [1, 16, 24, 48, 100] {
            let arrow = arrow(size);
            let pixel = |x: u32, y: u32| &arrow.pixels_rgba[4 * (y * size + x) as usize..][..4];
            assert!(pixel(arrow.xhot, arrow.yhot)[3] > 0, "{size}");
            if size >= 24 {
                assert_eq!(pixel(4 * size / 24, 9 * size / 24), [0, 0, 0, 255], "{size}");
                assert_eq!(pixel(20 * size / 24, 9 * size / 24), [0, 0, 0, 0], "{size}");
            }
        }
        let nowhere = [CursorTheme::load("/nowhere")];
        assert!(read(&nowhere, CursorIcon::Text, 24).is_none());
    }
}
