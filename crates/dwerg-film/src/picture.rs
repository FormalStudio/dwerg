//! Pictures as an encoder wants them: BT.709 in the narrow range, with one colour for four pixels.

use crate::capture::Shot;

/// A rectangle of a picture. The default has nothing in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Part {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

impl Part {
    pub fn whole((right, bottom): (usize, usize)) -> Self {
        Self { left: 0, top: 0, right, bottom }
    }

    pub fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn size(self) -> (usize, usize) {
        (self.right - self.left, self.bottom - self.top)
    }

    /// The smallest one around both.
    pub fn with(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn within(self, other: Self) -> Self {
        let (left, top) = (self.left.max(other.left), self.top.max(other.top));
        Self { left, top, right: self.right.min(other.right).max(left), bottom: self.bottom.min(other.bottom).max(top) }
    }
}

/// The smallest side that every encoder takes.
const LEAST: usize = 16;

/// What was filmed last. Only what changes is converted again.
pub(crate) struct Picture {
    /// Of the planes. Both are even.
    pub size: (usize, usize),
    /// What of a shot is in it.
    region: Part,
    /// Where that is in it. The sides are even unless it is as large as the region.
    to: Part,
    /// The brightness, and then blue and red at half the size.
    pub planes: [Vec<u8>; 3],
}

impl Picture {
    pub fn new(region: Part) -> Self {
        let size = padded(region.size());
        let colour = vec![0; size.0 * size.1 / 4];
        let planes = [vec![0; size.0 * size.1], colour.clone(), colour];
        let mut picture = Self { size, region, to: region, planes };
        picture.place(region);
        picture
    }

    /// Makes room for another region: as large as it fits, in the middle of black.
    fn place(&mut self, region: Part) {
        let (from, whole) = (region.size(), self.size);
        let is_as_large = padded(from) == whole;
        let (width, height) = if is_as_large {
            from
        } else if whole.0 * from.1 <= whole.1 * from.0 {
            (whole.0, even(whole.0 * from.1 / from.0))
        } else {
            (even(whole.1 * from.0 / from.1), whole.1)
        };
        let middle = |whole: usize, side: usize| if is_as_large { 0 } else { ((whole - side) / 2) & !1 };
        let (left, top) = (middle(whole.0, width), middle(whole.1, height));
        (self.region, self.to) = (region, Part { left, top, right: left + width, bottom: top + height });
        for (plane, black) in self.planes.iter_mut().zip([16, 128, 128]) {
            plane.fill(black);
        }
    }

    /// Takes what is new of a picture. Returns false when nothing of it is in the region.
    pub fn take(&mut self, shot: &Shot) -> bool {
        if shot.region != self.region {
            self.place(shot.region);
        }
        let changed = shot.changed.within(self.region);
        if changed.is_empty() {
            return false;
        }
        if self.to != Part::whole(self.region.size()) {
            self.fit(shot, changed);
            return true;
        }
        let Part { left, top, .. } = self.region;
        let (width, height) = self.region.size();
        // Four pixels have one colour, so they are converted together.
        let (from, to) = ((changed.left - left) & !1, (changed.right - left).next_multiple_of(2).min(width));
        let (first, last) = ((changed.top - top) & !1, changed.bottom - top);
        let (stride, across) = (shot.size.0 * 4, self.size.0);
        let pixels = shot.pixels();
        let row = |y: usize| {
            let start = (top + y.min(height - 1)) * stride;
            &pixels[start + (left + from) * 4..start + (left + to) * 4]
        };
        let [bright, blue, red] = &mut self.planes;
        let wide = to.next_multiple_of(2) - from;
        for y in (first..last).step_by(2) {
            let (upper, lower) = (row(y), row(y + 1));
            for (y, row) in [(y, upper), (y + 1, lower)] {
                brightness(row, &mut bright[y * across + from..][..wide]);
            }
            let start = y / 2 * (across / 2) + from / 2;
            colours(upper, lower, &mut blue[start..][..wide / 2], &mut red[start..][..wide / 2]);
        }
        true
    }

    /// The same for a region of another size than its place. Each pixel is mixed of the four that are nearest to it.
    fn fit(&mut self, shot: &Shot, changed: Part) {
        let (from, to) = (self.region.size(), self.to.size());
        // A pixel reaches as far as its neighbours do.
        let span = |first: usize, last: usize, from: usize, to: usize| {
            let more = to / from + 2;
            ((first * to / from).saturating_sub(more) & !1, ((last * to).div_ceil(from) + more).min(to))
        };
        let columns = span(changed.left - self.region.left, changed.right - self.region.left, from.0, to.0);
        let rows = span(changed.top - self.region.top, changed.bottom - self.region.top, from.1, to.1);
        let (start, wide) = (self.to.left + columns.0, (columns.1 - columns.0).next_multiple_of(2));
        let columns: Vec<_> = (columns.0..columns.0 + wide).map(|x| nearest(x, from.0, to.0)).collect();
        let (pixels, stride) = (shot.pixels(), shot.size.0 * 4);
        let row = |y: usize| &pixels[(self.region.top + y) * stride + self.region.left * 4..][..from.0 * 4];
        let mut mixed = vec![0; from.0 * 4];
        let mut pair = [vec![0; wide * 4], vec![0; wide * 4]];
        let across = self.size.0;
        let [bright, blue, red] = &mut self.planes;
        for y in (rows.0..rows.1).step_by(2) {
            for (y, line) in (y..).zip(&mut pair) {
                let (upper, lower, part) = nearest(y, from.1, to.1);
                for ((mixed, a), b) in mixed.iter_mut().zip(row(upper)).zip(row(lower)) {
                    *mixed = mix(*a, *b, part);
                }
                let mixed = mixed.as_chunks::<4>().0;
                for (pixel, (left, right, part)) in line.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                    let (a, b) = (mixed[*left], mixed[*right]);
                    *pixel = [0, 1, 2, 3].map(|i| mix(a[i], b[i], *part));
                }
                brightness(line, &mut bright[(self.to.top + y) * across + start..][..wide]);
            }
            let start = (self.to.top + y) / 2 * (across / 2) + start / 2;
            colours(&pair[0], &pair[1], &mut blue[start..][..wide / 2], &mut red[start..][..wide / 2]);
        }
    }
}

/// The size of a picture with a region of this size in it.
fn padded((width, height): (usize, usize)) -> (usize, usize) {
    (width.next_multiple_of(2).max(LEAST), height.next_multiple_of(2).max(LEAST))
}

fn even(side: usize) -> usize {
    (side & !1).max(2)
}

/// The two pixels of a side that one of another length lies between, and how much of the second it has, of 256.
fn nearest(at: usize, from: usize, to: usize) -> (usize, usize, u16) {
    // From the middle of one pixel to the middle of the other.
    let place = ((2 * at + 1) * from * 128 / to).saturating_sub(128);
    let first = (place >> 8).min(from - 1);
    (first, (first + 1).min(from - 1), (place & 255) as u16)
}

fn mix(a: u8, b: u8, part: u16) -> u8 {
    ((u16::from(a) * (256 - part) + u16::from(b) * part) >> 8) as u8
}

/// One more than there are pixels gets the last one again.
fn brightness(row: &[u8], to: &mut [u8]) {
    let row = row.as_chunks::<4>().0;
    for (to, [blue, green, red, _]) in to.iter_mut().zip(row) {
        *to = ((47 * u16::from(*red) + 157 * u16::from(*green) + 16 * u16::from(*blue) + 128) >> 8) as u8 + 16;
    }
    if to.len() > row.len() {
        to[row.len()] = to[row.len() - 1];
    }
}

fn colours(upper: &[u8], lower: &[u8], blue: &mut [u8], red: &mut [u8]) {
    let (upper, rest) = upper.as_chunks::<8>();
    let (lower, below) = lower.as_chunks::<8>();
    let both = |a: &[u8; 8], b: &[u8; 8]| {
        let sum = |i: usize| i32::from(a[i]) + i32::from(a[i + 4]) + i32::from(b[i]) + i32::from(b[i + 4]);
        let (b, g, r) = (sum(0), sum(1), sum(2));
        let part = |sum: i32| ((sum + (128 << 10) + 512) >> 10) as u8;
        (part(112 * b - 86 * g - 26 * r), part(112 * r - 102 * g - 10 * b))
    };
    for (((a, b), blue), red) in upper.iter().zip(lower).zip(blue.iter_mut()).zip(red.iter_mut()) {
        (*blue, *red) = both(a, b);
    }
    if let (Ok(a), Ok(b)) = (<[u8; 4]>::try_from(rest), <[u8; 4]>::try_from(below)) {
        let twice = |[b, g, r, x]: [u8; 4]| [b, g, r, x, b, g, r, x];
        (blue[upper.len()], red[upper.len()]) = both(&twice(a), &twice(b));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another colour at each place of a picture of this size, as the compositor writes it.
    fn pixels((width, height): (usize, usize)) -> Vec<u8> {
        (0..width * height).flat_map(|i| [i * 7, i * 13 + 40, i * 29 + 80, 255].map(|part| part as u8)).collect()
    }

    fn of(colour: [u8; 3]) -> [u8; 3] {
        let [red, green, blue] = colour;
        let pixels = [blue, green, red, 0].repeat(16 * 16);
        let whole = Part::whole((16, 16));
        let mut picture = Picture::new(whole);
        assert!(picture.take(&Shot::of(&pixels, (16, 16), whole, whole)));
        let [bright, blue, red] = &picture.planes;
        for plane in &picture.planes {
            assert!(plane.iter().all(|part| *part == plane[0]), "an even picture is not even");
        }
        [bright[0], blue[0], red[0]]
    }

    #[test]
    fn colours_are_those_of_the_standard() {
        // From BT.709, rounded.
        for (colour, wanted) in [
            ([0, 0, 0], [16, 128, 128]),
            ([255, 255, 255], [235, 128, 128]),
            ([255, 0, 0], [63, 102, 240]),
            ([0, 255, 0], [173, 42, 26]),
            ([0, 0, 255], [32, 240, 118]),
        ] {
            let is = of(colour);
            assert!(is.iter().zip(wanted).all(|(is, wanted)| is.abs_diff(wanted) <= 1), "{colour:?}: {is:?}");
        }
    }

    fn part((left, top, right, bottom): (usize, usize, usize, usize)) -> Part {
        Part { left, top, right, bottom }
    }

    #[test]
    fn a_part_that_changes_leaves_what_a_whole_picture_would() {
        let size = (61, 47);
        let whole = Part::whole(size);
        let (old, new) = (vec![90; size.0 * size.1 * 4], pixels(size));
        // The film began with the region itself, with a larger one, with a smaller one and with one of another shape.
        for first in [None, Some((0, 0, 150, 90)), Some((0, 0, 20, 18)), Some((0, 0, 20, 120))] {
            for region in [whole, part((7, 5, 48, 38)), part((60, 46, 61, 47))] {
                for changed in [(3, 2, 20, 19), (11, 9, 12, 10), (0, 0, 61, 47), (40, 30, 61, 47)].map(part) {
                    let mut mixed = old.clone();
                    for y in changed.top..changed.bottom {
                        let row = (y * size.0 + changed.left) * 4..(y * size.0 + changed.right) * 4;
                        mixed[row.clone()].copy_from_slice(&new[row]);
                    }
                    let begin = || Picture::new(first.map_or(region, part));
                    let mut stepped = begin();
                    stepped.take(&Shot::of(&old, size, region, whole));
                    stepped.take(&Shot::of(&mixed, size, region, changed));
                    let mut at_once = begin();
                    at_once.take(&Shot::of(&mixed, size, region, whole));
                    assert!(stepped.planes == at_once.planes, "{first:?} {region:?} {changed:?}");
                }
            }
        }
    }

    #[test]
    fn a_region_is_cut_out_and_nothing_beside_it_counts() {
        let size = (64, 48);
        let region = part((20, 10, 50, 30));
        let mut pixels = vec![0; size.0 * size.1 * 4];
        for y in 10..30 {
            pixels[(y * 64 + 20) * 4..(y * 64 + 50) * 4].fill(255);
        }
        let mut picture = Picture::new(region);
        assert_eq!(picture.size, (30, 20));
        assert!(picture.take(&Shot::of(&pixels, size, region, Part::whole(size))));
        assert!(picture.planes[0].iter().all(|bright| *bright == 235));
        assert!(!picture.take(&Shot::of(&pixels, size, region, part((0, 0, 64, 10)))));
    }

    #[test]
    fn another_size_is_fitted_into_the_first_one_with_black_beside_it() {
        // The left half is black and the right one white.
        let halves = |(width, height): (usize, usize)| {
            (0..width * height).flat_map(|i| [if i % width < width / 2 { 0 } else { 255 }; 4]).collect::<Vec<u8>>()
        };
        let mut picture = Picture::new(Part::whole((60, 40)));
        // Twice as wide, half as high, half as large, twice as high, and then the first one again.
        for (size, shows) in [
            ((120, 40), (0, 10, 60, 30)),
            ((60, 20), (0, 10, 60, 30)),
            ((30, 20), (0, 0, 60, 40)),
            ((60, 80), (14, 0, 44, 40)),
            ((60, 40), (0, 0, 60, 40)),
        ] {
            let (whole, shows) = (Part::whole(size), part(shows));
            assert!(picture.take(&Shot::of(&halves(size), size, whole, whole)));
            assert_eq!((picture.size, picture.to), ((60, 40), shows), "{size:?}");
            let middle = (shows.left + shows.right) / 2;
            for (i, bright) in picture.planes[0].iter().enumerate() {
                let (x, y) = (i % 60, i / 60);
                let is_white = (middle..shows.right).contains(&x) && (shows.top..shows.bottom).contains(&y);
                // Both halves are mixed where they meet.
                if x.abs_diff(middle) > 1 {
                    assert_eq!(*bright, if is_white { 235 } else { 16 }, "{size:?} at {x}, {y}");
                }
            }
            assert!(picture.planes[1..].iter().flatten().all(|colour| *colour == 128));
        }
    }
}
