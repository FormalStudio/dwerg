//! The compositor animates the ink between key presses. The shell draws it once, on transparent
//! ground beside the meter, so its ink can move independently of the background and the bar.

use super::{Part, Picture, Stop, whole};
use crate::{
    parts::{Driver, Kind},
    words,
};
use dwerg_ui::{
    gpui::{Bounds, Pixels, Size, point, px, size},
    style::Style,
};

pub(super) const TRACK: u32 = 1;
pub(super) const DURATION: u32 = 200;
pub(super) const END: u32 = 16;

/// Leave a little clear space between the edge of the pill and the icon for linear filtering.
fn start(style: &Style) -> Pixels {
    whole(style).width + px(4.)
}

pub(super) fn buffer(style: &Style) -> Size<Pixels> {
    size((start(style) + style.em(super::ICON.1)).ceil() + px(4.), whole(style).height)
}

pub(super) fn frame(style: &Style) -> Part {
    let area = Bounds { origin: point(px(0.), px(0.)), size: whole(style) };
    Part::new(Kind::Frame, Driver::Track, Size::default(), vec![(0, Stop::picture(area))])
}

/// Keep the theme's glyph at its native size. Match the waves to the level
/// and pass a glint around the sun, leaving its centre and the speaker body still.
pub(super) fn add(parts: &mut Vec<Part>, icon: Bounds<Pixels>, style: &Style, picture: &Picture) -> Bounds<Pixels> {
    let source = Bounds { origin: point(start(style), icon.top()), size: icon.size };
    let mut tile = |x: f32, y: f32, w: f32, h: f32, delay: Option<u32>| {
        let offset = point(icon.size.width * x, icon.size.height * y);
        let rect = Bounds { origin: icon.origin + offset, size: size(icon.size.width * w, icon.size.height * h) };
        let ink = Stop { source: source.origin + offset, ..Stop::picture(rect) };
        let mut stops = vec![(0, ink)];
        if let Some(at) = delay {
            if at > 0 {
                stops.push((at, ink));
            }
            stops.extend([
                (at + 2, ink.faint(0.82)),
                (at + 4, ink.faint(0.58)),
                (at + 6, ink.faint(0.72)),
                (at + 8, ink.faint(0.94)),
                (at + 9, ink),
            ]);
        }
        let mut part = Part::new(Kind::Picture, Driver::Track, rect.size, stops);
        part.track = TRACK;
        parts.push(part);
    };
    if picture.of == words::VOLUME {
        // A wave follows the same eased level as the meter. Holding a key can
        // retarget that motion, but never restarts a pulse or dims the horn.
        if picture.level == 0. {
            tile(0., 0., 1., 1., None);
        } else {
            let rtl = style.is_rtl();
            tile(if rtl { 0.5 } else { 0. }, 0., 0.5, 1., None);
            tile(if rtl { 0. } else { 0.5 }, 0., 0.5, 1., None);
            let Some(waves) = parts.last_mut() else { return source };
            let ink = waves.stops[0].1;
            waves.track = 0;
            waves.stops = vec![(0, ink.faint(0.7)), (1, ink)];
        }
    } else if picture.of == words::BRIGHTNESS {
        // A diagonal ray reaches ten pixels into a 32px glyph, but the
        // centre starts at eight. Leave a stepped opening around the disc.
        let mut sun = |x: f32, y: f32, w: f32, h: f32, at| tile(x / 32., y / 32., w / 32., h / 32., at);
        sun(10., 0., 12., 7., Some(0));
        sun(22., 0., 10., 10., Some(1));
        sun(25., 10., 7., 12., Some(2));
        sun(22., 22., 10., 10., Some(3));
        sun(10., 25., 12., 7., Some(4));
        sun(0., 22., 10., 10., Some(5));
        sun(0., 10., 7., 12., Some(6));
        sun(0., 0., 10., 10., Some(7));
        sun(10., 7., 12., 3., None);
        sun(7., 10., 18., 12., None);
        sun(10., 22., 12., 3., None);
    } else {
        tile(0., 0., 1., 1., Some(3));
    }
    source
}
