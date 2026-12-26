//! What stands in the bar: the cover, the title and the bars of the sound, on a surface of their own, so that what moves
//! there does not have the bar drawn again. The button under it is the bar's.

use std::time::Duration;

use dwerg_protocol::client::dwerg_surface_v1::Curve;
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Div, Entity, Hsla, IntoElement, ParentElement, Pixels, Render,
        SharedString, Size, Styled, Task, Window, canvas, div, point, px, size, white,
    },
    style::{Style, Type},
};

use super::{Frames, NowPlaying, Seat, framed, is_dark, tinted};
use crate::{
    look::Look,
    model::{Desktop, Overview},
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};

// Lengths of the extension at a font of 11 pt.
const COVER: f32 = 20.;
const GAP: f32 = 8.;
/// The widest title.
const TITLE: f32 = 168.;
const BARS: (f32, f32) = (22., 18.);
/// Between the middles of two bars, each as wide as a dot.
const STEP: f32 = 4.;
const DOT: f32 = 2.;
/// Between the end of a title that goes round and its start.
const BETWEEN: f32 = 36.67;
const FADE: f32 = 24.;

/// How long a title rests before each round, and how fast it goes then, in pixels a second.
const RESTS: Duration = Duration::from_millis(2000);
const SPEED: f32 = 30.;
/// The longest strip of a title that a display has to hold. What is longer goes round without its end.
const LONGEST: Pixels = px(4000.);

/// Where everything is, from where the line begins.
#[derive(Clone, Copy)]
struct Shape {
    /// The surface, which does not change with the title. The row stands at the end of it.
    whole: Size<Pixels>,
    /// How wide the row is, and the title in it.
    row: Pixels,
    title: Pixels,
    /// How far a title that is too long goes until it is back at its start.
    round: Option<Pixels>,
    rtl: bool,
}

impl Shape {
    fn new(title: &str, style: &Style, window: &Window) -> Self {
        let text = style.text_width(&SharedString::from(title.to_owned()), Type::Title, window).ceil();
        let [cover, gap, most, bars] = [COVER, GAP, TITLE, BARS.0].map(|length| style.em(length));
        let around = cover + gap * 2. + bars;
        let round = (text > most).then(|| (text + style.em(BETWEEN)).ceil().min(LONGEST));
        let title = text.min(most);
        Self { whole: size(around + most, style.bar_height()), row: around + title, title, round, rtl: style.is_rtl() }
    }

    /// Something of the row, by where it begins there.
    fn at(&self, from: Pixels, wide: Pixels) -> Pixels {
        if self.rtl { self.row - from - wide } else { self.whole.width - self.row + from }
    }

    fn title(&self, style: &Style) -> Bounds<Pixels> {
        let left = self.at(style.em(COVER) + style.em(GAP), self.title);
        Bounds { origin: point(left, px(0.)), size: size(self.title, self.whole.height) }
    }
}

/// How much room it needs in the bar.
pub(crate) fn width(title: &str, style: &Style, window: &Window) -> Pixels {
    Shape::new(title, style, window).row
}

/// What of the players there is to see here.
#[derive(Clone, Default, PartialEq)]
struct Seen {
    title: SharedString,
    is_playing: bool,
    /// By a window, by the lock, or as its display is off.
    is_covered: bool,
    /// Whether the overview is open or opens, which counts where that has another ink.
    overview: bool,
    /// The number of the cover.
    cover: usize,
}

/// What a title that is too long does.
enum Roll {
    /// It is at its start, and goes when the task ends.
    Rests(Option<Task<()>>),
    Goes,
}

/// The surface on one display.
pub(super) struct Row {
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    display: DisplayId,
    surface: Option<Surface>,
    seen: Seen,
    seat: Bounds<Pixels>,
    parts: Vec<Part>,
    /// See [`Shape::round`].
    round: Option<Pixels>,
    roll: Roll,
    /// Where the next frame has to send the title, and in how many milliseconds.
    owes: Option<(f64, u32)>,
}

/// Makes the one of a display, where the bar has room for it.
pub(super) fn open(
    display: DisplayId,
    seat: Seat,
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    cx: &mut App,
) -> anyhow::Result<Entity<Row>> {
    let row = cx.new(|_| Row {
        playing: playing.clone(),
        desktop: desktop.clone(),
        display,
        surface: None,
        seen: Seen::default(),
        seat: Bounds::default(),
        parts: Vec::new(),
        round: None,
        roll: Roll::Rests(None),
        owes: None,
    });
    let first = size(px(1.), Look::of(cx).desktop.bar_height());
    let options = SurfaceOptions { role: Role::BarItem, name: super::NAME.into(), display: Some(display), size: first };
    let heard = row.downgrade();
    let listener = move |event, cx: &mut App| {
        if event == SurfaceEvent::Arrived(0) {
            heard.update(cx, Row::arrived).ok();
        }
    };
    let view = row.clone();
    let surface = open_surface(cx, options, listener, move |window, cx| {
        // The button of the bar has the pointer.
        window.set_input_region(Some(&[]));
        view.update(cx, |_, cx| {
            cx.observe_in(&playing, window, |row, _, window, cx| row.follow(window, cx)).detach();
            cx.observe_in(&desktop, window, |row, _, window, cx| row.follow(window, cx)).detach();
            cx.observe_global_in::<Look>(window, |row, window, cx| row.follow(window, cx)).detach();
            cx.observe_window_visibility(window, |row, _, window, cx| row.follow(window, cx)).detach();
        });
        view
    })?;
    // Without a place it would be shown at the corner of the display.
    surface.set_anchor(&seat.bar, seat.rect);
    let window = surface.window();
    row.update(cx, |row, _| row.surface = Some(surface));
    window.update(cx, |_, window, cx| row.update(cx, |row, cx| row.follow(window, cx)))?;
    Ok(row)
}

impl Row {
    /// Shows what there is now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desktop = self.desktop.read(cx);
        let is_covered = !window.visibility().is_visible() || desktop.is_covered(self.display, cx);
        let overview = desktop.overview != Overview::Closed;
        let playing = self.playing.read(cx);
        let seat = playing.seats.get(&self.display).cloned();
        let seen = match playing.current().filter(|_| seat.is_some()) {
            Some(player) => Seen {
                title: if self.seen.title == player.title() {
                    self.seen.title.clone()
                } else {
                    player.title().to_owned().into()
                },
                is_playing: player.is_playing(),
                is_covered,
                overview,
                cover: playing.covers,
            },
            None => Seen { is_covered, overview, ..Seen::default() },
        };
        let style = Look::of(cx).desktop.on(window);
        let shape = Shape::new(&seen.title, &style, window);
        if let (Some(seat), Some(surface)) = (seat, &self.surface) {
            // It stands at the end of its room, so that a title as long as another does not move it.
            let left = if shape.rtl { seat.rect.left() } else { seat.rect.right() - shape.whole.width };
            let place = Bounds { origin: point(left, px(0.)), size: shape.whole };
            if self.seat != place {
                surface.set_anchor(&seat.bar, place);
                self.seat = place;
            }
        }
        let picture = picture(&shape, two_inks(cx), &style);
        if window.viewport_size() != picture {
            window.resize(picture);
        }
        let is_other = seen.title != self.seen.title || shape.round != self.round;
        self.round = shape.round;
        if seen != self.seen {
            self.seen = seen;
            cx.notify();
        }
        if is_other || !self.can_move(cx) {
            self.stop(cx);
        }
        self.roll(cx);
    }

    /// Whether anything of it may move.
    fn can_move(&self, cx: &App) -> bool {
        !self.seen.is_covered && Look::of(cx).desktop.time().is_some()
    }

    /// Goes back to the start at once.
    fn stop(&mut self, cx: &mut Context<Self>) {
        if matches!(self.roll, Roll::Goes) {
            self.owes = Some((0., 0));
            cx.notify();
        }
        self.roll = Roll::Rests(None);
    }

    /// Begins a round after a rest while something plays. One that goes already goes on to its end.
    fn roll(&mut self, cx: &mut Context<Self>) {
        let Roll::Rests(rest) = &self.roll else { return };
        let Some(round) = self.round.filter(|_| self.seen.is_playing && self.can_move(cx)) else {
            self.roll = Roll::Rests(None);
            return;
        };
        if rest.is_some() {
            return;
        }
        self.roll = Roll::Rests(Some(cx.spawn(async move |row, cx| {
            cx.background_executor().timer(RESTS).await;
            let go = |row: &mut Self, cx: &mut Context<Self>| {
                // The task is this one, and to drop it here would end it.
                if let Roll::Rests(Some(rest)) = std::mem::replace(&mut row.roll, Roll::Goes) {
                    rest.detach();
                }
                let round = f64::from(round);
                row.owes = Some((round, (round / f64::from(SPEED) * 1000.) as u32));
                cx.notify();
            };
            row.update(cx, go).ok();
        })));
    }

    /// It has gone round once.
    fn arrived(&mut self, cx: &mut Context<Self>) {
        if matches!(self.roll, Roll::Goes) {
            self.stop(cx);
            self.roll(cx);
        }
    }

    /// Has the compositor show the picture in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, pieces: Vec<Part>) {
        let Some(surface) = &self.surface else { return };
        let role = surface.role();
        if self.parts != pieces {
            parts::set(role, &pieces);
            self.parts = pieces;
        }
        if let Some((to, time)) = self.owes.take() {
            role.set_track(0, to, time, Curve::Linear);
        }
    }

    /// The row in one ink, without a title that goes round.
    fn row(&self, shape: &Shape, ink: Hsla, style: &Style, window: &Window, cx: &mut App) -> Div {
        let grid = style.shell.look.grid;
        let [side, gap] = [COVER, GAP].map(|length| style.em(length));
        let at = |from, wide: Pixels, high: Pixels| {
            let top = grid.round((shape.whole.height - high) / 2.);
            div().absolute().left(shape.at(from, wide)).top(top).w(wide).h(high)
        };
        let scale = window.scale_factor();
        let (picture, accent) = self.playing.update(cx, |playing, _| (playing.picture(side, scale), playing.accent()));
        let frames = Frames { side, radius: style.em(4.), note: style.em(13.), behind: white().opacity(0.1), ink };
        let title = (shape.round.is_none()).then(|| {
            let title = shape.title(style);
            let line = div().absolute().left(title.left()).top_0().w(title.size.width).h_full().flex().items_center();
            style.text(line, Type::Title).text_color(ink).whitespace_nowrap().child(self.seen.title.clone())
        });
        let (wide, high) = (style.em(BARS.0), style.em(BARS.1));
        let share = if is_dark(ink) { 0.27 } else { 1. };
        let color = accent.map_or(ink, |accent| tinted(Some(accent), ink, share));
        let dot = style.em(DOT);
        let dots = (0..6).map(|bar| {
            div().absolute().left(style.em(STEP) * bar as f32).top((high - dot) / 2.).size(dot).rounded_full().bg(color)
        });
        div()
            .absolute()
            .left_0()
            .w(shape.whole.width)
            .h(shape.whole.height)
            .child(at(px(0.), side, side).child(framed(picture, frames, style)))
            .children(title)
            .child(at(side + gap * 2. + shape.title, wide, high).children(dots))
    }

    /// A title twice, one after the other, so that its end is followed by its start.
    fn strip(&self, round: Pixels, ink: Hsla, style: &Style) -> Div {
        let one = |left: Pixels, wide: Pixels| {
            let line = div().absolute().left(left).top_0().w(wide).h_full().flex().items_center().overflow_hidden();
            line.child(div().flex_none().child(self.seen.title.clone()))
        };
        let long = style.em(TITLE);
        style
            .text(div().absolute().left_0().w(round + long).h(style.bar_height()), Type::Title)
            .text_color(ink)
            .whitespace_nowrap()
            .child(one(px(0.), round - style.em(BETWEEN)))
            .child(one(round, long))
    }
}

/// Whether text has another colour in the overview than over the desktop.
fn two_inks(cx: &App) -> bool {
    let look = Look::of(cx);
    look.desktop.bar.ink != look.overview.bar.ink
}

/// The size of the picture: the row, and under it the row in the other ink or the strip of a title that goes round.
fn picture(shape: &Shape, two_inks: bool, style: &Style) -> Size<Pixels> {
    match shape.round {
        Some(round) => size(shape.whole.width.max(round + style.em(TITLE)), shape.whole.height * 2.),
        None => size(shape.whole.width, shape.whole.height * if two_inks { 2. } else { 1. }),
    }
}

/// What the compositor puts together from the picture. Nothing when it is to be shown as it is.
fn pieces(shape: &Shape, two_inks: bool, style: &Style) -> Vec<Part> {
    let whole = Bounds { origin: point(px(0.), px(0.)), size: shape.whole };
    let under = |source: Pixels| point(source, shape.whole.height);
    let frame = Part::new(Kind::Frame, Driver::Overview, Size::default(), vec![(0, Stop::picture(whole))]);
    match shape.round {
        Some(round) => {
            let (title, fade) = (shape.title(style), style.em(FADE));
            let stop = |at: Pixels, start: Pixels| {
                let stop = Stop { source: under(at), fades: [start, fade], ..Stop::picture(title) };
                (f32::from(at) as u32, stop)
            };
            let stops = vec![stop(px(0.), px(0.)), stop(fade, fade), stop(round - fade, fade), stop(round, px(0.))];
            let row = Part::new(Kind::Picture, Driver::Overview, whole.size, vec![(0, Stop::picture(whole))]);
            vec![frame, row, Part::new(Kind::Picture, Driver::Track, title.size, stops)]
        }
        None if two_inks => {
            let above = Stop::picture(whole);
            let below = Stop { source: under(px(0.)), ..above };
            let row =
                |closed, open| Part::new(Kind::Picture, Driver::Overview, whole.size, vec![(0, closed), (1, open)]);
            vec![frame, row(below.faint(0.), below), row(above, above.faint(0.))]
        }
        None => Vec::new(),
    }
}

impl Render for Row {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let style = look.desktop.on(window);
        let inks = [look.desktop.bar.ink, look.overview.bar.ink];
        let two = two_inks(cx);
        let shape = Shape::new(&self.seen.title, &style, window);
        let high = shape.whole.height;
        let all = div().relative().size_full();
        if self.seen.title.is_empty() {
            return all;
        }
        let all = match shape.round {
            Some(round) => {
                // The strip has the room of the second ink.
                let ink = inks[usize::from(self.seen.overview)];
                all.child(self.row(&shape, ink, &style, window, cx)).child(self.strip(round, ink, &style).top(high))
            }
            None => {
                let [first, second] = inks;
                all.child(self.row(&shape, first, &style, window, cx))
                    .children(two.then(|| self.row(&shape, second, &style, window, cx).top(high)))
            }
        };
        let (row, pieces) = (cx.entity(), pieces(&shape, two, &style));
        all.child(
            canvas(|_, _, _| {}, move |_, (), _, cx| row.update(cx, |row, _| row.cut(pieces))).absolute().size_0(),
        )
    }
}
