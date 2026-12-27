//! The compositor moves the icon between key presses. The shell draws it once, on transparent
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
pub(super) const END: u32 = 10;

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

/// In the symbolic speaker the horn ends just before the middle. Leave it in place while the
/// waves open from its mouth, as in nd_adwaita's Volume motif. A mute cross opens about its centre.
/// The sun grows radially, so its rays travel furthest. Keep the theme's own drawing throughout.
pub(super) fn add(parts: &mut Vec<Part>, icon: Bounds<Pixels>, style: &Style, picture: &Picture) -> Bounds<Pixels> {
    let source = Bounds { origin: point(start(style), icon.top()), size: icon.size };
    let speaker = picture.of == words::VOLUME;
    let muted = speaker && picture.level == 0.;
    let mut moving = Stop { source: source.origin, ..Stop::picture(icon) };
    if speaker {
        let half = icon.size.width / 2.;
        let mut fixed = moving;
        fixed.rect.size.width = half;
        moving.rect.size.width = half;
        let right = if style.is_rtl() { &mut fixed } else { &mut moving };
        right.source.x += half;
        right.rect.origin.x += half;
        parts.push(Part::new(Kind::Picture, Driver::Track, fixed.rect.size, vec![(0, fixed)]));
    }
    let pose = |scale: f32| {
        let mut stop = moving;
        let anchor = if speaker && !muted { if style.is_rtl() { 1. } else { 0. } } else { 0.5 };
        let scaled = size(moving.rect.size.width * scale, moving.rect.size.height * scale);
        let change = scaled - moving.rect.size;
        stop.rect.origin.x -= change.width * anchor;
        stop.rect.origin.y -= change.height / 2.;
        stop.rect.size = scaled;
        stop
    };
    let (begin, peak) = match (speaker, muted) {
        (_, true) => (0.50, 1.14),
        (true, _) => (0.72, 1.18),
        _ => (0.91, 1.15),
    };
    let stops = vec![
        (0, pose(begin)),
        (2, pose(1.)),
        (3, pose(peak)),
        (4, pose(peak)),
        (6, pose(1.03)),
        (8, pose(0.985)),
        (END, moving),
    ];
    let mut part = Part::new(Kind::Picture, Driver::Track, moving.rect.size, stops);
    part.track = TRACK;
    parts.push(part);
    source
}
