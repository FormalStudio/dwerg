//! The title under a notch, where the bar has no room for it. It slides out from behind the bar while the pointer is on the item.

use std::time::Instant;

use dwerg_protocol::client::dwerg_surface_v1::Curve;
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Entity, IntoElement, ParentElement, Pixels, Render, SharedString,
        Size, Styled, Task, Window, canvas, div, point, px, size, white,
    },
    style::{Style, Type},
};

use super::{
    NowPlaying, Seat,
    row::{BETWEEN, FADE, LONGEST, RESTS, SPEED, rolling, strip},
};
use crate::{
    look::Look,
    model::Desktop,
    parts::{self, Attach, Driver, Kind, Part, Stop},
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};

// Lengths of the extension at a font of 11 pt.
/// The widest title.
const TITLE: f32 = 420.;
/// Under the bar.
const BELOW: f32 = 6.;
/// How far it slides, and in how many milliseconds out and back.
const SLIDE: f32 = 16.;
const OUT: u32 = 200;
const BACK: u32 = 150;

/// The numbers of its motions.
const ROLL: u32 = 0;
const SLIDES: u32 = 1;

/// What a title that is too long does.
enum Roll {
    /// It is where it was left, and goes from its start when the task ends.
    Rests(Pixels, Option<Task<()>>),
    /// Since when.
    Goes(Instant),
}

/// How large everything is.
#[derive(Clone, Copy, Default, PartialEq)]
struct Shape {
    pill: Size<Pixels>,
    /// The title in it.
    title: Bounds<Pixels>,
    /// How far a title that is too long goes until it is back at its start.
    round: Option<Pixels>,
}

impl Shape {
    fn new(title: &SharedString, style: &Style, window: &Window) -> Self {
        let text = style.text_width(title, Type::Body, window).ceil();
        let most = style.em(TITLE);
        let (whole, high) = (style.label_width(text.min(most)), style.label_height());
        let title = Bounds { origin: point((whole - text.min(most)) / 2., px(0.)), size: size(text.min(most), high) };
        let round = (text > most).then(|| (text + style.em(BETWEEN)).ceil().min(LONGEST));
        Self { pill: size(whole, high), title, round }
    }

    /// The pill, and below it the strip of a title that goes round.
    fn picture(&self) -> Size<Pixels> {
        match self.round {
            Some(round) => size(self.pill.width.max(round + self.title.size.width), self.pill.height * 2.),
            None => self.pill,
        }
    }
}

/// The surface on one display.
pub(super) struct Hint {
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    display: DisplayId,
    surface: Option<Surface>,
    title: SharedString,
    shape: Shape,
    is_out: bool,
    /// Whether it slides, and does not only fade.
    slides: bool,
    roll: Roll,
    parts: Vec<Part>,
    /// Where the next frame has to send each motion, and in how many milliseconds.
    owes: Vec<(u32, f64, u32, Curve)>,
}

/// Makes the one of a display with a notch.
pub(super) fn open(
    display: DisplayId,
    seat: &Seat,
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    cx: &mut App,
) -> anyhow::Result<Entity<Hint>> {
    let hint = cx.new(|_| Hint {
        playing: playing.clone(),
        desktop: desktop.clone(),
        display,
        surface: None,
        title: SharedString::default(),
        shape: Shape::default(),
        is_out: false,
        slides: true,
        roll: Roll::Rests(px(0.), None),
        parts: Vec::new(),
        owes: Vec::new(),
    });
    let options = SurfaceOptions {
        role: Role::BarItem,
        name: "now-playing-hint".into(),
        display: Some(display),
        size: size(px(1.), px(1.)),
    };
    let heard = hint.downgrade();
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |hint, cx| hint.hear(event, cx)).ok();
    };
    let view = hint.clone();
    let surface = open_surface(cx, options, listener, move |window, cx| {
        window.set_input_region(Some(&[]));
        view.update(cx, |_, cx| {
            cx.observe_in(&playing, window, |hint, _, window, cx| hint.follow(window, cx)).detach();
            cx.observe_in(&desktop, window, |hint, _, window, cx| hint.follow(window, cx)).detach();
            cx.observe_global_in::<Look>(window, |hint, window, cx| hint.follow(window, cx)).detach();
        });
        view
    })?;
    // Its parts are placed at the notch, but without a bar it is not shown.
    surface.set_anchor(&seat.bar, seat.rect);
    let window = surface.window();
    hint.update(cx, |hint, _| hint.surface = Some(surface));
    window.update(cx, |_, window, cx| hint.update(cx, |hint, cx| hint.follow(window, cx)))?;
    Ok(hint)
}

impl Hint {
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let playing = self.playing.read(cx);
        let is_wrapped = playing.seats.get(&self.display).is_some_and(|seat| seat.gap.is_some());
        let player = playing.current().filter(|_| is_wrapped);
        let is_out = player.is_some()
            && playing.hovered == Some(self.display)
            && playing.open != Some(self.display)
            && !self.desktop.read(cx).is_covered(self.display, cx);
        let title = player.map(|player| player.title()).filter(|title| *title != self.title.as_ref());
        if let Some(title) = title.map(|title| SharedString::from(title.to_owned())) {
            self.title = title;
            self.stop(px(0.));
            cx.notify();
        }
        let style = Look::of(cx).desktop.on(window);
        let shape = Shape::new(&self.title, &style, window);
        let slides = style.time().is_some();
        if (self.shape, self.slides) != (shape, slides) {
            (self.shape, self.slides) = (shape, slides);
            self.stop(px(0.));
            cx.notify();
        }
        let picture = shape.picture();
        if let Some(surface) = &self.surface {
            surface.fit(window, picture);
        }
        if self.is_out != is_out {
            self.is_out = is_out;
            // It goes in as far round as it is, and comes out at its start.
            let at = if is_out { px(0.) } else { self.gone() };
            self.stop(at);
            let (to, time) = if is_out { (1., OUT) } else { (0., BACK) };
            self.owes.push((SLIDES, to, time, Curve::EaseOutQuad));
            cx.notify();
        }
        self.roll(cx);
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Arrived(ROLL) => self.arrived(cx),
            SurfaceEvent::Update(serial) => {
                self.surface.iter().for_each(|surface| surface.ready(serial));
                cx.notify();
            }
            _ => {}
        }
    }

    /// How far round the title is.
    fn gone(&self) -> Pixels {
        match self.roll {
            Roll::Rests(at, _) => at,
            Roll::Goes(since) => px(since.elapsed().as_secs_f32() * SPEED).min(self.shape.round.unwrap_or_default()),
        }
    }

    fn stop(&mut self, at: Pixels) {
        if matches!(self.roll, Roll::Goes(_)) {
            self.owes.push((ROLL, 0., 0, Curve::Linear));
        }
        self.roll = Roll::Rests(at, None);
    }

    /// Begins a round after a rest, whether something plays or not.
    fn roll(&mut self, cx: &mut Context<Self>) {
        let Roll::Rests(at, rest) = &mut self.roll else { return };
        let Some(round) = self.shape.round.filter(|_| self.is_out && self.slides) else {
            *rest = None;
            return;
        };
        if rest.is_some() {
            return;
        }
        *at = px(0.);
        *rest = Some(cx.spawn(async move |hint, cx| {
            cx.background_executor().timer(RESTS).await;
            let go = |hint: &mut Self, cx: &mut Context<Self>| {
                // The task is this one, and to drop it here would end it.
                if let Roll::Rests(_, Some(rest)) = std::mem::replace(&mut hint.roll, Roll::Goes(Instant::now())) {
                    rest.detach();
                }
                let round = f64::from(round);
                hint.owes.push((ROLL, round, (round / f64::from(SPEED) * 1000.) as u32, Curve::Linear));
                cx.notify();
            };
            hint.update(cx, go).ok();
        }));
    }

    /// It has gone round once.
    fn arrived(&mut self, cx: &mut Context<Self>) {
        if matches!(self.roll, Roll::Goes(_)) {
            self.stop(px(0.));
            self.roll(cx);
            cx.notify();
        }
    }

    /// The pieces, which count from the middle of the notch at the lower edge of the bar.
    fn pieces(&self, style: &Style) -> Vec<Part> {
        let Shape { pill, title, round } = self.shape;
        let grid = style.shell.look.grid;
        let corner = point(grid.round(-pill.width / 2.), style.em(BELOW));
        let slide = |rect: Bounds<Pixels>, stop: Stop| {
            let there = Bounds { origin: corner + rect.origin, size: rect.size };
            let up = if self.slides { style.em(SLIDE) } else { px(0.) };
            let away = Bounds { origin: there.origin - point(px(0.), up), size: rect.size };
            vec![(0, Stop { rect: away, opacity: 0., ..stop }), (1, Stop { rect: there, ..stop })]
        };
        let part = |track, size, stops| Part {
            attach: Attach::NotchBottom,
            track,
            ..Part::new(Kind::Picture, Driver::Track, size, stops)
        };
        let whole = Bounds { origin: point(px(0.), px(0.)), size: pill };
        let mut pieces = vec![part(SLIDES, pill, slide(whole, Stop::picture(whole)))];
        if let Some(round) = round {
            let (high, fade) = (pill.height, style.em(FADE));
            let piece = match self.roll {
                Roll::Rests(at, _) => {
                    let fades = [at.min(fade), fade];
                    let stop = Stop { source: point(at, high), fades, ..Stop::picture(title) };
                    part(SLIDES, title.size, slide(title, stop))
                }
                Roll::Goes(_) => {
                    let there = Bounds { origin: corner + title.origin, size: title.size };
                    part(ROLL, title.size, rolling(there, round, high, fade))
                }
            };
            pieces.push(piece);
        }
        pieces
    }

    /// Has the compositor show the picture in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, pieces: Vec<Part>) {
        let Some(surface) = &self.surface else { return };
        let role = surface.role();
        if self.parts != pieces {
            parts::set(role, &pieces);
            self.parts = pieces;
        }
        for (track, to, time, curve) in self.owes.drain(..) {
            role.set_track(track, to, time, curve);
        }
    }
}

impl Render for Hint {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let Shape { pill, title, round } = self.shape;
        let (hint, pieces) = (cx.entity(), self.pieces(&style));
        let label = style.label(Type::Body).absolute().top_0().left_0().w(pill.width).h(pill.height);
        let label = label.flex().items_center().justify_center();
        div()
            .relative()
            .size_full()
            .child(label.children(round.is_none().then(|| self.title.clone())))
            .children(round.map(|round| {
                let wide = [round, title.size.width];
                strip(&self.title, wide, pill.height, Type::Body, &style).top(pill.height).text_color(white())
            }))
            .child(
                canvas(|_, _, _| {}, move |_, (), _, cx| hint.update(cx, |hint, _| hint.cut(pieces)))
                    .absolute()
                    .size_0(),
            )
    }
}
