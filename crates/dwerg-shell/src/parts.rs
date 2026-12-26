//! Pieces of a surface that the compositor places and moves by itself. `docs/PROTOCOL.md`, "Parts", has the rules.

use dwerg_protocol::client::dwerg_surface_v1::DwergSurfaceV1;
use dwerg_ui::{
    gpui::{App, Bounds, Hsla, Pixels, Point, Rgba, Size, point, px, size, transparent_black},
    style::Style,
};

pub use dwerg_protocol::client::dwerg_surface_v1::{Attach, Driver, Kind};

use crate::look::Look;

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
    /// Which of the surface's own, for [`Driver::Track`].
    pub track: u32,
    /// How much of the picture it shows. Nothing for one that shows none of it.
    pub size: Size<Pixels>,
    /// How it looks when the number is at the first of each pair, rising.
    pub stops: Vec<(u32, Stop)>,
}

impl Part {
    /// A piece that is placed on the surface.
    pub fn new(kind: Kind, driver: Driver, size: Size<Pixels>, stops: Vec<(u32, Stop)>) -> Self {
        Self { kind, attach: Attach::Surface, target: 0, driver, track: 0, size, stops }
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
    /// How far from its left and its right edge it goes from nothing to all of it.
    pub fades: [Pixels; 2],
    /// 0 to 1.
    pub opacity: f32,
    /// Of a solid one.
    pub color: Hsla,
}

impl Stop {
    /// A piece of the picture in the place it is drawn at, or a rectangle that says how large the surface is.
    pub fn picture(rect: Bounds<Pixels>) -> Self {
        Self {
            source: rect.origin,
            rect,
            radius: Pixels::ZERO,
            fades: [Pixels::ZERO; 2],
            opacity: 1.,
            color: transparent_black(),
        }
    }

    /// A rectangle of one colour.
    pub fn solid(rect: Bounds<Pixels>, radius: Pixels, color: Hsla) -> Self {
        Self { source: Point::default(), rect, radius, fades: [Pixels::ZERO; 2], opacity: 1., color }
    }

    /// The same as faint as this.
    pub fn faint(self, opacity: f32) -> Self {
        Self { opacity, ..self }
    }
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
        role.add_part(part.kind, part.attach, part.target, part.driver, part.track, width, height);
        for (at, stop) in &part.stops {
            let Bounds { origin, size } = stop.rect;
            let lengths = [stop.source.x, stop.source.y, origin.x, origin.y, size.width, size.height, stop.radius];
            let [source_x, source_y, x, y, width, height, radius] = lengths.map(f64::from);
            let [left, right] = stop.fades.map(f64::from);
            let (opacity, color) = (f64::from(stop.opacity), argb(stop.color));
            role.add_stop(*at, source_x, source_y, x, y, width, height, radius, left, right, opacity, color);
        }
    }
}

/// Whether what stands over a bar of this style has another colour in the overview than over the desktop.
pub fn has_two_inks(bar: &Style, cx: &App) -> bool {
    bar.bar.ink != Look::of(cx).overview.bar.ink
}

/// The size of a picture with something of this size in each of the bar's inks, the overview's below the desktop's.
pub fn in_inks(whole: Size<Pixels>, bar: &Style, cx: &App) -> Size<Pixels> {
    size(whole.width, whole.height * if has_two_inks(bar, cx) { 2. } else { 1. })
}

/// What the compositor shows of such a picture. Nothing with one ink, where it is shown as it is.
pub fn inks(whole: Size<Pixels>, bar: &Style, cx: &App) -> Vec<Part> {
    if !has_two_inks(bar, cx) {
        return Vec::new();
    }
    let above = Stop::picture(Bounds { origin: point(px(0.), px(0.)), size: whole });
    let below = Stop { source: point(px(0.), whole.height), ..above };
    let row = |closed, open| Part::new(Kind::Picture, Driver::Overview, whole, vec![(0, closed), (1, open)]);
    let frame = Part::new(Kind::Frame, Driver::Overview, Size::default(), vec![(0, above)]);
    vec![frame, row(below.faint(0.), below), row(above, above.faint(0.))]
}
