//! The lettering starts as shaped text, so even names outside the Latin alphabet can become ASCII art.
//! Darkness in a small type specimen selects a glyph in a fixed grid, from a dot to an @.

use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight, Wrap};
use resvg::tiny_skia::{Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::desktop::{Pixels, Text, write};

/// At most 192 columns and 48 rows of ASCII. Cap the shaping work too, independently of the size of the file.
const WIDTH: usize = 384;
const HEIGHT: usize = 144;

pub(super) fn banner(text: &str, face: u8) -> Pixels {
    let words: String = text.chars().take(128).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let words = if words.trim().is_empty() { "Dwerg" } else { words.trim() };
    let mut fonts = FontSystem::new();
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(64., 80.));
    let attrs = match face % 4 {
        0 => Attrs::new().family(Family::Name("Adwaita Sans")).weight(Weight::BLACK),
        1 => Attrs::new().family(Family::Serif).weight(Weight::BOLD),
        2 => Attrs::new().family(Family::Name("Adwaita Mono")).weight(Weight::BOLD),
        _ => Attrs::new().family(Family::Name("Adwaita Sans")).style(Style::Italic).weight(Weight::BOLD),
    };
    buffer.set_size(Some(WIDTH as f32), None);
    buffer.set_wrap(Wrap::WordOrGlyph);
    buffer.set_text(words, &attrs, Shaping::Advanced, None);
    for size in [48., 36., 30., 24., 20., 16., 14., 12.] {
        buffer.shape_until_scroll(&mut fonts, false);
        if buffer.layout_runs().all(|run| run.line_top + run.line_height <= HEIGHT as f32) {
            break;
        }
        buffer.set_metrics(Metrics::new(size, size * 1.25));
    }
    buffer.shape_until_scroll(&mut fonts, false);
    let mut mask = vec![0u8; WIDTH * HEIGHT];
    let white = Color::rgb(255, 255, 255);
    buffer.draw(&mut fonts, &mut SwashCache::new(), white, |x, y, w, h, color| {
        for py in y..y + h as i32 {
            for px in x..x + w as i32 {
                if (0..WIDTH as i32).contains(&px) && (0..HEIGHT as i32).contains(&py) {
                    let alpha = &mut mask[py as usize * WIDTH + px as usize];
                    *alpha = (*alpha).max(color.a());
                }
            }
        }
    });
    ascii(&mask, face)
}

// The columns of these small terminal characters share a baseline even without a monospace font.
const GLYPHS: [[u8; 7]; 8] = [
    [0; 7],
    [0, 0, 0, 0, 0, 4, 0],        // .
    [0, 4, 0, 0, 4, 0, 0],        // :
    [0, 0, 4, 31, 4, 0, 0],       // +
    [0, 17, 10, 4, 10, 17, 0],    // x
    [0, 4, 21, 14, 21, 4, 0],     // *
    [10, 10, 31, 10, 31, 10, 10], // #
    [14, 17, 23, 21, 23, 16, 15], // @
];

fn ascii(mask: &[u8], face: u8) -> Pixels {
    let rows = HEIGHT / 3;
    let cols = WIDTH / 2;
    let mut grid = vec![0; rows * cols];
    let (mut left, mut top, mut right, mut bottom) = (cols, rows, 0, 0);
    for y in 0..rows {
        for x in 0..cols {
            let at = y * 3 * WIDTH + x * 2;
            let density = (0..3)
                .map(|i| {
                    let base = at + i * WIDTH;
                    usize::from(mask[base]) + usize::from(mask[base + 1])
                })
                .sum::<usize>();
            let glyph = (density * 7 + 765) / 1530;
            if glyph == 0 {
                continue;
            }
            grid[y * cols + x] = glyph;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    // A name made only of invisible characters can leave no ink.
    if left >= right || top >= bottom {
        return Pixels { size: (1, 1), data: vec![0; 4] };
    }
    // Carry distinct display lettering through font fallback, even on installations
    // with just one font. Outline the serif face and slant the italic grid.
    let slant = |row: usize| if face % 4 == 3 { (bottom - row - 1) / 3 } else { 0 };
    let width = (right - left + slant(top)) * 6;
    let height = (bottom - top) * 9;
    let mut data = vec![0; width * height * 4];
    let tint = [[82, 179, 255], [155, 130, 255], [54, 216, 185], [237, 144, 106]][usize::from(face % 4)];
    for y in top..bottom {
        for x in left..right {
            let at = y * cols + x;
            let index = grid[at];
            if index == 0 {
                continue;
            }
            let interior = face % 4 == 1
                && x > left
                && x + 1 < right
                && y > top
                && y + 1 < bottom
                && [at - 1, at + 1, at - cols, at + cols].iter().all(|i| grid[*i] >= 4);
            let index = if interior { 1 } else { index };
            let t = (y - top) as f32 / (bottom - top) as f32;
            let color = tint.map(|channel| (216. + (channel as f32 - 216.) * (0.25 + 0.75 * t)) as u8);
            for (row, bits) in GLYPHS[index].iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        let pixel = (((y - top) * 9 + row) * width + (x - left + slant(y)) * 6 + col) * 4;
                        data[pixel..pixel + 3].copy_from_slice(&color);
                        data[pixel + 3] = 255;
                    }
                }
            }
        }
    }
    Pixels { size: (width as u32, height as u32), data }
}

fn clock_text(now: chrono::DateTime<chrono::Utc>, format: Option<dwerg_settings::Hours>, region: &str) -> String {
    use chrono::Locale;
    let (name, modifier) = region.split_once('@').unwrap_or((region, ""));
    let name = name.split('.').next().unwrap_or_default();
    let locale = Locale::try_from(format!("{name}@{modifier}").as_str())
        .or_else(|_| Locale::try_from(name))
        .unwrap_or(Locale::en_US);
    let day = format.map_or_else(
        || {
            chrono::DateTime::from_timestamp(47107, 0)
                .is_none_or(|t| t.format_localized("%X", locale).to_string().contains("13"))
        },
        |hours| hours == dwerg_settings::Hours::Day,
    );
    now.format_localized(if day { "%H:%M" } else { "%-I:%M %p" }, locale).to_string().trim_end().to_owned()
}

pub(super) fn clock(format: Option<dwerg_settings::Hours>) -> Pixels {
    let region = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default();
    let words = clock_text(chrono::Local::now().naive_local().and_utc(), format, &region);
    write(
        &mut FontSystem::new(),
        &Text { words: &words, size: (156., 200.), bold: false, widest: 1200., one_line: true },
    )
    .1
}

/// Closely spaced paths that open out at opposite ends.
pub(super) fn ribbons(phase: u8) -> Pixels {
    let Some(mut pixmap) = Pixmap::new(1024, 480) else { return Pixels { size: (1, 1), data: vec![0; 4] } };
    let mut paint = Paint::default();
    let stroke = Stroke { width: 1.55, ..Stroke::default() };
    let turn = f32::from(phase) * 1.3;
    for i in 0..54 {
        let t = i as f32 / 53.;
        let mut path = PathBuilder::new();
        for x in 0..=512 {
            let u = x as f32 / 512.;
            let wave = (u * 6.6 + turn + 2.8 * t).sin();
            let y = 240. + ((u * std::f32::consts::PI).sin() * 135. + 25.) * wave + (t - 0.5) * 116.;
            if x == 0 {
                path.move_to(0., y);
            } else {
                path.line_to(x as f32 * 2., y);
            }
        }
        paint.set_color_rgba8((60. + 130. * t) as u8, (212. - 128. * t) as u8, 255, 155);
        if let Some(path) = path.finish() {
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    // Feather both ends into the black cover, including the premultiplied colour.
    for row in pixmap.data_mut().as_chunks_mut::<4096>().0 {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let gain = x.min(1023 - x).min(160);
            if gain < 160 {
                for channel in pixel {
                    *channel = (usize::from(*channel) * gain / 160) as u8;
                }
            }
        }
    }
    Pixels { size: (1024, 480), data: pixmap.take() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clock_uses_the_region_unless_overridden() {
        let time = chrono::DateTime::from_timestamp(47100, 0).unwrap();
        assert_eq!(super::clock_text(chrono::DateTime::from_timestamp(47593, 0).unwrap(), None, "en_US"), "1:13 PM");
        assert_eq!(super::clock_text(time, None, "en_US.UTF-8"), "1:05 PM");
        assert_eq!(super::clock_text(time, None, "en_GB.UTF-8"), "13:05");
        assert_eq!(super::clock_text(time, Some(dwerg_settings::Hours::Day), "en_US"), "13:05");
        assert_eq!(super::clock_text(time, Some(dwerg_settings::Hours::HalfDay), "en_GB"), "1:05 pm");
    }

    use super::*;

    #[test]
    fn text_is_shaped_before_the_terminal_grid_is_made() {
        let words = banner("Dwerg", 0);
        let visible = |p: &Pixels| p.data.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] != 0).count();
        assert!(visible(&words) > 500);
        assert_eq!(words.data, banner("   ", 0).data);
        assert_ne!(words.data, banner("Hello", 0).data);
        let masks: Vec<_> =
            (0..4).map(|face| banner("Dwerg", face).data.into_iter().skip(3).step_by(4).collect::<Vec<_>>()).collect();
        for (i, mask) in masks.iter().enumerate() {
            assert!(mask != &masks[(i + 1) % 4], "same letter shapes at {i}");
        }
        let long = banner(&"Été! ".repeat(1000), 2);
        assert!(visible(&long) > 500 && long.size.0 <= 1152 && long.size.1 <= 432);
    }
}
