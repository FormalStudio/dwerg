//! What is read of a window with a shadow of its own in whole pieces, pixel by pixel as the display has them: the outermost
//! pixels of an edge that lies between two, and its corners. A few points say nothing of the rest of an edge, nor how wide
//! the arc of a corner is.

use std::ops::Range;

use dwerg_layout::Rect;
use dwerg_scene::{Clip, Corners, Paint, Point, Quad};

use super::read::{Layer, ends, over};

/// The part of a corner that is read, in points. An app that rounds more than that has drawn a shape of its own.
const CORNER: f64 = 40.;
/// The same in pixels at most, for which the sheet has room.
const CORNER_MOST: i32 = 160;
/// How wide the sheet is that the GPU draws the pieces on.
const SHEET: i32 = 256;
/// The edges on the left and the right are cut into parts of this length, so that the sheet is about as high as a corner.
const DOWN: i32 = 128;
/// From this much on a pixel is the window's for certain. No shadow is opaque.
pub(super) const OPAQUE: f32 = 0.99;
/// How much of a pixel can be something else than the window where a corner is cut off. An app's arc and ours are both
/// smooth, and with less than this ours would be wider than one that lies inside of it.
pub(super) const LEFT: f64 = 0.04;
/// How much wider than the app's own an arc is at most that leaves no more than that, for one as wide as what is read.
const WIDER: f64 = 1.125;
/// How much wider an arc has to be to lie one pixel further in, in pixels.
pub(super) const PIXEL_IN: f64 = 2. + std::f64::consts::SQRT_2;

/// Pixels of the display, counted from the corner of a window's root.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Area {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Of {
    /// From the left one, clockwise.
    Edge(usize),
    /// From the upper left one, clockwise.
    Corner(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Piece {
    pub of: Of,
    pub area: Area,
}

impl Area {
    /// The part of a rectangle that is in it, both in points.
    pub fn within(self, rect: Rect, scale: f64) -> Option<Rect> {
        let Self { x, y, width, height } = self;
        let [left, top, right, bottom] = [x, y, x + width, y + height].map(|side| f64::from(side) / scale);
        let (x, y) = (left.max(rect.x), top.max(rect.y));
        let (width, height) = (right.min(rect.x + rect.width) - x, bottom.min(rect.y + rect.height) - y);
        // Less than that is what dividing leaves.
        (width > 1e-6 && height > 1e-6).then(|| Rect::new(x, y, width, height))
    }

    fn pixels(self) -> usize {
        (self.width * self.height).max(0) as usize
    }
}

impl Piece {
    /// How opaque the window is in the quarter of a corner that is the furthest in.
    pub fn depth(&self, read: &[f32]) -> f32 {
        let Of::Corner(i) = self.of else { return 1. };
        let (wide, high) = (self.area.width as usize, self.area.height as usize);
        let half = |is_far: bool, side: usize| if is_far { 0..side.div_ceil(2) } else { side / 2..side };
        let (columns, rows) = (half(is_right(i), wide), half(is_low(i), high));
        let pixels = rows.flat_map(|row| columns.clone().map(move |column| row * wide + column));
        let mut alpha: Vec<f32> = pixels.filter_map(|at| read.get(at).copied()).collect();
        let middle = alpha.len() / 2;
        if alpha.is_empty() { 1. } else { *alpha.select_nth_unstable_by(middle, f32::total_cmp).1 }
    }
}

/// The edge at the side of a corner, and the one above or below it.
pub(super) fn sides_of(corner: usize) -> (usize, usize) {
    (if is_right(corner) { 2 } else { 0 }, if is_low(corner) { 3 } else { 1 })
}

fn is_right(corner: usize) -> bool {
    corner == 1 || corner == 2
}

fn is_low(corner: usize) -> bool {
    corner >= 2
}

/// What is read of a window for these edges and corners. `outer` is the window with its title bar.
pub(super) fn of(window: Rect, outer: Rect, scale: f64, edges: [bool; 4], corners: [bool; 4]) -> Vec<Piece> {
    let whole = |(first, end): (f64, f64)| (first as i32, end as i32);
    let (left, right) = whole(ends(outer.x, outer.width, scale));
    let (top, bottom) = whole(ends(outer.y, outer.height, scale));
    // Beside the title bar there is nothing of the app's.
    let begin = (window.y * scale).round() as i32;
    // The pixel at each end is cut off with the corner, and is another edge's as well.
    let (across, down) = ((left + 1, right - 1), (begin + 1, bottom - 1));
    let mut pieces = Vec::new();
    for side in (0..4).filter(|side| edges[*side]) {
        let of = Of::Edge(side);
        if side % 2 == 0 {
            let x = if side == 0 { left } else { right - 1 };
            pieces.extend((down.0..down.1).step_by(DOWN as usize).map(|y| {
                let height = DOWN.min(down.1 - y);
                Piece { of, area: Area { x, y, width: 1, height } }
            }));
        } else {
            let y = if side == 1 { top } else { bottom - 1 };
            pieces.extend((across.0..across.1).step_by(SHEET as usize).map(|x| {
                let width = SHEET.min(across.1 - x);
                Piece { of, area: Area { x, y, width, height: 1 } }
            }));
        }
    }
    let side = ((CORNER * scale).round() as i32).min(CORNER_MOST).min((right - left) / 2).min((bottom - begin) / 2);
    for i in (0..4).filter(|i| corners[*i]) {
        let x = if is_right(i) { right - side } else { left };
        let y = if is_low(i) { bottom - side } else { top };
        pieces.push(Piece { of: Of::Corner(i), area: Area { x, y, width: side, height: side } });
    }
    pieces
}

/// How much of the pixel in a row and a column from a corner is inside an arc.
fn inside(column: usize, row: usize, radius: f64) -> f64 {
    let (x, y) = (radius - column as f64 - 0.5, radius - row as f64 - 0.5);
    if x <= 0. || y <= 0. { 1. } else { (radius - x.hypot(y) + 0.5).clamp(0., 1.) }
}

/// The least radius, in pixels, that cuts off all that is not the window from the corner of which this was read inwards. What
/// is seen through further in is a part of the window. Infinite for an arc wider than what is read, and none when no arc goes
/// round it. `solid` is how opaque the window is. `out` is how many pixels beside the corner and above or below it are not
/// shown, and `border` how many after those are a translucent border of the window. `mixed` is in how many something from
/// beyond the window can be mixed. Where that is so along the straight part of the edge as well, it says nothing of the arc.
pub(super) fn rounding(
    piece: &Piece,
    read: &[f32],
    solid: f32,
    out: [usize; 2],
    border: usize,
    mixed: [usize; 2],
) -> Option<f64> {
    let Of::Corner(i) = piece.of else { return None };
    let (wide, high) = (piece.area.width as usize, piece.area.height as usize);
    let (right, low) = (is_right(i), is_low(i));
    // How much of a pixel is not the window's.
    let share = |column: usize, row: usize| {
        let x = if right { wide - 1 - column } else { column };
        let y = if low { high - 1 - row } else { row };
        read.get(y * wide + x).map(|alpha| 1. - f64::from(alpha / solid))
    };
    let is_mixed = |column: usize, row: usize| share(column, row).is_some_and(|share| share > LEFT);
    let (left, above) = (out[0] + border, out[1] + border);
    let first = (
        (left..mixed[0].min(wide)).rfind(|column| is_mixed(*column, high - 1)).map_or(left, |last| last + 1),
        (above..mixed[1].min(high)).rfind(|row| is_mixed(wide - 1, *row)).map_or(above, |last| last + 1),
    );
    // Those pixels, and where they are from the corner that is cut.
    let mut others = Vec::new();
    let (mut next, mut seen) = (vec![first], vec![false; wide * high]);
    while let Some((column, row)) = next.pop() {
        if column >= wide || row >= high || std::mem::replace(&mut seen[row * wide + column], true) {
            continue;
        }
        let share = share(column, row)?;
        if share > LEFT {
            others.push((column - out[0], row - out[1], share));
            next.extend([(column + 1, row), (column, row + 1)]);
            next.extend((column > first.0).then(|| (column - 1, row)));
            next.extend((row > first.1).then(|| (column, row - 1)));
        }
    }
    let is_clean = |half: &usize| {
        let radius = *half as f64 / 2.;
        others.iter().all(|(column, row, share)| inside(*column, *row, radius) * share <= LEFT)
    };
    // An arc of half as much again can still be told from a straight strip along one side.
    let side = wide.min(high);
    let halves: Vec<_> = (0..=3 * side).collect();
    let least = halves.partition_point(|half| !is_clean(half));
    let radius = halves.get(least).map(|half| *half as f64 / 2.)?;
    Some(if radius <= side as f64 * WIDER { radius } else { f64::INFINITY })
}

/// How opaque each pixel of an area is, row by row, when all that is there has its buffer in memory.
pub(super) fn in_memory(layers: &[Layer<'_>], area: Area, scale: f64) -> Option<Vec<f32>> {
    let mut below = vec![0.; area.pixels()];
    for layer in layers.iter().filter(|layer| area.within(layer.rect, scale).is_some()) {
        add(layer, area, scale, &mut below)?;
    }
    Some(below)
}

/// One axis of a picture on the display.
struct Axis {
    /// Where it is, and the part of it that is shown there: the start and the length.
    place: (f64, f64),
    shown: (f64, f64),
    scale: f64,
    /// How many pixels it has for one of its points.
    dense: f64,
}

impl Axis {
    /// Across and down.
    fn both(rect: Rect, source: Rect, scale: f64, dense: f64) -> [Self; 2] {
        let axis = |place, shown| Self { place, shown, scale, dense };
        [axis((rect.x, rect.width), (source.x, source.width)), axis((rect.y, rect.height), (source.y, source.height))]
    }

    /// What is mixed into a pixel of the display.
    fn texels(&self, pixel: i32) -> Range<i32> {
        texels(f64::from(pixel) / self.scale, 1. / self.scale, self.place, self.shown, self.dense)
    }

    /// What is mixed into any of some pixels of the display.
    fn span(&self, first: i32, count: i32) -> Option<Range<i32>> {
        let (start, length) = self.place;
        let [begin, end] = [start, start + length].map(|at| (at * self.scale).round() as i32);
        let (first, last) = (first.max(begin), (first + count).min(end) - 1);
        let span = self.texels(first).start..self.texels(last).end;
        (first <= last && !span.is_empty()).then_some(span)
    }

    /// How many pixels of the display, from the first one on and by this step, have something from beyond an edge mixed in.
    fn mixed(&self, edge: f64, first: i32, step: i32) -> usize {
        let ((start, length), (from, size)) = (self.place, self.shown);
        let edge = (from + (edge - start) / length * size) * self.dense;
        let is_mixed = |pixel: &i32| {
            let texels = self.texels(*pixel);
            let beyond = if step > 0 { edge - f64::from(texels.start) } else { f64::from(texels.end) - edge };
            !texels.is_empty() && beyond > 0.01
        };
        (0..).map(|i| first + i * step).take_while(is_mixed).count()
    }
}

/// How many pixels of the display from each edge of a window inwards have something of a picture mixed in that is beyond that
/// edge. They are counted from the outermost ones of `outer`, as the pieces are.
pub(super) fn mixed((rect, source): (Rect, Rect), window: Rect, outer: Rect, scale: f64, dense: f64) -> [usize; 4] {
    let [across, down] = Axis::both(rect, source, scale, dense);
    let (wide, high) = (ends(outer.x, outer.width, scale), ends(outer.y, outer.height, scale));
    [
        across.mixed(window.x, wide.0 as i32, 1),
        down.mixed(window.y, high.0 as i32, 1),
        across.mixed(window.x + window.width, wide.1 as i32 - 1, -1),
        down.mixed(window.y + window.height, high.1 as i32 - 1, -1),
    ]
}

/// The columns and the rows of a picture, in its own pixels, that the pixels of an area are read from, in memory and by the
/// GPU. `dense` is how many it has for one of its points. None when it is not there.
pub(super) fn footprint(
    (rect, source): (Rect, Rect),
    area: Area,
    scale: f64,
    dense: f64,
) -> Option<(Range<i32>, Range<i32>)> {
    let [across, down] = Axis::both(rect, source, scale, dense);
    Some((across.span(area.x, area.width)?, down.span(area.y, area.height)?))
}

fn add(layer: &Layer<'_>, area: Area, scale: f64, below: &mut [f32]) -> Option<()> {
    layer.in_memory(|read, dense| {
        let [across, down] = Axis::both(layer.rect, layer.source, scale, dense);
        let columns: Vec<_> = (area.x..area.x + area.width).map(|pixel| across.texels(pixel)).collect();
        let rows: Vec<_> = (area.y..area.y + area.height).map(|pixel| down.texels(pixel)).collect();
        let pixels = rows.iter().flat_map(|row| columns.iter().map(move |column| (row, column)));
        for (below, (row, column)) in below.iter_mut().zip(pixels) {
            let mut least = if row.is_empty() || column.is_empty() { 0. } else { 1_f32 };
            for (x, y) in row.clone().flat_map(|y| column.clone().map(move |x| (x, y))) {
                let at = Point::new((f64::from(x) + 0.5) / dense, (f64::from(y) + 0.5) / dense);
                least = least.min(read(at)?);
            }
            *below = over(*below, least);
        }
        Some(())
    })
}

/// The pixels of a picture that a filter can mix into the one of the display at `at`, on one axis. Of the picture `shown` is
/// stretched over `rect`, and it has `dense` pixels for one of its points. None beside it.
fn texels(at: f64, side: f64, (start, length): (f64, f64), (from, size): (f64, f64), dense: f64) -> Range<i32> {
    let middle = at + side / 2.;
    if !(start..start + length).contains(&middle) {
        return 0..0;
    }
    let texel = |at: f64| (from + (at - start) / length * size) * dense;
    let (low, middle, high) = (texel(at), texel(middle), texel(at + side));
    // A pixel that it touches with less than this is not seen.
    let (low, high) = (low.min(middle - 0.5) + 0.01, high.max(middle + 0.5) - 0.01);
    (low.max(from * dense).floor() as i32)..(high.min((from + size) * dense).ceil() as i32)
}

/// A picture with the points in its first row and the pieces below.
pub(super) struct Sheet {
    pub size: (i32, i32),
    points: usize,
    /// Where the upper left corner of each piece is.
    places: Vec<(i32, i32)>,
}

impl Sheet {
    pub fn new(points: usize, pieces: &[Piece]) -> Self {
        if pieces.is_empty() {
            return Self { size: (points as i32, 1), points, places: Vec::new() };
        }
        let (mut x, mut y, mut high) = (0, 1, 0);
        let place = |piece: &Piece| {
            let Area { width, height, .. } = piece.area;
            if x + width > SHEET {
                (x, y, high) = (0, y + high, 0);
            }
            let at = (x, y);
            (x, high) = (x + width, high.max(height));
            at
        };
        let places = pieces.iter().map(place).collect();
        Self { size: (SHEET, y + high), points, places }
    }

    /// What the surfaces have in each piece, drawn as on the display.
    pub fn quads(&self, layers: &[Layer<'_>], pieces: &[Piece], scale: f64) -> Vec<Quad> {
        let quad = |i: usize, (area, (x, y)): (Area, (i32, i32)), layer: &Layer<'_>| {
            let [left, top, width, height] =
                [layer.rect.x, layer.rect.y, layer.rect.width, layer.rect.height].map(|side| (side * scale).round());
            let clip = Rect::new(x.into(), y.into(), area.width.into(), area.height.into());
            Quad {
                node: layer.node,
                part: (self.points + i) as u8,
                group: None,
                rect: Rect::new(left + f64::from(x - area.x), top + f64::from(y - area.y), width, height),
                zoom: 1.,
                radius: Corners::default(),
                fade: (0., 0.),
                opacity: 1.,
                shade: 0.,
                clips: vec![Clip { rect: clip, radius: 0.0.into() }],
                region: None,
                paint: Paint::Picture { id: layer.content, source: layer.source },
            }
        };
        let placed = pieces.iter().map(|piece| piece.area).zip(self.places.iter().copied());
        let of_piece = |(i, place): (usize, (Area, (i32, i32)))| {
            let there = layers.iter().rev().filter(move |layer| place.0.within(layer.rect, scale).is_some());
            there.map(move |layer| quad(i, place, layer))
        };
        placed.enumerate().flat_map(of_piece).collect()
    }

    /// The alpha of each piece, from the bytes of the picture.
    pub fn cut_up(&self, pieces: &[Piece], pixels: &[u8]) -> Vec<Vec<f32>> {
        let alpha = |x: i32, y: i32| {
            let byte = (y * self.size.0 + x) as usize * 4 + 3;
            pixels.get(byte).map_or(0., |alpha| f32::from(*alpha) / 255.)
        };
        let piece = |(piece, (x, y)): (&Piece, &(i32, i32))| {
            let rows = *y..y + piece.area.height;
            rows.flat_map(|row| (*x..x + piece.area.width).map(move |column| alpha(column, row))).collect()
        };
        pieces.iter().zip(&self.places).map(piece).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 60;

    /// A corner with a shadow beside an arc, whose window begins some pixels further in.
    fn corner(i: usize, radius: f64, from: usize) -> (Piece, Vec<f32>) {
        let side = SIDE as i32;
        let piece = Piece { of: Of::Corner(i), area: Area { x: 0, y: 0, width: side, height: side } };
        let pixel = |at: usize| {
            let (x, y) = (at % SIDE, at / SIDE);
            let x = if is_right(i) { SIDE - 1 - x } else { x };
            let y = if is_low(i) { SIDE - 1 - y } else { y };
            let share = if x < from || y < from { 0. } else { inside(x - from, y - from, radius) };
            (share + (1. - share) * 0.3) as f32
        };
        (piece, (0..SIDE * SIDE).map(pixel).collect())
    }

    #[test]
    fn a_corner_is_cut_as_far_in_as_the_app_has_rounded_it() {
        for i in 0..4 {
            let rounding_of = |radius, from, out, border| {
                let (piece, read) = corner(i, radius, from);
                rounding(&piece, &read, 1., out, border, [0; 2])
            };
            assert_eq!(rounding_of(0., 0, [0; 2], 0), Some(0.), "a square one");
            let twelve = rounding_of(12., 0, [0; 2], 0).unwrap();
            assert!((12.0..=15.).contains(&twelve), "{twelve} is not more than what is cut anyway");
            let wide = rounding_of(24., 0, [0; 2], 0).unwrap();
            assert!((24.0..=28.).contains(&wide), "{wide} for 24");
            assert_eq!(rounding_of(24., 1, [1; 2], 0), Some(wide), "a pixel of shadow that is not shown");
            let shown = rounding_of(0., 1, [0; 2], 0);
            assert_eq!(shown, Some(f64::INFINITY), "the same is shown, and only a very wide arc goes round it");
            assert_eq!(rounding_of(0., 2, [0; 2], 2), Some(0.), "a border");
            let most = rounding_of(60., 0, [0; 2], 0).unwrap();
            assert!((60.0..=66.).contains(&most), "{most} for an arc that is as wide as what was read");
            assert_eq!(rounding_of(75., 0, [0; 2], 0), Some(f64::INFINITY), "wider than that");
            assert_eq!(rounding_of(0., 12, [0; 2], 0), None, "no arc goes round two strips");
        }
    }

    #[test]
    fn what_is_seen_through_further_in_is_the_windows() {
        for i in 0..4 {
            let (piece, mut read) = corner(i, 24., 0);
            let fit = rounding(&piece, &read, 1., [0; 2], 0, [0; 2]);
            let (x, y) = (if is_right(i) { SIDE - 31 } else { 30 }, if is_low(i) { SIDE - 31 } else { 30 });
            read[y * SIDE + x] = 0.8;
            assert_eq!(rounding(&piece, &read, 1., [0; 2], 0, [0; 2]), fit, "corner {i}");
            assert_eq!(piece.depth(&read), 1.);
            let (piece, read) = corner(i, 60., 0);
            assert_eq!(piece.depth(&read), 1., "the widest arc that is followed leaves most of that quarter");
        }
    }

    #[test]
    fn what_a_filter_mixes_into_a_straight_edge_is_no_part_of_its_corner() {
        for i in 0..4 {
            let (piece, clean) = corner(i, 24., 0);
            let fit = |read: &[f32], mixed| rounding(&piece, read, 1., [0; 2], 0, mixed);
            assert_eq!(fit(&clean, [1; 2]), fit(&clean, [0; 2]), "an edge that is filled tells of the arc as well");
            let mut read = clean.clone();
            for along in 0..SIDE {
                let (x, y) = (if is_right(i) { SIDE - 1 } else { 0 }, if is_low(i) { SIDE - 1 } else { 0 });
                // A shadow is fainter towards its end.
                let most = 0.84 - 0.1 * (along as f32 / SIDE as f32);
                for at in [y * SIDE + along, along * SIDE + x] {
                    read[at] = read[at].min(most);
                }
            }
            assert_eq!(fit(&read, [0; 2]).filter(|radius| radius.is_finite()), None, "a row of shadow in the window");
            let radius = fit(&read, [1; 2]).unwrap();
            assert!((24.0..=28.).contains(&radius), "{radius} for 24 in corner {i}");
        }
    }

    #[test]
    fn a_filter_mixes_in_what_is_beyond_an_edge_where_a_picture_is_stretched() {
        let (window, picture) = (Rect::new(13., 13., 202., 150.), Rect::new(0., 0., 234., 182.));
        let mixed = |scale, dense| mixed((picture, picture), window, window, scale, dense);
        assert_eq!(mixed(1., 1.), [0; 4]);
        assert_eq!(mixed(2., 2.), [0; 4]);
        assert_eq!(mixed(2., 1.), [1; 4]);
        assert_eq!(mixed(3., 1.), [1; 4]);
        assert_eq!(mixed(4., 1.), [2; 4]);
        // What begins with the window has nothing beyond it.
        assert_eq!(super::mixed((window, window), window, window, 2., 1.), [0; 4]);
    }

    #[test]
    fn what_an_area_is_read_from_is_all_that_is_mixed_into_it() {
        // A picture of 150 by 115 pixels that is stretched over 240 by 184 points on a display at 125%.
        let (rect, source) = (Rect::new(0., 0., 240., 184.), Rect::new(0., 0., 150., 115.));
        let row = Area { x: 17, y: 16, width: 200, height: 1 };
        assert_eq!(footprint((rect, source), row, 1.25, 1.), Some((8..109, 7..9)));
        // What begins beside the picture is counted from its edge.
        let corner = Area { x: -4, y: -4, width: 8, height: 8 };
        assert_eq!(footprint((rect, source), corner, 1.25, 1.), Some((0..3, 0..3)));
        let beside = Area { x: 300, y: 0, width: 1, height: 40 };
        assert_eq!(footprint((rect, source), beside, 1.25, 1.), None);
    }

    #[test]
    fn the_pieces_lie_beside_each_other_on_the_sheet() {
        let window = Rect::new(17., 13., 1201., 901.);
        let pieces = of(window, window, 1.25, [true; 4], [true; 4]);
        let sheet = Sheet::new(16, &pieces);
        assert!(sheet.size.0 == SHEET && sheet.size.1 < 2 * CORNER_MOST, "{:?}", sheet.size);
        let mut taken = vec![false; (sheet.size.0 * sheet.size.1) as usize];
        taken[..SHEET as usize].fill(true);
        for (piece, (x, y)) in pieces.iter().zip(&sheet.places) {
            for (x, y) in (0..piece.area.height).flat_map(|row| (0..piece.area.width).map(move |i| (x + i, y + row))) {
                assert!(x < SHEET);
                assert!(!std::mem::replace(&mut taken[(y * SHEET + x) as usize], true), "{x}, {y} is taken twice");
            }
        }
        let long = |side| {
            let of_side = pieces.iter().filter(|piece| piece.of == Of::Edge(side));
            of_side.map(|piece| piece.area.pixels()).sum()
        };
        let sides: [usize; 4] = std::array::from_fn(long);
        assert_eq!(sides, [1124, 1499, 1124, 1499], "all but the ends");
    }

    #[test]
    fn a_pixel_of_the_display_is_read_of_each_one_that_is_mixed_into_it() {
        // One for one, one of a picture of half the scale, and one of a picture that is a little wider than its place.
        assert_eq!(texels(3.2, 0.8, (0., 80.), (0., 100.), 1.), 4..5);
        assert_eq!(texels(4., 1., (0., 80.), (0., 80.), 2.), 8..10);
        assert_eq!(texels(4., 1., (0., 80.), (0., 40.), 1.), 1..3);
        assert_eq!(texels(40., 1., (0., 80.), (0., 79.), 1.), 39..41);
        assert_eq!(texels(80., 1., (0., 80.), (0., 80.), 1.), 0..0);
    }
}
