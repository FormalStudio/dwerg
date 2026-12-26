//! What an app drew at the corners and the edges of its window, by twelve pixels at most. Those that a format or a region
//! tells of are not read. The others are read in memory at once, or with the GPU, which nothing waits for.

use std::sync::Arc;

use dwerg_layout::{OutputId, Point, Rect, WindowId};
use dwerg_render::{ContentId, DeviceId, Offscreen, Reading};
use dwerg_scene::{Clip, Color, Corners, Frame, NodeId, Paint, Quad};
use smithay::{
    backend::{allocator::Fourcc, renderer::utils::with_renderer_surface_state},
    reexports::wayland_server::{
        Resource as _,
        protocol::{wl_shm::Format, wl_surface::WlSurface},
    },
    utils::{Logical, Rectangle},
    wayland::shm::with_buffer_contents,
};

use super::{PATIENCE, TRIES, Told};
use crate::{
    State,
    protocols::{blurred_parts, when_reached},
    surface::{points as points_of, tree_bounds},
};

/// Two in each corner and one in the middle of each edge.
const POINTS: usize = 12;
/// How far the inner pixel of a corner is from its two sides. That is in the picture of a corner up to a radius of 34.
const INNER: f64 = 10.;
/// In the outermost pixel, at every scale up to 4.
const OUTER: f64 = 0.25;
/// From this much on a pixel is the window's. In the outermost one of a shadow there is next to nothing.
const SEEN: f32 = 0.25;
/// How much larger than on a display of scale 1 the pixels are drawn, so that the outermost one is not at the edge of the
/// picture, which is smooth.
const ZOOM: f64 = 4.;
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
    /// The window goes up to the middle of every edge.
    pub edges: bool,
    /// The window is all there is of its surfaces, so it says of no shadow.
    pub whole: bool,
}

/// What a reading is good for. Not the size, nor who has the focus.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Key {
    told: Told,
    /// What is outside of the window's geometry on each side.
    margins: [f64; 4],
    /// Of each point: how many surfaces it has to be read of, or none when it is known to be the window's.
    points: [Option<usize>; POINTS],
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

fn points(Rect { x, y, width, height }: Rect) -> [Point; POINTS] {
    let (right, bottom) = (x + width, y + height);
    let (across, down) = (x + width / 2., y + height / 2.);
    let far = INNER + OUTER;
    [
        (x + OUTER, y + OUTER),
        (x + far, y + far),
        (right - OUTER, y + OUTER),
        (right - far, y + far),
        (right - OUTER, bottom - OUTER),
        (right - far, bottom - far),
        (x + OUTER, bottom - OUTER),
        (x + far, bottom - far),
        (across, y + OUTER),
        (right - OUTER, down),
        (across, bottom - OUTER),
        (x + OUTER, down),
    ]
    .map(|(x, y)| Point::new(x, y))
}

/// By how much of each point is covered. A limit for all windows would be wrong: a terminal at 80% has square corners
/// without one opaque pixel, and in the notch of a round one can lie the app's own shadow.
fn judge(alpha: [f32; POINTS], whole: bool) -> Drawn {
    let corner = |at: usize| match (alpha[at], alpha[at + 1]) {
        (_, inner) if inner < SEEN => Corner::Empty,
        (outer, inner) if outer >= inner * 0.75 => Corner::Square,
        _ => Corner::Rounded,
    };
    Drawn {
        corners: [corner(0), corner(2), corner(4), corner(6)],
        edges: alpha[8..].iter().all(|alpha| *alpha >= SEEN),
        whole,
    }
}

fn over(below: f32, alpha: f32) -> f32 {
    alpha + below * (1. - alpha)
}

impl Layer<'_> {
    fn covers(&self, point: Point) -> bool {
        self.rect.contains(point)
    }

    /// How opaque a point of it is, when its buffer is in memory and has its alpha in a byte.
    fn alpha(&self, point: Point) -> Option<f32> {
        let share = ((point.x - self.rect.x) / self.rect.width, (point.y - self.rect.y) / self.rect.height);
        let at = (self.source.x + share.0 * self.source.width, self.source.y + share.1 * self.source.height);
        with_renderer_surface_state(self.surface, |state| {
            let size = state.buffer_size()?.to_f64();
            let at = smithay::utils::Point::<f64, Logical>::from(at);
            let at = at.to_buffer(f64::from(state.buffer_scale()), state.buffer_transform(), &size);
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

impl State {
    /// Finds out what the app of a window has drawn, unless that is known.
    pub(super) fn look_at_corners(&mut self, id: WindowId, root: &WlSurface, window: Rect, told: Told) {
        let resized = self.pulled_size(id).is_some();
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        framed.stale |= resized;
        if resized && framed.drawn.is_some() {
            return;
        }
        let pictures = self.surfaces.laid(root).0;
        let layers: Vec<_> = self.surfaces.seen_in(root).filter(|(surface, ..)| surface.is_alive()).collect();
        let layers: Vec<_> = pictures
            .iter()
            .filter_map(|laid| {
                let (surface, node, rect) = *layers.iter().find(|(_, node, _)| *node == laid.node)?;
                let solid = solid(surface, rect, window);
                Some(Layer { surface, node, content: laid.content, source: laid.source, rect, solid })
            })
            .collect();
        let points = points(window);
        let unknown = |point: Point| {
            let known = layers.iter().any(|layer| layer.solid.iter().any(|part| part.contains(point)));
            (!known).then(|| layers.iter().filter(|layer| layer.covers(point)).count())
        };
        let all = tree_bounds(root);
        let margins = [
            window.x - all.x,
            window.y - all.y,
            all.x + all.width - window.x - window.width,
            all.y + all.height - window.y - window.height,
        ];
        let key = Key { told, margins, points: points.map(unknown) };
        let Some(framed) = self.framing.windows.get_mut(&id) else { return };
        if framed.key.as_ref() == Some(&key) && !framed.stale && (framed.tries == 0 || framed.reading.is_some()) {
            return;
        }
        framed.stale = false;
        let whole = margins == [0.; 4];
        let mut alpha = [1.; POINTS];
        let unread: Vec<_> = (0..POINTS).filter(|i| key.points[*i].is_some_and(|count| count > 0)).collect();
        (0..POINTS).filter(|i| key.points[*i] == Some(0)).for_each(|i| alpha[i] = 0.);
        framed.key = Some(key);
        if unread.is_empty() {
            return self.corners_known(id, judge(alpha, whole));
        }
        self.framing.reads += 1;
        let number = self.framing.reads;
        let in_memory = unread.iter().all(|i| {
            let mut covering = layers.iter().filter(|layer| layer.covers(points[*i]));
            let read = covering.try_fold(0., |below, layer| Some(over(below, layer.alpha(points[*i])?)));
            read.inspect(|read| alpha[*i] = *read).is_some()
        });
        #[cfg(feature = "test-control")]
        let in_memory = in_memory && self.framing.by_gpu.is_none();
        if in_memory {
            return self.corners_known(id, judge(alpha, whole));
        }
        let quads = quads(&layers, &points, &unread);
        self.read_with_gpu(id, number, quads, alpha, unread, whole);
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
            return self.corners_known(id, judge([1.; POINTS], whole));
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
            let pixels = pixels.unwrap_or(&[u8::MAX; 4 * POINTS]);
            for i in unread {
                alpha[i] = pixels.get(i * 4 + 3).map_or(1., |alpha| f32::from(*alpha) / 255.);
            }
            state.corners_known(id, judge(alpha, whole));
            state.frame_window(id);
            state.redraw_all();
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
            framed.drawn = Some(judge([1.; POINTS], whole));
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
        let (x, y) = ((points[i].x - layer.rect.x) * ZOOM, (points[i].y - layer.rect.y) * ZOOM);
        Quad {
            node: layer.node,
            part: i as u8,
            group: None,
            rect: Rect::new(i as f64 + 0.5 - x, 0.5 - y, layer.rect.width * ZOOM, layer.rect.height * ZOOM),
            zoom: 1.,
            radius: Corners::default(),
            fade: (0., 0.),
            opacity: 1.,
            shade: 0.,
            clips: vec![Clip { rect: Rect::new(i as f64, 0., 1., 1.), radius: 0.0.into(), open: false }],
            region: None,
            paint: Paint::Picture { id: layer.content, source: layer.source },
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
    fn a_corner_is_square_when_it_is_about_as_opaque_as_the_window() {
        let judged = |outer: f32, inner: f32| judge([outer, inner, 1., 1., 1., 1., 1., 1., 1., 1., 1., 1.], true);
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
        assert!(!judge([1., 1., 1., 1., 1., 1., 1., 1., 1., 0.05, 1., 1.], true).edges);
    }
}
