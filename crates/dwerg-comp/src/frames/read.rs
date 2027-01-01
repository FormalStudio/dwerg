//! What an app drew at the corners and the edges of its window, by sixteen pixels at most, and by whole [`pieces`] of one
//! with a shadow of its own. Pixels that a format or a region tells of are not read. The others are read in memory at once,
//! or with the GPU, which nothing waits for.

use std::{ops::Range, sync::Arc, time::Duration};

use dwerg_layout::{OutputId, Point, Rect, WindowId};
use dwerg_render::{ContentId, DeviceId, Offscreen, Reading};
use dwerg_scene::{Clip, Color, Corners, Frame, NodeId, Paint, Quad};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::utils::{CommitCounter, RendererSurfaceState, with_renderer_surface_state},
    },
    reexports::wayland_server::{
        Resource as _,
        backend::ObjectId,
        protocol::{wl_shm::Format, wl_surface::WlSurface},
    },
    utils::{Buffer, Logical, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents,
};

use super::{
    PATIENCE, TRIES, Told,
    pieces::{self, Area, OPAQUE, Of, Piece, Sheet},
};
use crate::{
    State,
    output::STEPS,
    protocols::{blurred_parts, when_reached},
    surface::{picture_size, points as points_of, surface_size, tree_bounds},
};

/// Three in each corner, and one in the middle of each edge.
const POINTS: usize = 16;
/// The same corners, one point inside a client's translucent border.
const INSET: usize = 12;
/// How many pixels tell the colour of a title bar.
const SAMPLES: usize = 20;
/// How far the inner pixel of a corner is from its two sides. That is in the picture of a corner up to a radius of 34.
pub(super) const INNER: f64 = 10.;
/// In the outermost pixel, at every scale up to 4.
const OUTER: f64 = 0.25;
/// At a fractional scale an edge can lie between pixels, and the app has it on the one before or after. More than a pixel.
const OUTER_BETWEEN: f64 = 1.25;
/// From this much on a pixel is the window's. In the outermost one of a shadow there is next to nothing.
const SEEN: f32 = 0.25;
/// An edge under this is a translucent border.
const FILLED: f32 = 0.5;
/// How much larger than on a display of scale 1 the pixels are drawn, so that the outermost one is not at the edge of the
/// picture, which is smooth.
const ZOOM: f64 = 4.;
/// How long after a reading the same places are read again at the earliest. A video or an animation at a corner draws there
/// in every frame.
const AGAIN: Duration = Duration::from_secs(1);
/// An edge nearer than this to a whole pixel is on it.
const ON_PIXEL: f64 = 1e-3;
/// Inside a border of one point at every scale, and in the second pixel of a 1× picture.
const BORDER: f64 = 1.5;
/// The pixels are drawn as an output of their own, whose number no other has.
const STAGE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Corner {
    Square,
    /// The app rounded it, or cut it off.
    Rounded,
    /// There is nothing where a window would be.
    Empty,
}

/// What an app drew of a window.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Drawn {
    /// From the upper left one, clockwise.
    pub corners: [Corner; 4],
    /// An opaque sample just inside each corner, suitable for backing a cutout.
    pub solid: [bool; 4],
    /// The window goes up to the middle of every edge.
    pub edges: bool,
    /// The window is all there is of its surfaces, so it says of no shadow.
    pub whole: bool,
    /// The app filled the outermost pixels of an edge from one end to the other, where its window covers only a part of
    /// them. From the left one, clockwise.
    pub filled: [bool; 4],
    /// The least radius that cuts off all of the app's shadow in a corner that it rounded beside a square one, or 0.
    pub round: [f64; 4],
}

impl Drawn {
    /// What is sure of a window that has another size than the one that was read. An edge between two pixels can be on the
    /// other one now, and the arc beside it a pixel further in.
    pub fn at_another_size(mut self, scale: f64) -> Self {
        self.filled = [false; 4];
        if scale.fract() != 0. {
            self.round.iter_mut().filter(|round| **round > 0.).for_each(|round| *round += pieces::PIXEL_IN / scale);
        }
        self
    }

    /// Adds what was read of the pieces.
    fn measure(&mut self, read: &[(Piece, Vec<f32>)], wanted: &Wanted) {
        let Wanted { ref alpha, covered, mixed, scale, .. } = *wanted;
        self.filled = std::array::from_fn(|side| {
            let mut of_side = read.iter().filter(|(piece, _)| piece.of == Of::Edge(side)).peekable();
            of_side.peek().is_some() && of_side.all(|(_, alpha)| alpha.iter().all(|alpha| *alpha >= OPAQUE))
        });
        if !self.corners.contains(&Corner::Square) {
            return;
        }
        for (piece, read) in read {
            let Of::Corner(i) = piece.of else { continue };
            let (across, down) = pieces::sides_of(i);
            let out = [across, down].map(|side| usize::from(is_left_out(covered[side], self.filled[side])));
            let border = if has_border(alpha, i) { (BORDER * scale).ceil() as usize } else { 0 };
            let fit = |solid| pieces::rounding(piece, read, solid, out, border, [mixed[across], mixed[down]]);
            // An inner point that is fainter than the window further in is in the app's shadow, or is a part of the window that
            // is seen through. It says nothing of the corner then.
            let (inner, depth) = (alpha[i * 2 + 1], piece.depth(read));
            let deeper = (inner < depth * (1. - pieces::LEFT as f32)).then(|| fit(depth)).flatten();
            if deeper.is_some() {
                self.corners[i] = corner(alpha, i, depth, self.whole);
            }
            if self.corners[i] != Corner::Rounded {
                continue;
            }
            let radius = deeper.or_else(|| fit(inner));
            (self.corners[i], self.round[i]) = match radius.filter(|radius| radius.is_finite()) {
                Some(radius) => (Corner::Rounded, radius / scale),
                // What it drew there is no round corner, or a shape of its own.
                None => (Corner::Empty, 0.),
            };
        }
    }
}

/// Whether the outermost pixels of an edge are not shown, as they can hold the app's shadow.
pub(super) fn is_left_out(covered: f64, filled: bool) -> bool {
    covered < 1. - ON_PIXEL && !(filled && covered > ON_PIXEL)
}

/// What a reading is good for.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Key {
    told: Told,
    /// The scale of its display, and how many hundredths of a pixel its picture has for a point. The picture for another
    /// display comes later than the move there.
    drawn_for: (f64, i64),
    /// A client with a shadow can redraw its own frame when resized. The new geometry
    /// and buffer scale can already be known while the scene still has the old picture.
    shadowed_picture: Option<(Rect, Rect)>,
    /// How far its size is from whole pixels, see [`apart`]. An edge between two can be on either of them.
    apart: [i64; 2],
    /// What is outside of the window's geometry on each side.
    margins: [f64; 4],
    /// Of each point: how many surfaces it has to be read of, or none when it is known to be the window's.
    points: [Option<usize>; POINTS],
}

/// What is read of a window, and what is known of it without that.
struct Wanted {
    /// Of each point. Those in `unread` are filled in.
    alpha: [f32; POINTS],
    unread: Vec<usize>,
    pieces: Vec<Piece>,
    /// How much of its outermost pixels the window covers at each edge, and how many pixels there have something from beyond
    /// it mixed in.
    covered: [f64; 4],
    mixed: [usize; 4],
    scale: f64,
    whole: bool,
}

impl Wanted {
    /// `read` is the alpha of each piece.
    fn judge(&self, read: Vec<Vec<f32>>) -> Drawn {
        let mut drawn = judge(self.alpha, self.whole);
        let read: Vec<_> = self.pieces.iter().copied().zip(read).collect();
        drawn.measure(&read, self);
        drawn
    }
}

/// Each surface of a window as it was when that was looked at. Smithay keeps the damage of only a few commits and calls the
/// whole surface drawn after that, so each has to be looked at when it comes.
pub(super) type Seen = Vec<Sight>;

pub(super) struct Sight {
    surface: ObjectId,
    commit: CommitCounter,
    source: Rect,
    rect: Rect,
}

/// The first pixel of a window on one axis and the one after its last, from the corner of its root: the upper left corner and
/// the size are rounded, as the scene does it.
pub(super) fn ends(start: f64, length: f64, scale: f64) -> (f64, f64) {
    let first = (start * scale).round();
    (first, first + (length * scale).round())
}

/// How much of its outermost pixels a window covers, from the left one, clockwise. Less than 1 where an edge lies between
/// two, and 0 where rounding gave it one more. `window` is in the coordinates of its root.
pub(super) fn covered(window: Rect, scale: f64) -> [f64; 4] {
    let axis = |start: f64, length: f64| {
        let (first, end) = ends(start, length, scale);
        [first + 1. - start * scale, (start + length) * scale - end + 1.].map(|part| part.clamp(0., 1.))
    };
    let ([left, right], [top, bottom]) = (axis(window.x, window.width), axis(window.y, window.height));
    [left, top, right, bottom]
}

/// How far the size of a window is from whole pixels, in the steps that a scale is in.
fn apart(window: Rect, scale: f64) -> [i64; 2] {
    [window.width, window.height].map(|side| (side * scale * STEPS).round() as i64 % STEPS as i64)
}

/// A surface of a window.
pub(super) struct Layer<'a> {
    surface: &'a WlSurface,
    pub node: NodeId,
    pub content: ContentId,
    /// The piece of the picture that it shows.
    pub source: Rect,
    /// From the corner of the root.
    pub rect: Rect,
    /// Where it is opaque, and where blur is behind it.
    solid: Vec<Rect>,
}

/// Where a picture is on the display, which has its edges on whole pixels and stretches it by a part of one.
fn on_pixels(Rect { x, y, width, height }: Rect, scale: f64) -> Rect {
    let [left, top, right, bottom] = [x, y, x + width, y + height].map(|edge| (edge * scale).round() / scale);
    Rect::new(left, top, right - left, bottom - top)
}

fn points(Rect { x, y, width, height }: Rect, scale: f64) -> [Point; POINTS] {
    let (right, bottom) = (x + width, y + height);
    let (across, down) = (x + width / 2., y + height / 2.);
    let far = INNER + OUTER;
    let near = if scale.fract() == 0. { OUTER } else { OUTER_BETWEEN };
    [
        (x + near, y + near),
        (x + far, y + far),
        (right - near, y + near),
        (right - far, y + far),
        (right - near, bottom - near),
        (right - far, bottom - far),
        (x + near, bottom - near),
        (x + far, bottom - far),
        (across, y + near),
        (right - near, down),
        (across, bottom - near),
        (x + near, down),
        (x + BORDER, y + BORDER),
        (right - BORDER, y + BORDER),
        (right - BORDER, bottom - BORDER),
        (x + BORDER, bottom - BORDER),
    ]
    .map(|(x, y)| Point::new(x, y))
}

/// Whether an edge beside a corner is faint, as a browser has it that draws a border inside its geometry.
fn has_border(alpha: &[f32; POINTS], corner: usize) -> bool {
    [corner, (corner + 3) % 4].iter().any(|edge| alpha[INSET - 4 + edge] < FILLED)
}

/// Whether the outermost point of a corner is about as opaque as the window, which is `solid`.
fn corner(alpha: &[f32; POINTS], i: usize, solid: f32, whole: bool) -> Corner {
    // A browser can include a translucent border in its geometry, inside its own shadow.
    // Look past it only if an adjoining edge is faint too. A small radius on an otherwise
    // solid frame is the client's own rounding.
    let (outer, border) = (alpha[i * 2], !whole && has_border(alpha, i));
    let sample = if border { outer.max(alpha[INSET + i]) } else { outer };
    if sample >= solid * 0.75 { Corner::Square } else { Corner::Rounded }
}

/// By how much of each point is covered. A limit for all windows would be wrong: a terminal at 80% has square corners
/// without one opaque pixel, and in the notch of a round one can lie the app's own shadow.
fn judge(alpha: [f32; POINTS], whole: bool) -> Drawn {
    let edges = &alpha[8..INSET];
    let corners = std::array::from_fn(|i| {
        let inner = alpha[i * 2 + 1];
        if inner < SEEN { Corner::Empty } else { corner(&alpha, i, inner, whole) }
    });
    Drawn {
        corners,
        solid: std::array::from_fn(|i| alpha[i * 2 + 1] >= 1.),
        edges: edges.iter().all(|alpha| *alpha >= SEEN),
        whole,
        filled: [false; 4],
        round: [0.; 4],
    }
}

/// For a window that nothing could be read of: square, and its outermost pixels not known to be its own.
fn unread(whole: bool) -> Drawn {
    judge([1.; POINTS], whole)
}

pub(super) fn over(below: f32, alpha: f32) -> f32 {
    alpha + below * (1. - alpha)
}

/// The middle of the picture's pixel that `at` is in, on one axis of a picture of which `length` from `start` is shown. The
/// GPU mixes the pixels on both sides of any other place, and the one outside a corner is the app's shadow.
fn texel(at: f64, (start, length): (f64, f64), scale: f64) -> f64 {
    let middle = ((at * scale).floor() + 0.5) / scale;
    // Of a pixel that a crop goes through, the middle can be left out.
    if (start..start + length).contains(&middle) { middle } else { at }
}

/// Where a part of a surface's picture is in its buffer, in pixels.
fn in_buffer(state: &RendererSurfaceState, part: Rect) -> Option<Rectangle<f64, Buffer>> {
    let size = state.buffer_size()?.to_f64();
    Some(turned(part, size, f64::from(state.buffer_scale()), state.buffer_transform()))
}

/// The same for a picture of this size. A transform says how the buffer was turned, so the way into it is the inverse, as
/// where the GPU draws it. Smithay has the flipped quarter turns of a point the other way round than those of a rectangle.
fn turned(part: Rect, size: Size<f64, Logical>, dense: f64, by: Transform) -> Rectangle<f64, Buffer> {
    let part = Rectangle::<f64, Logical>::new((part.x, part.y).into(), (part.width, part.height).into());
    part.to_buffer(dense, by.invert(), &size)
}

fn sights(layers: &[Layer<'_>]) -> Seen {
    let sight = |layer: &Layer<'_>| {
        let commit = with_renderer_surface_state(layer.surface, |state| state.current_commit())?;
        Some(Sight { surface: layer.surface.id(), commit, source: layer.source, rect: layer.rect })
    };
    layers.iter().filter_map(sight).collect()
}

/// What is different in the surfaces of a window since they were looked at.
struct News<'a> {
    /// Where one came, went, or is shown in another way than before.
    moved: Vec<Rect>,
    /// What its app has drawn in each of the others.
    drawn: Vec<(&'a Layer<'a>, Vec<Rectangle<i32, Buffer>>)>,
    scale: f64,
}

impl<'a> News<'a> {
    fn since(seen: &Seen, layers: &'a [Layer<'a>], scale: f64) -> Self {
        let mut news = Self { moved: Vec::new(), drawn: Vec::new(), scale };
        for layer in layers {
            let id = layer.surface.id();
            let before = seen.iter().find(|sight| sight.surface == id);
            let same = before.filter(|sight| (sight.source, sight.rect) == (layer.source, layer.rect));
            if let Some(Sight { commit, .. }) = same {
                let damage = with_renderer_surface_state(layer.surface, |state| {
                    state.damage_since(Some(*commit)).iter().copied().collect::<Vec<_>>()
                });
                news.drawn.extend(damage.filter(|damage| !damage.is_empty()).map(|damage| (layer, damage)));
            } else {
                news.moved.push(layer.rect);
                news.moved.extend(before.map(|sight| sight.rect));
            }
        }
        let is_gone = |sight: &&Sight| layers.iter().all(|layer| layer.surface.id() != sight.surface);
        news.moved.extend(seen.iter().filter(is_gone).map(|sight| sight.rect));
        news
    }

    /// Whether the pixel that is read for a point can be another one.
    fn is_at(&self, point: Point) -> bool {
        let is_in = |(layer, damage): &(&Layer<'_>, Vec<Rectangle<i32, Buffer>>)| {
            let pixel = layer.covers(point).then(|| layer.pixel(point)).flatten();
            pixel.is_some_and(|pixel| damage.iter().any(|part| part.contains(pixel)))
        };
        self.moved.iter().any(|rect| rect.contains(point)) || self.drawn.iter().any(is_in)
    }

    /// The same for the pixels of an area.
    fn is_in(&self, area: Area) -> bool {
        let is_in = |(layer, damage): &(&Layer<'_>, Vec<Rectangle<i32, Buffer>>)| {
            let read = layer.footprint(area, self.scale);
            read.is_some_and(|read| damage.iter().any(|part| part.overlaps(read)))
        };
        self.moved.iter().any(|rect| area.within(*rect, self.scale).is_some()) || self.drawn.iter().any(is_in)
    }
}

impl Layer<'_> {
    fn covers(&self, point: Point) -> bool {
        self.rect.contains(point)
    }

    /// The place in the picture that is read for a point. In memory and with the GPU it is the same pixel.
    fn place(&self, point: Point) -> Point {
        let Self { rect, source, .. } = self;
        let scale = with_renderer_surface_state(self.surface, |state| f64::from(state.buffer_scale())).unwrap_or(1.);
        let at = |share: f64, start: f64, length: f64| texel(start + share * length, (start, length), scale);
        Point::new(
            at((point.x - rect.x) / rect.width, source.x, source.width),
            at((point.y - rect.y) / rect.height, source.y, source.height),
        )
    }

    /// The pixel of its buffer that is read for a point.
    fn pixel(&self, point: Point) -> Option<smithay::utils::Point<i32, Buffer>> {
        let Point { x, y } = self.place(point);
        let at = with_renderer_surface_state(self.surface, |state| in_buffer(state, Rect::new(x, y, 0., 0.))).flatten();
        at.map(|at| at.loc.to_i32_floor())
    }

    /// The pixels of its buffer that the ones of an area are read from.
    fn footprint(&self, area: Area, scale: f64) -> Option<Rectangle<i32, Buffer>> {
        with_renderer_surface_state(self.surface, |state| {
            let dense = f64::from(state.buffer_scale());
            let (columns, rows) = pieces::footprint((self.rect, self.source), area, scale, dense)?;
            let axis = |of: Range<i32>| (f64::from(of.start) / dense, f64::from(of.end - of.start) / dense);
            let ((x, width), (y, height)) = (axis(columns), axis(rows));
            Some(in_buffer(state, Rect::new(x, y, width, height))?.to_i32_round())
        })
        .flatten()
    }

    /// How many pixels of the display from each edge of the window inwards have something of it mixed in that is beyond that
    /// edge, from the left one, clockwise. `outer` is the window with its title bar.
    fn mixed(&self, window: Rect, outer: Rect, scale: f64) -> [usize; 4] {
        let dense = with_renderer_surface_state(self.surface, |state| f64::from(state.buffer_scale())).unwrap_or(1.);
        pieces::mixed((self.rect, self.source), window, outer, scale, dense)
    }

    /// How opaque a point of it is, when its buffer is in memory and has its alpha in a byte.
    fn alpha(&self, point: Point) -> Option<f32> {
        let at = self.place(point);
        self.in_memory(|read, _| read(at))
    }

    /// Hands out how to read the alpha at a place in the picture, and how many pixels its buffer has for one of the
    /// picture's.
    pub(super) fn in_memory<T>(&self, with: impl FnOnce(&dyn Fn(Point) -> Option<f32>, f64) -> Option<T>) -> Option<T> {
        with_renderer_surface_state(self.surface, |state| {
            let read = with_buffer_contents(state.buffer()?, |memory, length, data| {
                if !matches!(data.format, Format::Argb8888 | Format::Abgr8888) {
                    return None;
                }
                let inside = |at: f64, side: i32| usize::try_from((at as i32).clamp(0, side - 1)).ok();
                let (offset, stride) = (usize::try_from(data.offset).ok()?, usize::try_from(data.stride).ok()?);
                let alpha = |at: Point| {
                    let at = in_buffer(state, Rect::new(at.x, at.y, 0., 0.))?.loc;
                    let (x, y) = (inside(at.x, data.width)?, inside(at.y, data.height)?);
                    let byte = Some(offset + y * stride + x * 4 + 3).filter(|byte| *byte < length)?;
                    // SAFETY: the byte is in the pool, whose length Smithay says, and is read without a reference to it.
                    Some(f32::from(unsafe { memory.add(byte).read_volatile() }) / 255.)
                };
                with(&alpha, f64::from(state.buffer_scale()))
            });
            read.ok().flatten()
        })
        .flatten()
    }
}

/// Where a surface is known to be a part of the window: it is opaque, or its app has blur behind it. A region that goes over
/// the window's edge was laid without a look at the app's own shadow, and says nothing.
fn solid(surface: &WlSurface, rect: Rect, window: Rect) -> Vec<Rect> {
    let place = |part: Rect| Rect { x: rect.x + part.x, y: rect.y + part.y, ..part };
    let points = points_of(surface);
    let opaque = with_renderer_surface_state(surface, |state| {
        let regions = state.opaque_regions().unwrap_or_default().iter();
        let regions = regions.map(|r: &Rectangle<i32, Logical>| {
            let [x, y, width, height] = [r.loc.x, r.loc.y, r.size.w, r.size.h].map(|side| f64::from(side) / points);
            place(Rect::new(x, y, width, height))
        });
        regions.collect::<Vec<_>>()
    });
    let mut solid = opaque.unwrap_or_default();
    let blurred: Vec<_> = blurred_parts(surface, rect).iter().flat_map(Arc::as_ref).map(|part| place(*part)).collect();
    if blurred.iter().all(|part| is_in(part, window)) {
        solid.extend(blurred);
    }
    solid
}

fn is_in(part: &Rect, whole: Rect) -> bool {
    part.x >= whole.x
        && part.y >= whole.y
        && part.x + part.width <= whole.x + whole.width
        && part.y + part.height <= whole.y + whole.height
}

#[derive(Default)]
pub(super) struct Tint {
    pub color: Option<[u8; 3]>,
    candidate: Option<(Option<[u8; 3]>, u8)>,
    queued: bool,
    serial: u64,
    reading: u64,
    dirty: bool,
}

impl Tint {
    // Accept the first background promptly. Later changes must persist across
    // four samples, including when a single commit is followed by silence.
    fn observe(&mut self, next: Option<[u8; 3]>) -> bool {
        let near = |a: Option<[u8; 3]>, b: Option<[u8; 3]>| match (a, b) {
            (Some(a), Some(b)) => a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 6),
            _ => a == b,
        };
        if near(self.color, next) {
            self.candidate = None;
            return false;
        }
        if self.color.is_some() {
            let (base, n) = self.candidate.filter(|(base, _)| near(*base, next)).unwrap_or((next, 0));
            if n < 3 {
                self.candidate = Some((base, n + 1));
                self.dirty = true;
                return false;
            }
        }
        self.color = next;
        self.candidate = None;
        true
    }
}

#[test]
fn scrolling_past_contrasting_content_keeps_the_bar_until_a_background_settles() {
    let mut bar = Tint::default();
    assert!(bar.observe(Some([24; 3])));
    for _ in 0..10 {
        for c in [Some([180; 3]), Some([190; 3]), None, Some([27; 3])] {
            assert!(!bar.observe(c));
        }
    }
    assert_eq!(bar.color, Some([24; 3]));
    for v in [140, 141, 139] {
        assert!(!bar.observe(Some([v; 3])));
    }
    assert!(bar.observe(Some([142; 3])));
    assert_eq!(bar.color, Some([142; 3]));
}

// The median ignores isolated text and controls. Samples are premultiplied RGBA.
fn background(pixels: &[u8]) -> Option<[u8; 3]> {
    let mut colors = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] >= 128)
        .map(|p| [0, 1, 2].map(|i| (u16::from(p[i]) * 255 / u16::from(p[3])).min(255) as u8))
        .collect::<Vec<_>>();
    if colors.len() < SAMPLES / 2 {
        return None;
    }
    let middle = colors.len() / 2;
    Some(std::array::from_fn(|i| colors.select_nth_unstable_by_key(middle, |c| c[i]).1[i]))
}

impl State {
    pub(crate) fn bar_committed(&mut self, id: WindowId) {
        if let Some(tint) = self.framing.windows.get_mut(&id).and_then(|f| f.tint.as_mut()) {
            tint.dirty = true;
        }
    }

    pub(super) fn match_bar(&mut self, id: WindowId, enabled: bool) {
        let Some(frame) = self.framing.windows.get_mut(&id) else { return };
        if !enabled {
            frame.tint = None;
            return;
        }
        let tint = frame.tint.get_or_insert_with(|| Tint { dirty: true, ..Tint::default() });
        if tint.queued || !tint.dirty {
            return;
        }
        tint.queued = true;
        self.framing.tint_serial += 1;
        let serial = self.framing.tint_serial;
        tint.serial = serial;
        // Sample only after commits, coalescing bursts and including the last change.
        self.after(Duration::from_millis(125), move |state| state.sample_bar(id, serial));
    }

    fn sample_bar(&mut self, id: WindowId, serial: u64) {
        let Some(tint) = self.framing.windows.get_mut(&id).and_then(|f| f.tint.as_mut()) else { return };
        if tint.serial != serial {
            return;
        }
        tint.queued = false;
        tint.reading = serial;
        if !std::mem::take(&mut tint.dirty) {
            return;
        }
        let Some(root) = self.xdg.surface(id) else { return };
        let Some(window) = super::geometry(root) else { return };
        let scale = self.window_output(id).and_then(|output| self.outputs.info(output)).map_or(1., |info| info.scale);
        let layers = Self::frame_layers(&self.surfaces, root, window, scale);
        let points: [Point; SAMPLES] = std::array::from_fn(|i| {
            Point::new(
                window.x + window.width * (i as f64 + 0.5) / SAMPLES as f64,
                window.y + (if i % 2 == 0 { 3_f64 } else { 7_f64 }).min(window.height / 2.),
            )
        });
        let quads = quads(&layers, &points, &std::array::from_fn::<_, SAMPLES, _>(|i| i));
        let begun = self.begin_corners(self.window_gpu(id), quads, (SAMPLES as i32, 1));
        let Some((device, reading, _picture)) = begun else { return };
        when_reached(&self.handle.clone(), self, &reading.ready.clone(), move |state| {
            let Some(tint) = state.framing.windows.get_mut(&id).and_then(|f| f.tint.as_mut()) else { return };
            if tint.reading != serial {
                return;
            }
            let Some(pixels) = state.backend.renderer(device).and_then(|r| r.pixels(&reading).ok()) else { return };
            let color = background(pixels);
            if tint.observe(color) {
                state.frame_window(id);
                state.redraw_all();
            } else if tint.candidate.is_some() {
                state.match_bar(id, true);
            }
        });
    }

    fn frame_layers<'a>(
        surfaces: &'a crate::surface::Surfaces,
        root: &'a WlSurface,
        window: Rect,
        scale: f64,
    ) -> Vec<Layer<'a>> {
        let pictures = surfaces.laid(root).0;
        let layers: Vec<_> = surfaces.seen_in(root).filter(|(surface, ..)| surface.is_alive()).collect();
        pictures
            .iter()
            .filter_map(|laid| {
                let (surface, node, rect) = *layers.iter().find(|(_, node, _)| *node == laid.node)?;
                let solid = solid(surface, rect, window);
                let rect = on_pixels(rect, scale);
                Some(Layer { surface, node, content: laid.content, source: laid.source, rect, solid })
            })
            .collect()
    }

    /// Finds out what the app of a window has drawn, unless that is known.
    pub(super) fn look_at_corners(&mut self, id: WindowId, root: &WlSurface, window: Rect, told: Told, scale: f64) {
        let (resized, now) = (self.pulled_size(id).is_some(), self.now());
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        framed.stale |= resized;
        if resized && framed.drawn.is_some() {
            return;
        }
        let layers = Self::frame_layers(&self.surfaces, root, window, scale);
        let outer = self.with_bar(id, window);
        let (points, covered) = (points(window, scale), covered(outer, scale));
        let all = tree_bounds(root);
        let margins = [
            window.x - all.x,
            window.y - all.y,
            all.x + all.width - window.x - window.width,
            all.y + all.height - window.y - window.height,
        ];
        let whole = margins == [0.; 4];
        let unknown = |i: usize| {
            let point = points[i];
            if i >= INSET && (whole || scale.fract() != 0.) {
                // Only clients with their own shadow need this. Fractional scales already sample here.
                return Some(0);
            }
            let known = layers.iter().any(|layer| layer.solid.iter().any(|part| part.contains(point)));
            (!known).then(|| layers.iter().filter(|layer| layer.covers(point)).count())
        };
        let wide = picture_size(root)
            .zip(surface_size(root))
            .map_or(1., |(picture, shown)| f64::from(picture.0) / shown.width);
        let drawn_for = (scale, (wide * 100.).round() as i64);
        let shadowed_picture =
            layers.iter().find(|layer| !whole && layer.surface == root).map(|layer| (layer.source, layer.rect));
        let unknown: [_; POINTS] = std::array::from_fn(unknown);
        // For a window with a shadow of its own whose corners can be cut, as none of that shadow is to be left then. Of the
        // pixels that an edge goes through an opaque region says nothing: it is in whole points.
        let pieces = if whole || told.tiled {
            Vec::new()
        } else {
            let partly = |side: usize| covered[side] > ON_PIXEL && covered[side] < 1. - ON_PIXEL;
            let edges = std::array::from_fn(|side| partly(side) && !(told.barred && side == 1));
            let corners = std::array::from_fn(|i| unknown[i * 2].is_some() && !(told.barred && i < 2));
            pieces::of(window, outer, scale, edges, corners)
        };
        let key = Key { told, drawn_for, shadowed_picture, apart: apart(window, scale), margins, points: unknown };
        let mut restless = [false; 4];
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        if framed.key.as_ref() == Some(&key) && !framed.stale && (framed.tries == 0 || framed.reading.is_some()) {
            let news = News::since(&framed.seen, &layers, scale);
            let is_over = |of: Of| pieces.iter().any(|piece| piece.of == of && news.is_in(piece.area));
            // A square corner with an opaque point, and the corners of a window that rounded all of them, are told by the
            // points.
            let matters = |i: &usize| {
                framed.drawn.as_ref().is_none_or(|drawn| {
                    drawn.corners.contains(&Corner::Square) && !(drawn.corners[*i] == Corner::Square && drawn.solid[*i])
                })
            };
            let edges: [bool; 4] = std::array::from_fn(|side| is_over(Of::Edge(side)));
            let corners = (0..4).filter(matters).any(|i| is_over(Of::Corner(i)));
            let is_read = |i: &usize| key.points[*i].is_some_and(|count| count > 0);
            framed.over |=
                edges.contains(&true) || corners || (0..POINTS).filter(is_read).any(|i| news.is_at(points[i]));
            restless = framed.touched.map(|at| at.is_some_and(|at| now - at < AGAIN / 2));
            // What an edge was filled with can be gone, and a shadow there is seen until the next reading.
            for side in (0..4).filter(|side| edges[*side]) {
                (framed.touched[side], framed.unsure[side]) = (Some(now), true);
                framed.drawn.iter_mut().for_each(|drawn| drawn.filled[side] = false);
            }
            framed.seen = sights(&layers);
            if framed.again.is_some() || !framed.over {
                return;
            }
            let wait = AGAIN.saturating_sub(now - framed.read_at);
            if !wait.is_zero() {
                return self.read_later(id, wait);
            }
        }
        framed.current &= framed.key.as_ref() == Some(&key);
        (framed.stale, framed.over) = (false, false);
        (framed.read_at, framed.unsure) = (now, restless);
        framed.seen = sights(&layers);
        let mut alpha = [1.; POINTS];
        let unread: Vec<_> = (0..POINTS).filter(|i| key.points[*i].is_some_and(|count| count > 0)).collect();
        (0..POINTS).filter(|i| key.points[*i] == Some(0)).for_each(|i| alpha[i] = 0.);
        framed.key = Some(key);
        let mixed = layers.iter().map(|layer| layer.mixed(window, outer, scale));
        let mixed = mixed.fold([0; 4], |most, of| std::array::from_fn(|side| of[side].max(most[side])));
        let mut wanted = Wanted { alpha, unread, pieces, covered, mixed, scale, whole };
        if wanted.unread.is_empty() && wanted.pieces.is_empty() {
            return self.corners_known(id, wanted.judge(Vec::new()));
        }

        let in_memory = wanted.unread.iter().all(|i| {
            let mut covering = layers.iter().filter(|layer| layer.covers(points[*i]));
            let read = covering.try_fold(0., |below, layer| Some(over(below, layer.alpha(points[*i])?)));
            read.inspect(|read| wanted.alpha[*i] = *read).is_some()
        });
        #[cfg(feature = "test-control")]
        let in_memory = in_memory && self.framing.by_gpu.is_none();
        let drawn = || wanted.pieces.iter().map(|piece| pieces::in_memory(&layers, piece.area, scale)).collect();
        let read: Option<Vec<_>> = in_memory.then(drawn).flatten();
        self.framing.reads += 1;
        let number = self.framing.reads;
        if let Some(read) = read {
            return self.corners_known(id, wanted.judge(read));
        }
        let sheet = Sheet::new(POINTS, &wanted.pieces);
        let mut quads = quads(&layers, &points, &wanted.unread);
        quads.extend(sheet.quads(&layers, &wanted.pieces, scale));
        self.read_with_gpu(id, number, quads, sheet, wanted);
    }

    fn read_later(&mut self, id: WindowId, wait: Duration) {
        let timer = self.after(wait, move |state| state.read_again(id));
        if let Some(framed) = self.framing.windows.get_mut(&id) {
            framed.again = Some(timer);
        }
    }

    /// It is long enough since the last reading for what was drawn over it.
    fn read_again(&mut self, id: WindowId) {
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        framed.again = None;
        self.show_news(id, |state| state.frame_window(id));
    }

    /// Shows a window again when something else is known of it after this, or the same of the size that it has now.
    fn show_news(&mut self, id: WindowId, learn: impl FnOnce(&mut Self)) {
        let known = |state: &Self| {
            let framed = state.framing.windows.get(&id);
            framed.map(|framed| (framed.drawn.clone(), framed.current && !framed.stale))
        };
        let before = known(self);
        learn(self);
        if known(self) != before {
            self.frame_window(id);
            self.redraw_all();
        }
    }

    fn read_with_gpu(&mut self, id: WindowId, number: u64, quads: Vec<Quad>, sheet: Sheet, mut wanted: Wanted) {
        let whole = wanted.whole;
        let waits =
            self.framing.windows.get(&id).is_some_and(|framed| framed.drawn.is_none() && framed.waits.is_none());
        let waits = waits.then(|| self.after(PATIENCE, move |state| state.shown_unread(id, whole)));
        if let Some(framed) = self.framing.windows.get_mut(&id) {
            framed.reading = Some(number);
            framed.waits = waits.or(framed.waits);
        }
        let gpu = self.window_gpu(id);
        let begun = self.begin_corners(gpu, quads, sheet.size);
        let Some((device, reading, _picture)) = begun else {
            return self.corners_known(id, self::unread(whole));
        };
        #[cfg(feature = "test-control")]
        if self.framing.by_gpu == Some(false) {
            return;
        }
        let ready = reading.ready.clone();
        let answer = move |state: &mut Self| {
            if state.framing.windows.get(&id).is_none_or(|framed| framed.reading != Some(number)) {
                return;
            }
            let renderer = state.backend.renderer(device);
            let pixels = renderer.and_then(|renderer| {
                renderer.pixels(&reading).inspect_err(|error| tracing::warn!(%error, "no corner was read")).ok()
            });
            let drawn = pixels.map_or_else(
                || self::unread(whole),
                |pixels| {
                    for &i in &wanted.unread {
                        wanted.alpha[i] = pixels.get(i * 4 + 3).map_or(1., |alpha| f32::from(*alpha) / 255.);
                    }
                    wanted.judge(sheet.cut_up(&wanted.pieces, pixels))
                },
            );
            state.show_news(id, |state| state.corners_known(id, drawn));
        };
        // A renderer without fences answers at once, which hides what is shown until a GPU has.
        #[cfg(feature = "test-control")]
        if self.framing.by_gpu.is_some() {
            self.handle.insert_idle(move |state| when_reached(&state.handle.clone(), state, &ready, answer));
            return;
        }
        when_reached(&self.handle.clone(), self, &ready, answer);
    }

    fn begin_corners(
        &mut self,
        device: DeviceId,
        quads: Vec<Quad>,
        size: (i32, i32),
    ) -> Option<(DeviceId, Reading, Offscreen)> {
        let (stage, time) = (OutputId::new(STAGE)?, self.now());
        let frame = Frame {
            output: stage,
            time,
            size,
            scale: 1.,
            background: Color::default(),
            quads,
            groups: Vec::new(),
            cursor: None,
            fullscreen: None,
            moving: false,
        };
        self.bring_for_reading(device, &frame);
        let renderer = self.backend.renderer(device)?;
        let begun = renderer.offscreen(size).and_then(|mut picture| {
            renderer.draw(&frame, &mut picture)?;
            let reading = renderer.begin_read(&mut picture, Rectangle::from_size(size.into()), Fourcc::Abgr8888)?;
            Ok((device, reading, picture))
        });
        renderer.forget_output(stage);
        self.keep_read(device, &frame);
        begun.inspect_err(|error| tracing::warn!(%error, "the corners of a window were not read")).ok()
    }

    /// The window is seen though the GPU has not answered. It is taken to be square.
    fn shown_unread(&mut self, id: WindowId, whole: bool) {
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        framed.waits = None;
        if framed.drawn.is_none() {
            framed.drawn = Some(unread(whole));
            self.frame_window(id);
            self.redraw_all();
        }
    }

    fn corners_known(&mut self, id: WindowId, mut drawn: Drawn) {
        let now = self.now();
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        // An edge that its app goes on drawing at stays left out, and is looked at again once it is quiet.
        let sure = std::array::from_fn(|side| drawn.filled[side] && !framed.unsure[side]);
        let is_hidden = std::mem::replace(&mut drawn.filled, sure) != sure;
        framed.over |= is_hidden;
        let wait = (is_hidden && framed.again.is_none()).then(|| AGAIN.saturating_sub(now - framed.read_at));
        // Some apps show an empty picture first.
        let empty = !drawn.edges && drawn.corners == [Corner::Empty; 4];
        framed.tries = if empty { framed.tries.saturating_add(1) % (TRIES + 1) } else { 0 };
        framed.drawn = Some(drawn);
        (framed.reading, framed.current) = (None, true);
        if let Some(timer) = framed.waits.take() {
            self.cancel(timer);
        }
        if let Some(wait) = wait {
            self.read_later(id, wait);
        }
    }
}

/// Each point as a pixel of its own, side by side, with what the surfaces have there.
fn quads(layers: &[Layer<'_>], points: &[Point], unread: &[usize]) -> Vec<Quad> {
    let quad = |i: usize, layer: &Layer<'_>| {
        let (at, source) = (layer.place(points[i]), layer.source);
        let (width, height) = (layer.rect.width * ZOOM, layer.rect.height * ZOOM);
        let (x, y) = ((at.x - source.x) / source.width * width, (at.y - source.y) / source.height * height);
        Quad {
            node: layer.node,
            part: i as u8,
            group: None,
            rect: Rect::new(i as f64 + 0.5 - x, 0.5 - y, width, height),
            zoom: 1.,
            radius: Corners::default(),
            fade: (0., 0.),
            opacity: 1.,
            shade: 0.,
            clips: vec![Clip { rect: Rect::new(i as f64, 0., 1., 1.), radius: 0.0.into() }],
            region: None,
            paint: Paint::Picture { id: layer.content, source },
        }
    };
    let at = |i: usize| {
        let covering = layers.iter().rev().filter(move |layer| layer.covers(points[i]));
        covering.map(move |layer| quad(i, layer))
    };
    unread.iter().flat_map(|i| at(*i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_does_not_change_the_bar_and_transparent_content_uses_the_theme() {
        let mut pixels = [[12, 25, 36, 255]; SAMPLES];
        pixels[..6].fill([255; 4]);
        assert_eq!(background(pixels.as_flattened()), Some([12, 25, 36]));
        pixels[6..].fill([0; 4]);
        assert_eq!(background(pixels.as_flattened()), None);
    }

    #[test]
    fn a_corner_is_square_when_it_is_about_as_opaque_as_the_window() {
        let all = |change: &[(usize, f32)]| {
            let mut alpha = [1.; POINTS];
            change.iter().for_each(|(at, is)| alpha[*at] = *is);
            judge(alpha, true)
        };
        let judged = |outer: f32, inner: f32| all(&[(0, outer), (1, inner)]);
        for (outer, inner, corner) in [
            (1., 1., Corner::Square),
            (0.8, 0.8, Corner::Square),
            (0., 1., Corner::Rounded),
            (0.2, 0.8, Corner::Rounded),
            (0.3, 1., Corner::Rounded),
            (0., 0., Corner::Empty),
            (0.1, 0.1, Corner::Empty),
        ] {
            assert_eq!(judged(outer, inner).corners[0], corner, "{outer} beside {inner}");
        }
        assert!(judged(0., 0.).edges);
        assert!(!all(&[(9, 0.05)]).edges);
    }

    #[test]
    fn a_point_is_read_in_the_middle_of_the_pixel_it_is_in() {
        for (at, shown, scale, middle) in [
            // The corner of a browser's window, in a picture for a display of scale 1 and in one for 2.
            (16.25, (0., 1616.), 1., 16.5),
            (16.25, (0., 1616.), 2., 16.25),
            (1599.75, (0., 1616.), 1., 1599.5),
            (0.25, (0., 200.), 1., 0.5),
            // The crop begins behind the middle of its first pixel.
            (0.75, (0.6, 100.), 1., 0.75),
        ] {
            assert_eq!(texel(at, shown, scale), middle, "{at} in {shown:?} at {scale}");
        }
    }

    #[test]
    fn a_part_of_a_picture_is_found_in_a_buffer_that_was_turned_in_any_way() {
        type Place = fn(i32, i32) -> (i32, i32);
        // Where a pixel of a picture of 7 by 4 is then. A quarter turn is counter clockwise, and what is flipped is so first.
        const PLACES: [(Transform, Place); 8] = [
            (Transform::Normal, |x, y| (x, y)),
            (Transform::_90, |x, y| (y, 6 - x)),
            (Transform::_180, |x, y| (6 - x, 3 - y)),
            (Transform::_270, |x, y| (3 - y, x)),
            (Transform::Flipped, |x, y| (6 - x, y)),
            (Transform::Flipped90, |x, y| (y, x)),
            (Transform::Flipped180, |x, y| (x, 3 - y)),
            (Transform::Flipped270, |x, y| (3 - y, 6 - x)),
        ];
        for (by, place) in PLACES {
            for dense in [1, 2] {
                let points = |pixels: i32| f64::from(pixels) / f64::from(dense);
                let size = (points(7), points(4)).into();
                let part = |x, y, width, height| {
                    let part = Rect::new(points(x), points(y), points(width), points(height));
                    turned(part, size, f64::from(dense), by).to_i32_round::<i32>()
                };
                for (x, y) in (0..4).flat_map(|y| (0..7).map(move |x| (x, y))) {
                    let pixel = Rectangle::<i32, Buffer>::new(place(x, y).into(), (1, 1).into());
                    assert_eq!(part(x, y, 1, 1), pixel, "{x}, {y} by {by:?}");
                    let middle = Rect::new(points(x) + 0.5 * points(1), points(y) + 0.5 * points(1), 0., 0.);
                    let middle = turned(middle, size, f64::from(dense), by).loc.to_i32_floor::<i32>();
                    assert_eq!(middle, pixel.loc, "the middle of {x}, {y} by {by:?}");
                }
                let whole = Rectangle::<i32, Buffer>::bounding_box([place(2, 1), place(5, 2)].map(Into::into));
                let whole = Rectangle::new(whole.loc, (whole.size.w + 1, whole.size.h + 1).into());
                assert_eq!(part(2, 1, 4, 2), whole, "some of them by {by:?}");
            }
        }
    }

    #[test]
    fn two_sizes_are_equally_far_from_whole_pixels_only_when_they_are() {
        let of = |width: f64, scale| apart(Rect::new(0., 0., width, 100.), scale)[0];
        assert_ne!(of(225., 143. / 120.), of(272., 143. / 120.), "268.125 and 324.133");
        assert_eq!(of(200., 1.25), of(204., 1.25));
        assert_eq!(of(201., 2.), 0);
    }

    #[test]
    fn a_window_covers_a_part_of_an_outermost_pixel_only_where_an_edge_lies_between_two() {
        let window = |x, y, width, height| Rect::new(x, y, width, height);
        for (window, scale, parts) in [
            (window(16., 10., 1018., 744.), 1., [1.; 4]),
            (window(16., 10., 1018., 744.), 2., [1.; 4]),
            // Its upper edge is at 12.5, which is rounded to 13. The right one is at 1292.5 and the lower one at 942.5.
            (window(16., 10., 1018., 744.), 1.25, [1., 1., 0.5, 0.5]),
            // The lower edge is at 945, and 13 and the 933 of its height make 946.
            (window(16., 10., 1018., 746.), 1.25, [1., 1., 0.5, 0.]),
            (window(17., 16., 1017., 745.), 1.25, [0.75, 1., 1., 1.]),
            (window(0., 0., 1018., 744.), 1.25, [1., 1., 0.5, 1.]),
        ] {
            assert_eq!(covered(window, scale), parts, "{window:?} at {scale}");
        }
    }
}
