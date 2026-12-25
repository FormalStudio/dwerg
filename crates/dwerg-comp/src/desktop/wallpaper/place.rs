//! Where a picture goes on a display, with the sizes and the middles cut to whole pixels as GNOME cuts them.

use dwerg_settings::Fit;
use image::{DynamicImage, RgbaImage, imageops::FilterType};

pub(super) type Pixel = (i32, i32);

/// Where a display is on the desktop, for a picture that goes over all of them. In logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Place {
    pub at: Pixel,
    /// How large the desktop is with all displays.
    pub desktop: Pixel,
    /// Pixels of the display for each logical one, in 120ths.
    pub scale: i32,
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
        (Fit::Span, Some(Place { at, desktop, scale })) => {
            let pixels = |logical: i32| (i64::from(logical) * i64::from(scale) / 120) as i32;
            [-pixels(at.0), -pixels(at.1), pixels(desktop.0).max(1), pixels(desktop.1).max(1)]
        }
        (Fit::Centre, _) => middle(width, height),
        (Fit::Fit, _) if by[0] < by[1] => as_wide(),
        (Fit::Fit, _) => as_high(),
        _ if by[0] > by[1] => as_wide(),
        _ => as_high(),
    }
}

/// Which pixels of one side of a picture are seen, and where they go.
#[derive(Clone, Copy)]
struct Seen {
    from: u32,
    long: u32,
    to: i64,
    /// How long they are there.
    becomes: u32,
}

/// Of a side of so many `pixels` that goes to `at` and is `long` there, on a display with this much `room`.
fn seen(at: i32, long: i32, pixels: u32, room: i32) -> Option<Seen> {
    let by = f64::from(long) / f64::from(pixels);
    let (first, last) = (at.max(0), at.saturating_add(long).min(room));
    if first >= last {
        return None;
    }
    let [first, last] = [first, last].map(|there| f64::from(there - at) / by);
    let is_whole = |pixel: f64| (pixel - pixel.round()).abs() < 1e-6;
    let (from, end) = if is_whole(first) && is_whole(last) {
        (first.round(), last.round())
    } else {
        // The filter looks at some beside them.
        let beside = (2. / by).ceil().max(2.);
        ((first.floor() - beside).max(0.), (last.ceil() + beside).min(f64::from(pixels)))
    };
    Some(Seen {
        from: from as u32,
        long: (end - from) as u32,
        to: i64::from(at) + (from * by).round() as i64,
        becomes: ((end - from) * by).round().max(1.) as u32,
    })
}

/// A colour over the ground, which nothing is seen through.
fn over([r, g, b, a]: [u8; 4], ground: [u8; 3]) -> image::Rgba<u8> {
    let mix = |part: u8, below: u8| {
        ((u32::from(part) * u32::from(a) + u32::from(below) * (255 - u32::from(a)) + 127) / 255) as u8
    };
    image::Rgba([mix(r, ground[0]), mix(g, ground[1]), mix(b, ground[2]), 255])
}

/// The picture on a display. The ground is seen beside it and through it.
pub(super) fn fill(picture: &DynamicImage, fit: Fit, part: &Part, ground: [u8; 3]) -> RgbaImage {
    let part = Part { size: (part.size.0.max(1), part.size.1.max(1)), ..*part };
    let (across, down) = part.size;
    if let (Fit::Tile, Some(place)) = (fit, part.place) {
        return tile(&picture.to_rgba8(), &place, part.size, ground);
    }
    let mut filled = RgbaImage::from_pixel(across as u32, down as u32, over([0; 4], ground));
    let [x, y, width, height] = area(fit, (picture.width() as i32, picture.height() as i32), &part);
    let (columns, rows) = (seen(x, width, picture.width(), across), seen(y, height, picture.height(), down));
    let Some((columns, rows)) = columns.zip(rows) else { return filled };
    // Cut before it is scaled: a picture a thousand times as wide as it is high would take all memory the other way round.
    let cut = picture.crop_imm(columns.from, rows.from, columns.long, rows.long);
    let size = (columns.becomes, rows.becomes);
    let cut = if (cut.width(), cut.height()) == size {
        cut.into_rgba8()
    } else {
        cut.resize_exact(size.0, size.1, FilterType::CatmullRom).into_rgba8()
    };
    for (x, y, pixel) in cut.enumerate_pixels() {
        let (x, y) = (columns.to + i64::from(x), rows.to + i64::from(y));
        if (0..i64::from(across)).contains(&x) && (0..i64::from(down)).contains(&y) {
            filled.put_pixel(x as u32, y as u32, over(pixel.0, ground));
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
            .map(|(x, y)| over(picture.get_pixel(x, y).0, ground).0);
        let mix = |a: f32, b: f32, by: f32| a + (b - a) * by;
        let part = |i: usize| {
            let [a, b, c, d] = corners.map(|corner| f32::from(corner[i]));
            mix(mix(a, b, over_x), mix(c, d, over_x), over_y).round() as u8
        };
        image::Rgba([part(0), part(1), part(2), 255])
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
        let place = |x, scale| Some(Place { at: (x, 0), desktop: (1800, 600), scale });
        [Part { size: (1000, 600), place: place(0, 120) }, Part { size: (1600, 1000), place: place(1000, 240) }]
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
                    let place = Some(Place { at: (0, 0), desktop: size, scale: 120 });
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
