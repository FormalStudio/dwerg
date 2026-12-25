//! Pieces of a surface that the compositor places and moves by itself. `docs/PROTOCOL.md`, "Parts", has the rules.

use dwerg_protocol::client::dwerg_surface_v1::DwergSurfaceV1;
use dwerg_ui::gpui::{self, Bounds, Hsla, Pixels, Point, Rgba, Size, transparent_black};

pub use dwerg_protocol::client::dwerg_surface_v1::{Attach, Driver, Kind};

/// A piece, and the number that takes it from stop to stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// What it shows.
    pub kind: Kind,
    /// The point its rectangles count from.
    pub attach: Attach,
    /// The window whose preview that is a point of, or 0.
    pub target: u32,
    /// The number.
    pub driver: Driver,
    /// How much of the picture it shows. Nothing for one that shows none of it.
    pub size: Size<Pixels>,
    /// How it looks when the number is at the first of each pair, rising.
    pub stops: Vec<(u32, Stop)>,
}

impl Part {
    /// A piece that is placed on the surface.
    pub fn new(kind: Kind, driver: Driver, size: Size<Pixels>, stops: Vec<(u32, Stop)>) -> Self {
        Self { kind, attach: Attach::Surface, target: 0, driver, size, stops }
    }
}

/// How a piece looks at one place of its number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// Where in the picture what it shows begins.
    pub source: Point<Pixels>,
    /// Where it is on the surface.
    pub rect: Bounds<Pixels>,
    /// Of its corners.
    pub radius: Pixels,
    /// 0 to 1.
    pub opacity: f32,
    /// Of a solid one.
    pub color: Hsla,
}

impl Stop {
    /// A piece of the picture in the place it is drawn at, or a rectangle that says how large the surface is.
    pub fn picture(rect: Bounds<Pixels>) -> Self {
        Self { source: rect.origin, rect, radius: Pixels::ZERO, opacity: 1., color: transparent_black() }
    }

    /// A rectangle of one colour.
    pub fn solid(rect: Bounds<Pixels>, radius: Pixels, color: Hsla) -> Self {
        Self { source: Point::default(), rect, radius, opacity: 1., color }
    }

    /// The same as faint as this.
    pub fn faint(self, opacity: f32) -> Self {
        Self { opacity, ..self }
    }
}

/// What is left of a picture around a piece of it.
pub fn around(whole: Bounds<Pixels>, hole: Option<Bounds<Pixels>>) -> Vec<Bounds<Pixels>> {
    let Some(hole) = hole else { return vec![whole] };
    let rows = [(whole.top(), hole.top()), (hole.top(), hole.bottom()), (hole.bottom(), whole.bottom())];
    let left = (whole.left(), hole.left());
    let right = (hole.right(), whole.right());
    let all = (whole.left(), whole.right());
    let rects = [(all, rows[0]), (left, rows[1]), (right, rows[1]), (all, rows[2])]
        .map(|((left, right), (top, bottom))| Bounds::from_corners(gpui::point(left, top), gpui::point(right, bottom)));
    rects.into_iter().filter(|rect| rect.size.width > Pixels::ZERO && rect.size.height > Pixels::ZERO).collect()
}

/// Where an element is, on whole pixels of the display, so that a picture can be cut there.
pub fn on_pixels(rect: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let to = |at: Pixels, round: fn(f32) -> f32| gpui::px(round(at.as_f32() * scale) / scale);
    let corner = |at: Point<Pixels>, round| gpui::point(to(at.x, round), to(at.y, round));
    Bounds::from_corners(corner(rect.origin, f32::floor), corner(rect.bottom_right(), f32::ceil))
}

/// The colour as the protocol has it.
fn argb(color: Hsla) -> u32 {
    let Rgba { r, g, b, a } = color.to_rgb();
    let [a, r, g, b] = [a, r, g, b].map(|part| (part.clamp(0., 1.) * 255.).round() as u8);
    u32::from_be_bytes([a, r, g, b])
}

/// Has a surface shown in these pieces from its next commit on.
pub fn set(role: &DwergSurfaceV1, parts: &[Part]) {
    role.clear_parts();
    for part in parts {
        let [width, height] = [part.size.width, part.size.height].map(f64::from);
        role.add_part(part.kind, part.attach, part.target, part.driver, 0, width, height);
        for (at, stop) in &part.stops {
            let Bounds { origin, size } = stop.rect;
            let lengths = [stop.source.x, stop.source.y, origin.x, origin.y, size.width, size.height, stop.radius];
            let [source_x, source_y, x, y, width, height, radius] = lengths.map(f64::from);
            let opacity = f64::from(stop.opacity);
            role.add_stop(*at, source_x, source_y, x, y, width, height, radius, 0., 0., opacity, argb(stop.color));
        }
    }
}
