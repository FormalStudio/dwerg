//! What a key for the sound or the brightness has done: an icon, the name of the device and a bar, for a moment.
//!
//! The shell opens it itself, with the commit that has the new picture and the new place of the bar, so there is no frame
//! with an old one. The compositor moves the bar and the icon.

mod external;
mod icon;
mod key;

use std::{sync::OnceLock, time::Duration};

use dwerg_protocol::client::dwerg_surface_v1::Curve;
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Div, Entity, Hsla, InteractiveElement, IntoElement, ParentElement,
        Pixels, Render, Role as Name, SharedString, Size, StatefulInteractiveElement, Styled, Task, Window, canvas,
        div, point, px, rgb, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph};

pub(crate) use self::key::{BRIGHTNESS, KEYS, Key, speaker};
use crate::{
    look::Look,
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};

/// How long it stays after the last press.
const STAYS: Duration = Duration::from_millis(1500);
static KEPT: OnceLock<Duration> = OnceLock::new();

/// Has it stay this long instead, for a test whose own time stands still. Only before the first press.
pub fn stay_for(time: Duration) {
    KEPT.get_or_init(|| time);
}

/// How long the bar takes to its new place.
const MOVES: u32 = 100;

// Lengths of GNOME's at a font of 11 pt.
const SIZE: (f32, f32) = (248., 63.);
const ICON: (f32, f32) = (19., 32.);
const BAR: (f32, f32) = (63., 160.);
const THICK: f32 = 6.;
/// The top of the name's line and of the bar under it.
const NAMED: (f32, f32) = (14., 40.);
const LINE: f32 = 19.;
/// Between what is loud and what is louder than full.
pub(crate) const GAP: f32 = 3.;

/// What it says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Picture {
    icon: Glyph,
    /// What the bar measures.
    of: &'static str,
    /// 1 is full.
    level: f64,
    /// Where the bar ends, 1 or more.
    most: f64,
    /// Of the device, when there are several.
    name: Option<SharedString>,
}

impl Picture {
    /// The same for over the lock, where it is nobody's business what the user's devices are called.
    pub(crate) fn for_anybody(self) -> Self {
        Self { name: None, ..self }
    }
}

/// The surface on one display.
pub struct Osd {
    picture: Option<Picture>,
    surface: Option<Surface>,
    parts: Vec<Part>,
    /// Whether it is open, and whether it can be seen, which it still can be while it closes.
    is_open: bool,
    is_seen: bool,
    /// The next frame has to say where the bar is, and to open it.
    owes: bool,
    /// Held keys let one pulse finish before the next begins.
    pulsing: Option<Glyph>,
    closes: Task<()>,
    monitor: Option<external::Pending>,
}

/// Makes the one of a display, closed.
pub(crate) fn open(display: DisplayId, cx: &mut App) -> anyhow::Result<Entity<Osd>> {
    let osd = cx.new(|_| Osd {
        picture: None,
        surface: None,
        parts: Vec::new(),
        is_open: false,
        is_seen: false,
        owes: false,
        pulsing: None,
        closes: Task::ready(()),
        monitor: None,
    });
    let size = icon::buffer(&Look::of(cx).desktop);
    let options = SurfaceOptions { role: Role::Osd, name: "".into(), display: Some(display), size };
    let (view, heard) = (osd.clone(), osd.downgrade());
    let listener = move |event, cx: &mut App| {
        let hear = |osd: &mut Osd, cx: &mut Context<Osd>| match event {
            SurfaceEvent::Update(serial) => osd.is_locked_away(serial, cx),
            SurfaceEvent::Arrived(icon::TRACK) => osd.pulsing = None,
            SurfaceEvent::Closed(_) => osd.is_open = false,
            SurfaceEvent::Settled(State::Closed) => osd.is_seen = osd.is_open,
            _ => {}
        };
        heard.update(cx, hear).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    osd.update(cx, |osd, _| osd.surface = Some(surface));
    Ok(osd)
}

pub(crate) fn whole(style: &Style) -> Size<Pixels> {
    size(style.em(SIZE.0).ceil(), style.em(SIZE.1).ceil())
}

impl Osd {
    pub(crate) fn zoom(&mut self, level: f64, cx: &mut Context<Self>) {
        let icon = Glyph::symbolic(nd_icons::Icon::Search, "zoom-in-symbolic");
        let name = Some(format!("Zoom  {:.0}%", level * 100.).into());
        self.show(Picture { icon, of: "Zoom", level: level.log2() / 20_f64.log2(), most: 1., name }, cx);
    }

    pub(crate) fn brightness(&mut self, level: f64, cx: &mut Context<Self>) {
        self.show(Picture { icon: BRIGHTNESS, of: crate::words::BRIGHTNESS, level, most: 1., name: None }, cx);
    }

    /// Shows this for a while, from now on.
    pub(crate) fn show(&mut self, picture: Picture, cx: &mut Context<Self>) {
        if let Some(job) = &mut self.monitor {
            job.show = false;
        }
        self.picture = Some(picture);
        self.owes = true;
        cx.notify();
        self.closes = cx.spawn(async move |osd, cx| {
            cx.background_executor().timer(*KEPT.get_or_init(|| STAYS)).await;
            osd.update(cx, |osd, _| {
                osd.is_open = false;
                osd.surface.iter().for_each(Surface::close);
            })
            .ok();
        });
    }

    /// The session is locked. What it said is not for whoever sees the lock, also when nobody has seen it yet, and
    /// `serial` tells the compositor from which picture on that is so.
    fn is_locked_away(&mut self, serial: u32, cx: &mut Context<Self>) {
        if let Some(job) = &mut self.monitor {
            job.show = false;
        }
        self.picture = None;
        self.pulsing = None;
        (self.owes, self.is_open, self.is_seen) = (false, false, false);
        self.surface.iter().for_each(|surface| surface.ready(serial));
        cx.notify();
    }

    /// Has the size that the style gives it.
    pub(crate) fn measure(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            let whole = icon::buffer(&Look::of(cx).desktop);
            surface.window().update(cx, |_, window, _| surface.fit(window, whole)).ok();
        });
    }

    /// Has the compositor show the picture with the bar where it belongs, from the commit on that this frame ends with.
    fn cut(&mut self, pieces: Vec<Part>, time: u32) {
        let Some(surface) = &self.surface else { return };
        let role = surface.role();
        if self.parts != pieces {
            parts::set(role, &pieces);
            self.parts = pieces;
        }
        let Some(picture) = &self.picture else { return };
        if time == 0 {
            self.pulsing = None;
            role.set_track(icon::TRACK, f64::from(icon::END), 0, Curve::Linear);
        }
        if !std::mem::take(&mut self.owes) {
            return;
        }
        // It opens with the bar in its place, and only what can be seen moves.
        role.set_track(0, picture.level, if self.is_seen { time } else { 0 }, Curve::EaseOutQuad);
        if time != 0 && picture.of != crate::words::VOLUME && self.pulsing != Some(picture.icon) {
            role.set_track(icon::TRACK, 0., 0, Curve::Linear);
            role.set_track(icon::TRACK, f64::from(icon::END), icon::DURATION, Curve::Linear);
            self.pulsing = Some(picture.icon);
        }
        if !self.is_open {
            role.open();
            (self.is_open, self.is_seen) = (true, true);
        }
    }
}

/// Where the bar is and how long, from the side where lines begin.
struct Bar {
    whole: Size<Pixels>,
    left: Pixels,
    top: Pixels,
    long: Pixels,
    thick: Pixels,
    /// Where it is full, and where what is louder begins. Both are its end when nothing is.
    full: Pixels,
    over: Pixels,
    rtl: bool,
}

impl Bar {
    fn new(picture: &Picture, style: &Style) -> Self {
        let whole = whole(style);
        let (long, thick) = (style.em(BAR.1), style.em(THICK));
        let grid = style.shell.look.grid;
        let top = if picture.name.is_some() { style.em(NAMED.1) } else { grid.snap((whole.height - thick) / 2.) };
        let (full, over) = match picture.most > 1. {
            true => {
                let full = grid.snap(long / picture.most as f32);
                (full, full + style.em(GAP))
            }
            false => (long, long),
        };
        Self { whole, left: style.em(BAR.0), top, long, thick, full, over, rtl: style.is_rtl() }
    }

    /// A piece of it from one place to another.
    fn piece(&self, from: Pixels, to: Pixels) -> Bounds<Pixels> {
        let wide = to - from;
        let left = self.left + from;
        let left = if self.rtl { self.whole.width - left - wide } else { left };
        Bounds { origin: point(left, self.top), size: size(wide, self.thick) }
    }

    /// The picture, and over it the bar up to the level, which is the number of the track.
    fn parts(&self, ink: Hsla, loud: Hsla, has_over: bool) -> Vec<Part> {
        let nothing = size(px(0.), px(0.));
        let all = Bounds { origin: point(px(0.), px(0.)), size: self.whole };
        let fill = |stops: [(u32, Pixels, Pixels); 2], color| {
            let stops = stops.map(|(at, from, to)| (at, Stop::solid(self.piece(from, to), self.thick / 2., color)));
            Part::new(Kind::Solid, Driver::Track, nothing, stops.into())
        };
        let picture = Part::new(Kind::Picture, Driver::Track, self.whole, vec![(0, Stop::picture(all))]);
        let level = fill([(0, px(0.), px(0.)), (1, px(0.), self.full)], ink);
        // The stops are whole numbers, and the bar ends before the second one.
        let twice = self.over + (self.long - self.over) * 2.;
        let over = has_over.then(|| fill([(1, self.over, self.over), (2, self.over, twice)], loud));
        [picture, level].into_iter().chain(over).collect()
    }
}

/// The colour of what is louder than full.
pub(crate) fn loud(style: &Style) -> Hsla {
    rgb(if style.is_dark() { 0xc01c28 } else { 0xe01b24 }).into()
}

/// An empty bar's colour. In the light scheme GNOME makes it from the text of that, and it is lighter.
fn track(style: &Style) -> Hsla {
    style.shell.on_osd.opacity(if style.is_dark() { 0.1 } else { 0.3 })
}

impl Render for Osd {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let all = div().id("osd").size_full();
        let osd = cx.entity();
        let cut = |pieces, time| {
            canvas(|_, _, _| {}, move |_, (), _, cx| osd.update(cx, |osd, _| osd.cut(pieces, time))).absolute().size_0()
        };
        let mut pieces = vec![icon::frame(&style)];
        let Some(picture) = self.picture.clone() else { return all.child(cut(pieces, 0)) };
        let bar = Bar::new(&picture, &style);
        let (ink, loud) = (style.shell.on_osd, loud(&style));
        let (time, has_over) = (if style.time().is_some() { MOVES } else { 0 }, picture.most > 1.);
        pieces.extend(bar.parts(ink, loud, has_over));
        let edge =
            div().absolute().size_full().rounded_full().border_1().border_color(style.shell.on_osd.opacity(0.02));
        let at = |Bounds { origin, size }: Bounds<Pixels>| -> Div {
            div().absolute().left(origin.x).top(origin.y).w(size.width).h(size.height)
        };
        let empty = |piece| at(piece).rounded(bar.thick / 2.).bg(track(&style));
        let (left, side) = (style.em(ICON.0), style.em(ICON.1));
        let left = if style.is_rtl() { bar.whole.width - left - side } else { left };
        let icon = Bounds {
            origin: point(left, style.shell.look.grid.snap((bar.whole.height - side) / 2.)),
            size: size(side, side),
        };
        let source = icon::add(&mut pieces, icon, &style, &picture);
        let line = Bounds {
            origin: point(bar.piece(px(0.), bar.long).left(), style.em(NAMED.0)),
            size: size(bar.long, style.em(LINE)),
        };
        let name = picture.name.map(|name| {
            style.text(at(line), Type::Title).text_center().text_color(ink).child(div().truncate().child(name))
        });
        all.role(Name::Meter)
            .aria_label(picture.of)
            .aria_numeric_value(if picture.of == "Zoom" {
                (20_f64.powf(picture.level) * 100.).round()
            } else {
                (picture.level * 100.).round()
            })
            .aria_min_numeric_value(if picture.of == "Zoom" { 100. } else { 0. })
            .aria_max_numeric_value(if picture.of == "Zoom" { 2000. } else { (picture.most * 100.).round() })
            .child(div().absolute().w(bar.whole.width).h(bar.whole.height).bg(style.shell.osd).child(edge))
            .child(at(source).child(glyph(picture.icon, side, ink, STROKE * 2.)))
            .children(name)
            .child(empty(bar.piece(px(0.), bar.full)))
            .children(has_over.then(|| empty(bar.piece(bar.over, bar.long))))
            .child(cut(pieces, time))
    }
}
