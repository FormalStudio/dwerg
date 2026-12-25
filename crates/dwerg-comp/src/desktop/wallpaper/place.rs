//! Where a picture goes on a display, with the sizes and the middles cut to whole pixels as GNOME cuts them.

use std::borrow::Cow;

use dwerg_layout::Rect;
use dwerg_settings::Fit;
use image::{DynamicImage, RgbaImage};

pub(super) type Pixel = (i32, i32);

/// Where a display is on the desktop, for a picture that goes over all of them. In logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Place {
    pub at: Pixel,
    /// How large the display is there. Its own pixels need not be a whole number of these.
    pub size: Pixel,
    /// How large the desktop is with all displays.
    pub desktop: Pixel,
    /// Pixels of the display for each logical one, in 120ths.
    pub scale: i32,
}

/// The place of a display, whose rectangle is `own`, on the desktop that goes over all of these.
pub(super) fn on_desktop(all: impl Iterator<Item = Rect>, own: Rect, scale: f64) -> Place {
    let over = |a: Rect, b: Rect| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        let end = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
        Rect::new(x, y, end.0 - x, end.1 - y)
    };
    let all = all.reduce(over).unwrap_or(own);
    Place {
        at: ((own.x - all.x) as i32, (own.y - all.y) as i32),
        size: (own.width as i32, own.height as i32),
        desktop: (all.width as i32, all.height as i32),
        scale: (scale * 120.).round() as i32,
    }
}

/// What a display shows of a picture. Displays that show the same share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Part {
    pub size: Pixel,
    /// None where each display has the picture for itself.
    pub place: Option<Place>,
}

/// Where the whole picture is on a display: its left and upper edge, its width and its height.
fn area(fit: Fit, (width, height): Pixel, part: &Part) -> [i32; 4] {
    let (across, down) = part.size;
    let middle = |width: i32, height: i32| [across / 2 - width / 2, down / 2 - height / 2, width.max(1), height.max(1)];
    let by = [f64::from(across) / f64::from(width), f64::from(down) / f64::from(height)];
    let cut = |side: i32, by: f64| (f64::from(side) * by) as i32;
    let as_wide = || middle(across, cut(height, by[0]));
    let as_high = || middle(cut(width, by[1]), down);
    match (fit, part.place) {
        (Fit::Span, Some(Place { at, size, desktop, scale })) => {
            let pixels = |logical: i32| (i64::from(logical) * i64::from(scale) / 120) as i32;
            // Where the desktop ends the picture ends at the display's last pixel, which can be beside the last logical one.
            let long = |at: i32, size: i32, desktop: i32, own: i32| {
                if at + size == desktop { pixels(at) + own } else { pixels(desktop) }.max(1)
            };
            let (width, height) = (long(at.0, size.0, desktop.0, across), long(at.1, size.1, desktop.1, down));
            [-pixels(at.0), -pixels(at.1), width, height]
        }
        (Fit::Centre, _) => middle(width, height),
        (Fit::Fit, _) if by[0] < by[1] => as_wide(),
        (Fit::Fit, _) => as_high(),
        _ if by[0] > by[1] => as_wide(),
        _ => as_high(),
    }
}

/// What the pixels of a display are made of along one side: from the first that the picture is on, for each the first of the
/// picture's pixels and how much of that one and of those after it.
struct Line {
    to: u32,
    of: Vec<(usize, Vec<f32>)>,
}

/// Catmull and Rom's curve, by which a pixel so far away counts.
fn weight(far: f64) -> f64 {
    let far = far.abs();
    if far < 1. {
        (1.5 * far - 2.5) * far * far + 1.
    } else if far < 2. {
        ((-0.5 * far + 2.5) * far - 4.) * far + 2.
    } else {
        0.
    }
}

/// Of a side of so many `pixels` that goes to `at` and is `long` there, on a display with this much `room`.
fn line(at: i32, long: i32, pixels: u32, room: i32) -> Option<Line> {
    let (first, last) = (at.max(0), at.saturating_add(long).min(room));
    let step = f64::from(pixels) / f64::from(long);
    // Of a picture that gets smaller all pixels count.
    let wide = step.max(1.);
    let one = |there: i32| {
        let middle = (f64::from(there) - f64::from(at) + 0.5) * step;
        let from = (middle - 2. * wide).floor().max(0.) as u32;
        let end = ((middle + 2. * wide).ceil() as u32).min(pixels);
        let near: Vec<_> = (from..end).map(|pixel| weight((f64::from(pixel) + 0.5 - middle) / wide)).collect();
        let counts = |by: &f64| by.abs() > 1e-6;
        let begin = near.iter().position(counts).unwrap_or(0);
        let near = &near[begin..near.iter().rposition(counts).map_or(near.len(), |last| last + 1)];
        let all: f64 = near.iter().sum();
        (from as usize + begin, near.iter().map(|by| (by / all) as f32).collect())
    };
    (first < last).then(|| Line { to: first as u32, of: (first..last).map(one).collect() })
}

/// A colour over the ground, which nothing is seen through.
fn over([r, g, b, a]: [u8; 4], ground: [u8; 3]) -> [u8; 3] {
    let mix = |part: u8, below: u8| {
        ((u32::from(part) * u32::from(a) + u32::from(below) * (255 - u32::from(a)) + 127) / 255) as u8
    };
    [mix(r, ground[0]), mix(g, ground[1]), mix(b, ground[2])]
}

fn opaque([r, g, b]: [u8; 3]) -> image::Rgba<u8> {
    image::Rgba([r, g, b, 255])
}

/// The picture on a display. The ground is seen beside it and through it.
pub(super) fn fill(picture: &DynamicImage, fit: Fit, part: &Part, ground: [u8; 3]) -> RgbaImage {
    let part = Part { size: (part.size.0.max(1), part.size.1.max(1)), ..*part };
    let (across, down) = part.size;
    if let (Fit::Tile, Some(place)) = (fit, part.place) {
        return tile(&picture.to_rgba8(), &place, part.size, ground);
    }
    let mut filled = RgbaImage::from_pixel(across as u32, down as u32, opaque(ground));
    let [x, y, width, height] = area(fit, (picture.width() as i32, picture.height() as i32), &part);
    let (columns, rows) = (line(x, width, picture.width(), across), line(y, height, picture.height(), down));
    let Some((columns, rows)) = columns.zip(rows) else { return filled };
    // Only what is seen is ever made: a picture a thousand times as high as it is wide would take all memory otherwise.
    let (bytes, parts) = match picture {
        DynamicImage::ImageRgb8(picture) => (Cow::Borrowed(picture.as_raw()), 3),
        DynamicImage::ImageRgba8(picture) => (Cow::Borrowed(picture.as_raw()), 4),
        other => (Cow::Owned(other.to_rgba8().into_raw()), 4),
    };
    let wide = picture.width() as usize;
    let begin = columns.of.first().map_or(0, |(from, _)| *from);
    let end = columns.of.iter().map(|(from, by)| from + by.len()).max().unwrap_or(begin);
    let mut row = vec![[0_f32; 3]; end - begin];
    for (y, (from, by)) in (rows.to..).zip(&rows.of) {
        row.fill([0.; 3]);
        for (line, by) in (*from..).zip(by) {
            let line = &bytes[(line * wide + begin) * parts..(line * wide + end) * parts];
            for (sum, pixel) in row.iter_mut().zip(line.chunks_exact(parts)) {
                let colour = match *pixel {
                    [r, g, b] | [r, g, b, 255] => [r, g, b],
                    [r, g, b, a] => over([r, g, b, a], ground),
                    _ => ground,
                };
                (0..3).for_each(|i| sum[i] += f32::from(colour[i]) * by);
            }
        }
        for (x, (from, by)) in (columns.to..).zip(&columns.of) {
            let near = row[from - begin..].iter().zip(by);
            let sum = near.fold([0.; 3], |sum: [f32; 3], (pixel, by)| [0, 1, 2].map(|i| sum[i] + pixel[i] * by));
            filled.put_pixel(x, y, opaque(sum.map(|part| part.round() as u8)));
        }
    }
    filled
}

/// One beside the other from the middle of the desktop, a pixel of the picture for each logical one.
fn tile(picture: &RgbaImage, place: &Place, (across, down): Pixel, ground: [u8; 3]) -> RgbaImage {
    let sides = [picture.width(), picture.height()].map(|side| side as i32);
    // For each pixel of the display the two of the picture that it is between, and how far it is to the second.
    let line = |long: i32, side: i32, desktop: i32, at: i32| -> Vec<(u32, u32, f32)> {
        let first = (desktop - side) / 2 - at;
        let pixel = |there: i32| {
            let of = (f64::from(there) + 0.5) * 120. / f64::from(place.scale) - 0.5 - f64::from(first);
            let whole = of.floor();
            let near = |step: i64| (whole as i64 + step).rem_euclid(i64::from(side)) as u32;
            (near(0), near(1), (of - whole) as f32)
        };
        (0..long).map(pixel).collect()
    };
    let columns = line(across, sides[0], place.desktop.0, place.at.0);
    let rows = line(down, sides[1], place.desktop.1, place.at.1);
    RgbaImage::from_fn(across as u32, down as u32, |x, y| {
        let ((left, right, over_x), (upper, lower, over_y)) = (columns[x as usize], rows[y as usize]);
        let corners = [(left, upper), (right, upper), (left, lower), (right, lower)]
            .map(|(x, y)| over(picture.get_pixel(x, y).0, ground));
        let mix = |a: f32, b: f32, by: f32| a + (b - a) * by;
        let part = |i: usize| {
            let [a, b, c, d] = corners.map(|corner| f32::from(corner[i]));
            mix(mix(a, b, over_x), mix(c, d, over_x), over_y).round() as u8
        };
        opaque([part(0), part(1), part(2)])
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::{
        super::{SIDE, tests::picture},
        *,
    };

    const GROUND: [u8; 3] = [32, 64, 96];

    impl Part {
        /// Of a display that has the picture for itself.
        pub(in super::super) fn of(size: Pixel) -> Self {
            Self { size, place: None }
        }
    }

    /// The two displays of `dev/gnome-shots`, side by side: 1000x600 at 1x and 1600x1000 at 2x.
    fn displays() -> [Part; 2] {
        let place = |x, size, scale| Some(Place { at: (x, 0), size, desktop: (1800, 600), scale });
        [
            Part { size: (1000, 600), place: place(0, (1000, 600), 120) },
            Part { size: (1600, 1000), place: place(1000, (800, 500), 240) },
        ]
    }

    fn golden(name: &str) -> DynamicImage {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/settings/wallpaper");
        image::open(format!("{folder}/{name}.png")).unwrap()
    }

    /// The share of pixels that another picture has as well, there or one pixel beside it. Its filter is another one, so
    /// a colour may be off where two meet.
    fn alike(ours: &RgbaImage, theirs: &RgbaImage) -> f64 {
        assert_eq!(ours.dimensions(), theirs.dimensions());
        let (width, height) = ours.dimensions();
        let is_near = |x: u32, y: u32| {
            let own = ours.get_pixel(x, y).0;
            let around = |at: u32, end: u32| at.saturating_sub(1)..=(at + 1).min(end - 1);
            around(y, height).any(|y| {
                around(x, width).any(|x| theirs.get_pixel(x, y).0.iter().zip(own).all(|(a, b)| a.abs_diff(b) <= 32))
            })
        };
        let near = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).filter(|(x, y)| is_near(*x, *y)).count();
        near as f64 / f64::from(width * height)
    }

    #[test]
    fn a_picture_is_where_gnome_has_it() {
        for shape in ["wide", "tall"] {
            let picture = golden(shape);
            for (fit, name) in
                [(Fit::Fill, "zoom"), (Fit::Fit, "scaled"), (Fit::Centre, "centered"), (Fit::Span, "spanned")]
            {
                for (part, number) in displays().iter().zip(1..) {
                    let theirs = golden(&format!("{shape}-{name}-{number}")).to_rgba8();
                    let ours = fill(&picture, fit, part, GROUND);
                    let share = alike(&ours, &theirs);
                    println!("{shape} {name} {number}: {share}");
                    assert!(share > 0.995, "{shape} {name} {number}: {share}");
                    // Four pixels to the side it is another picture.
                    let moved = RgbaImage::from_fn(ours.width(), ours.height(), |x, y| {
                        *ours.get_pixel((x + 4) % ours.width(), y)
                    });
                    assert!(alike(&moved, &theirs) < 0.99, "{shape} {name} {number}");
                }
            }
        }
    }

    /// GNOME 51 has each tile as large as the display. The settings call that a pattern of the picture's own size.
    #[test]
    fn tiles_begin_in_the_middle_of_the_desktop_and_go_on_over_the_displays() {
        let picture = golden("wide");
        let pixels = picture.to_rgba8();
        let [one, two] = displays().map(|part| fill(&picture, Fit::Tile, &part, GROUND));
        let of = |x: i32, y: i32| *pixels.get_pixel((x - 450).rem_euclid(900) as u32, (y - 150).rem_euclid(300) as u32);
        assert!(one.enumerate_pixels().all(|(x, y, pixel)| *pixel == of(x as i32, y as i32)));
        // In the middle of a block, where all around have its colour.
        for (x, y) in [(15, 15), (345, 135), (615, 435)] {
            assert_eq!(*two.get_pixel(x * 2, y * 2), of(1000 + x as i32, y as i32), "{x} {y}");
        }
    }

    #[test]
    fn a_picture_over_all_displays_leaves_no_edge_free_at_any_scale() {
        let white = DynamicImage::from(RgbaImage::from_pixel(64, 64, image::Rgba([255; 4])));
        // Each side is cut alone, so one long side at a time is enough.
        let sides = [768, 800, 1080, 1200, 1280, 1366, 1504, 1600, 1920, 2160, 2256, 2560, 3840];
        let sizes = sides.into_iter().flat_map(|side| [(side, 90), (90, side)]);
        let scales = [1., 1.25, 1.5, 1.75, 2., 2.25];
        let rect = |x: f64, (width, height): Pixel, scale: f64| {
            let logical = |pixels: i32| (f64::from(pixels) / scale).round();
            Rect::new(x, 0., logical(width), logical(height))
        };
        for (size, scale) in sizes.flat_map(|size| scales.map(|scale| (size, scale))) {
            // Alone, and on both sides of one with a scale of its own.
            let (own, other) = (rect(0., size, scale), rect(0., (1366, 768), 1.25));
            let beside = |rect: Rect, x: f64| Rect { x, ..rect };
            for all in [vec![own], vec![own, beside(other, own.width)], vec![beside(own, other.width), other]] {
                let place = Some(on_desktop(all.iter().copied(), all[0], scale));
                let filled = fill(&white, Fit::Span, &Part { size, place }, GROUND);
                let (right, lower) = (filled.width() - 1, filled.height() - 1);
                for (x, y) in [(0, 0), (right, 0), (0, lower), (right, lower)] {
                    assert_eq!(filled.get_pixel(x, y).0, [255; 4], "{size:?} at {scale}: {x} {y} of {place:?}");
                }
            }
        }
    }

    #[test]
    fn the_desktop_begins_where_its_first_display_does() {
        let displays = [Rect::new(-400., 100., 400., 300.), Rect::new(0., -50., 800., 600.)];
        let of = |own| on_desktop(displays.into_iter(), own, 1.5);
        let desktop = (1200, 600);
        assert_eq!(of(displays[0]), Place { at: (0, 150), size: (400, 300), desktop, scale: 180 });
        assert_eq!(of(displays[1]), Place { at: (400, 0), size: (800, 600), desktop, scale: 180 });
    }

    /// What is beyond the edge of the display counts for the last pixels before it.
    #[test]
    fn what_is_seen_of_a_picture_is_a_part_of_all_of_it() {
        let stripes = RgbaImage::from_fn(100, 83, |x, y| {
            image::Rgba([if y % 3 == 0 { 200 } else { 60 }, if x % 4 < 2 { 180 } else { 40 }, (x + y) as u8, 255])
        });
        let all = image::imageops::resize(&stripes, 200, 166, image::imageops::FilterType::CatmullRom);
        let seen = fill(&stripes.into(), Fit::Fill, &Part::of((200, 100)), GROUND);
        for (x, y, pixel) in seen.enumerate_pixels() {
            let whole = all.get_pixel(x, y + 33);
            assert!(pixel.0.iter().zip(whole.0).all(|(a, b)| a.abs_diff(b) <= 1), "{x} {y}: {pixel:?} {whole:?}");
        }
    }

    #[test]
    fn what_is_see_through_shows_the_ground() {
        let half = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 128]));
        for (part, fit) in [(Part::of((8, 8)), Fit::Fill), (displays()[0], Fit::Tile)] {
            let filled = fill(&half.clone().into(), fit, &part, GROUND);
            assert_eq!(filled.get_pixel(4, 4).0, [144, 160, 176, 255]);
        }
        let beside = fill(&half.into(), Fit::Centre, &Part::of((8, 8)), GROUND);
        assert_eq!([beside.get_pixel(1, 4).0, beside.get_pixel(2, 4).0], [[32, 64, 96, 255], [144, 160, 176, 255]]);
    }

    #[test]
    fn a_thread_of_a_picture_takes_no_more_than_the_display() {
        for (width, height) in [(SIDE, 1), (1, SIDE)] {
            let strip = DynamicImage::from(picture(width, height));
            for size in [(1920, 1080), (1080, 1920)] {
                for fit in [Fit::Fill, Fit::Fit, Fit::Centre, Fit::Tile, Fit::Span] {
                    let place = Some(Place { at: (0, 0), size, desktop: size, scale: 120 });
                    let filled = fill(&strip, fit, &Part { size, place }, GROUND);
                    assert_eq!(filled.dimensions(), (size.0 as u32, size.1 as u32));
                }
            }
        }
    }

    #[test]
    fn a_picture_as_large_as_the_display_is_the_same_pixel_for_pixel() {
        let picture = golden("wide");
        for fit in [Fit::Fill, Fit::Fit, Fit::Centre] {
            assert_eq!(fill(&picture, fit, &Part::of((900, 300)), GROUND), picture.to_rgba8());
        }
    }
}
