//! What an app drew at the corners and the edges of its window, by twenty pixels at most. Those that a format or a region
//! tells of are not read. The others are read in memory at once, or with the GPU, which nothing waits for.

use std::{sync::Arc, time::Duration};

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
    utils::{Buffer, Logical, Rectangle},
    wayland::shm::with_buffer_contents,
};

use super::{PATIENCE, TRIES, Told};
use crate::{
    State,
    output::STEPS,
    protocols::{blurred_parts, when_reached},
    surface::{picture_size, points as points_of, surface_size, tree_bounds},
};

/// Three in each corner, one in the middle of each edge, and one outside of it.
const POINTS: usize = 20;
/// The same corners, one point inside a client's translucent border.
const INSET: usize = 12;
/// The first of those outside.
const OUTSIDE: usize = 16;
/// How far the inner pixel of a corner is from its two sides. That is in the picture of a corner up to a radius of 34.
pub(super) const INNER: f64 = 10.;
/// In the outermost pixel, at every scale up to 4.
const OUTER: f64 = 0.25;
/// At a fractional scale an edge can lie between pixels, and the app has it on the one before or after. More than a pixel.
const OUTER_BETWEEN: f64 = 1.25;
/// From this much on a pixel is the window's. In the outermost one of a shadow there is next to nothing.
const SEEN: f32 = 0.25;
/// From this much on the pixel outside an edge is the window's, and not its shadow's.
const FILLED: f32 = 0.5;
/// How much larger than on a display of scale 1 the pixels are drawn, so that the outermost one is not at the edge of the
/// picture, which is smooth.
const ZOOM: f64 = 4.;
/// How long after a reading the same places are read again at the earliest. A video or an animation at a corner draws there
/// in every frame.
const AGAIN: Duration = Duration::from_secs(1);
/// An edge nearer than this to a whole pixel is on it.
const ON_PIXEL: f64 = 1e-3;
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
    /// The pixel outside the middle of an edge is the window's too. From the left one, clockwise.
    pub beyond: [bool; 4],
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

/// The last commit of each surface that was looked at. Smithay keeps the damage of only a few and calls the whole surface
/// drawn after that, so each has to be looked at when it comes.
pub(super) type Seen = Vec<(ObjectId, CommitCounter)>;

/// On which sides an app that rounds the edges of its window to pixels can have one more than the window has here, from the
/// left one, clockwise. `window` is in the coordinates of its root.
pub(super) fn between_pixels(window: Rect, scale: f64) -> [bool; 4] {
    let axis = |start: f64, length: f64| {
        let (first, last) = (start * scale, (start + length) * scale);
        let at = first.round();
        [(first + ON_PIXEL).floor() < at, (last - ON_PIXEL).ceil() > at + (length * scale).round()]
    };
    let ([left, right], [top, bottom]) = (axis(window.x, window.width), axis(window.y, window.height));
    [left, top, right, bottom]
}

/// How far the size of a window is from whole pixels, in the steps that a scale is in.
fn apart(window: Rect, scale: f64) -> [i64; 2] {
    [window.width, window.height].map(|side| (side * scale * STEPS).round() as i64 % STEPS as i64)
}

/// A surface of a window.
struct Layer<'a> {
    surface: &'a WlSurface,
    node: NodeId,
    content: ContentId,
    /// The piece of the picture that it shows.
    source: Rect,
    /// From the corner of the root.
    rect: Rect,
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
    // The second pixel of a 1× picture, and inside a border of one point at every scale.
    let inset = 1.5;
    // The middle of the pixel that an edge goes through.
    let before = |at: f64| ((at * scale + ON_PIXEL).floor() + 0.5) / scale;
    let after = |at: f64| ((at * scale - ON_PIXEL).ceil() - 0.5) / scale;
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
        (x + inset, y + inset),
        (right - inset, y + inset),
        (right - inset, bottom - inset),
        (x + inset, bottom - inset),
        (before(x), down),
        (across, before(y)),
        (after(right), down),
        (across, after(bottom)),
    ]
    .map(|(x, y)| Point::new(x, y))
}

/// By how much of each point is covered. A limit for all windows would be wrong: a terminal at 80% has square corners
/// without one opaque pixel, and in the notch of a round one can lie the app's own shadow.
fn judge(alpha: [f32; POINTS], whole: bool) -> Drawn {
    let edges = &alpha[8..INSET];
    let corners = std::array::from_fn(|i| {
        let (outer, inner) = (alpha[i * 2], alpha[i * 2 + 1]);
        if inner < SEEN {
            return Corner::Empty;
        }
        // A browser can include a translucent border in its geometry, inside its own shadow.
        // Look past it only if an adjoining edge is faint too. A small radius on an otherwise
        // solid frame is the client's own rounding.
        let border = !whole && (edges[i] < FILLED || edges[(i + 3) % 4] < FILLED);
        let sample = if border { outer.max(alpha[INSET + i]) } else { outer };
        if sample >= inner * 0.75 { Corner::Square } else { Corner::Rounded }
    });
    Drawn {
        corners,
        solid: std::array::from_fn(|i| alpha[i * 2 + 1] >= 1.),
        edges: edges.iter().all(|alpha| *alpha >= SEEN),
        whole,
        beyond: std::array::from_fn(|side| alpha[OUTSIDE + side] >= FILLED),
    }
}

/// For a window that nothing could be read of: square, and nothing outside it.
fn unread(whole: bool) -> Drawn {
    judge(std::array::from_fn(|i| if i < OUTSIDE { 1. } else { 0. }), whole)
}

fn over(below: f32, alpha: f32) -> f32 {
    alpha + below * (1. - alpha)
}

/// The middle of the picture's pixel that `at` is in, on one axis of a picture of which `length` from `start` is shown. The
/// GPU mixes the pixels on both sides of any other place, and the one outside a corner is the app's shadow.
fn texel(at: f64, (start, length): (f64, f64), scale: f64) -> f64 {
    let middle = ((at * scale).floor() + 0.5) / scale;
    // Of a pixel that a crop goes through, the middle can be left out.
    if (start..start + length).contains(&middle) { middle } else { at }
}

/// A place in a surface's picture, in the pixels of its buffer.
fn in_buffer(state: &RendererSurfaceState, at: Point) -> Option<smithay::utils::Point<f64, Buffer>> {
    let at = smithay::utils::Point::<f64, Logical>::from((at.x, at.y));
    let size = state.buffer_size()?.to_f64();
    Some(at.to_buffer(f64::from(state.buffer_scale()), state.buffer_transform(), &size))
}

fn commits(layers: &[Layer<'_>]) -> Seen {
    let commit = |layer: &Layer<'_>| {
        let commit = with_renderer_surface_state(layer.surface, |state| state.current_commit())?;
        Some((layer.surface.id(), commit))
    };
    layers.iter().filter_map(commit).collect()
}

/// Whether an app has drawn over one of the points that were read, in the commits after `seen`.
fn is_drawn_over(layers: &[Layer<'_>], points: &[Point; POINTS], read: &[Option<usize>; POINTS], seen: &Seen) -> bool {
    layers.iter().any(|layer| {
        let here = (0..POINTS).filter(|i| read[*i].is_some_and(|count| count > 0) && layer.covers(points[*i]));
        let places: Vec<_> = here.map(|i| layer.place(points[i])).collect();
        if places.is_empty() {
            return false;
        }
        let id = layer.surface.id();
        let Some((_, commit)) = seen.iter().find(|(surface, _)| *surface == id) else { return true };
        let drawn = with_renderer_surface_state(layer.surface, |state| {
            let damage = state.damage_since(Some(*commit));
            let mut pixels = places.iter().filter_map(|at| in_buffer(state, *at)).map(|at| at.to_i32_floor::<i32>());
            pixels.any(|pixel| damage.iter().any(|part| part.contains(pixel)))
        });
        drawn == Some(true)
    })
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

    /// How opaque a point of it is, when its buffer is in memory and has its alpha in a byte.
    fn alpha(&self, point: Point) -> Option<f32> {
        let at = self.place(point);
        with_renderer_surface_state(self.surface, |state| {
            let at = in_buffer(state, at)?;
            let read = with_buffer_contents(state.buffer()?, |memory, length, data| {
                if !matches!(data.format, Format::Argb8888 | Format::Abgr8888) {
                    return None;
                }
                let inside = |at: f64, side: i32| usize::try_from((at as i32).clamp(0, side - 1)).ok();
                let (x, y) = (inside(at.x, data.width)?, inside(at.y, data.height)?);
                let (offset, stride) = (usize::try_from(data.offset).ok()?, usize::try_from(data.stride).ok()?);
                let byte = Some(offset + y * stride + x * 4 + 3).filter(|byte| *byte < length)?;
                // SAFETY: the byte is in the pool, whose length Smithay says, and is read without a reference to it.
                Some(f32::from(unsafe { memory.add(byte).read_volatile() }) / 255.)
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
    if colors.len() < POINTS / 2 {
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
        let points = std::array::from_fn(|i| {
            Point::new(
                window.x + window.width * (i as f64 + 0.5) / POINTS as f64,
                window.y + (if i % 2 == 0 { 3_f64 } else { 7_f64 }).min(window.height / 2.),
            )
        });
        let quads = quads(&layers, &points, &std::array::from_fn::<_, POINTS, _>(|i| i));
        let Some((device, reading, _picture)) = self.begin_corners(self.window_gpu(id), quads) else { return };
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
        let (points, between) = (points(window, scale), between_pixels(window, scale));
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
            if (INSET..OUTSIDE).contains(&i) && (whole || scale.fract() != 0.) {
                // Only clients with their own shadow need this. Fractional scales already sample here.
                return Some(0);
            }
            if let Some(side) = i.checked_sub(OUTSIDE) {
                // An opaque region is in whole points, and says nothing of a part of one.
                return Some(if between[side] { layers.iter().filter(|layer| layer.covers(point)).count() } else { 0 });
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
        let key = Key {
            told,
            drawn_for,
            shadowed_picture,
            apart: apart(window, scale),
            margins,
            points: std::array::from_fn(unknown),
        };
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        if framed.key.as_ref() == Some(&key) && !framed.stale && (framed.tries == 0 || framed.reading.is_some()) {
            framed.over |= is_drawn_over(&layers, &points, &key.points, &framed.seen);
            framed.seen = commits(&layers);
            if framed.again.is_some() || !framed.over {
                return;
            }
            let wait = AGAIN.saturating_sub(now - framed.read_at);
            if !wait.is_zero() {
                let timer = self.after(wait, move |state| state.read_again(id));
                if let Some(framed) = self.framing.windows.get_mut(&id) {
                    framed.again = Some(timer);
                }
                return;
            }
        }
        (framed.stale, framed.over) = (false, false);
        framed.read_at = now;
        framed.seen = commits(&layers);
        let mut alpha = [1.; POINTS];
        let unread: Vec<_> = (0..POINTS).filter(|i| key.points[*i].is_some_and(|count| count > 0)).collect();
        (0..POINTS).filter(|i| key.points[*i] == Some(0)).for_each(|i| alpha[i] = 0.);
        framed.key = Some(key);
        if unread.is_empty() {
            return self.corners_known(id, judge(alpha, whole));
        }

        let in_memory = unread.iter().all(|i| {
            let mut covering = layers.iter().filter(|layer| layer.covers(points[*i]));
            let read = covering.try_fold(0., |below, layer| Some(over(below, layer.alpha(points[*i])?)));
            read.inspect(|read| alpha[*i] = *read).is_some()
        });
        #[cfg(feature = "test-control")]
        let in_memory = in_memory && self.framing.by_gpu.is_none();
        let quads = (!in_memory).then(|| quads(&layers, &points, &unread));
        self.framing.reads += 1;
        let number = self.framing.reads;
        let Some(quads) = quads else {
            return self.corners_known(id, judge(alpha, whole));
        };
        self.read_with_gpu(id, number, quads, alpha, unread, whole);
    }

    /// It is long enough since the last reading for what was drawn over it.
    fn read_again(&mut self, id: WindowId) {
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        framed.again = None;
        let before = framed.drawn.clone();
        self.frame_window(id);
        if self.framing.windows.get(&id).is_some_and(|framed| framed.drawn != before) {
            self.redraw_all();
        }
    }

    fn read_with_gpu(
        &mut self,
        id: WindowId,
        number: u64,
        quads: Vec<Quad>,
        mut alpha: [f32; POINTS],
        unread: Vec<usize>,
        whole: bool,
    ) {
        let waits =
            self.framing.windows.get(&id).is_some_and(|framed| framed.drawn.is_none() && framed.waits.is_none());
        let waits = waits.then(|| self.after(PATIENCE, move |state| state.shown_unread(id, whole)));
        if let Some(framed) = self.framing.windows.get_mut(&id) {
            framed.reading = Some(number);
            framed.waits = waits.or(framed.waits);
        }
        let gpu = self.window_gpu(id);
        let begun = self.begin_corners(gpu, quads);
        let Some((device, reading, _picture)) = begun else {
            return self.corners_known(id, self::unread(whole));
        };
        #[cfg(feature = "test-control")]
        if self.framing.by_gpu == Some(false) {
            return;
        }
        let ready = reading.ready.clone();
        when_reached(&self.handle.clone(), self, &ready, move |state| {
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
                    for i in unread {
                        alpha[i] = pixels.get(i * 4 + 3).map_or(1., |alpha| f32::from(*alpha) / 255.);
                    }
                    judge(alpha, whole)
                },
            );
            let is_news = state.framing.windows.get(&id).is_some_and(|framed| framed.drawn.as_ref() != Some(&drawn));
            state.corners_known(id, drawn);
            if is_news {
                state.frame_window(id);
                state.redraw_all();
            }
        });
    }

    fn begin_corners(&mut self, device: DeviceId, quads: Vec<Quad>) -> Option<(DeviceId, Reading, Offscreen)> {
        let (stage, time) = (OutputId::new(STAGE)?, self.now());
        let size = (POINTS as i32, 1);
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

    fn corners_known(&mut self, id: WindowId, drawn: Drawn) {
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        // Some apps show an empty picture first.
        let empty = !drawn.edges && drawn.corners == [Corner::Empty; 4];
        framed.tries = if empty { framed.tries.saturating_add(1) % (TRIES + 1) } else { 0 };
        framed.drawn = Some(drawn);
        framed.reading = None;
        if let Some(timer) = framed.waits.take() {
            self.cancel(timer);
        }
    }
}

/// Each point as a pixel of its own, side by side, with what the surfaces have there.
fn quads(layers: &[Layer<'_>], points: &[Point; POINTS], unread: &[usize]) -> Vec<Quad> {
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
            clips: vec![Clip { rect: Rect::new(i as f64, 0., 1., 1.), radius: 0.0.into(), open: false }],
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
        let mut pixels = [[12, 25, 36, 255]; POINTS];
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
    fn two_sizes_are_equally_far_from_whole_pixels_only_when_they_are() {
        let of = |width: f64, scale| apart(Rect::new(0., 0., width, 100.), scale)[0];
        assert_ne!(of(225., 143. / 120.), of(272., 143. / 120.), "268.125 and 324.133");
        assert_eq!(of(200., 1.25), of(204., 1.25));
        assert_eq!(of(201., 2.), 0);
    }

    #[test]
    fn an_app_can_have_a_pixel_more_only_where_an_edge_lies_between_two() {
        let window = |x, y, width, height| Rect::new(x, y, width, height);
        for (window, scale, between) in [
            (window(16., 10., 1018., 744.), 1., [false; 4]),
            (window(16., 10., 1018., 744.), 2., [false; 4]),
            // Its upper edge is at 12.5, and the right one at 1292.5, which the window here goes over.
            (window(16., 10., 1018., 744.), 1.25, [false, true, false, false]),
            (window(16., 16., 1017., 745.), 1.25, [false, false, true, true]),
            (window(0., 0., 1018., 744.), 1.25, [false; 4]),
        ] {
            assert_eq!(between_pixels(window, scale), between, "{window:?} at {scale}");
        }
    }
}
