//! What of the item in the bar changes many times a second: the cover, which can move, and the bars of the sound. Each is a
//! surface as large as itself on every display, so that nothing else is drawn again with it.

use dwerg_services::media::spectrum::Heights;
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Div, Entity, Hsla, IntoElement, ParentElement, Pixels, Render,
        Size, Styled, Window, WindowVisibility, canvas, div, fill, point, px, size, white,
    },
    style::Style,
};

use super::{Frames, NowPlaying, Seat, cover, framed, is_dark, moving::Moving, spectrum::Spectrum, tinted};
use crate::{
    look::Look,
    parts::{self, Part},
    surface::{Role, Surface, SurfaceOptions, open_surface},
};

// Lengths of the extension at a font of 11 pt.
/// The side of the cover.
pub(super) const COVER: f32 = 20.;
/// The room of the bars.
pub(super) const BARS: (f32, f32) = (22., 18.);
/// Between the middles of two bars, and how thick one is.
const APART: f32 = 4.;
const THICK: f32 = 2.;

/// Which of the two.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    /// At the start of the item.
    Cover,
    /// At its end.
    Bars,
}

/// Whose state it shows.
#[derive(Clone)]
pub(super) struct Sources {
    pub playing: Entity<NowPlaying>,
    pub moving: Entity<Moving>,
    pub spectrum: Entity<Spectrum>,
}

/// What is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Seen {
    Nothing,
    /// The number of the cover, and of its picture when it moves.
    Cover(usize, Option<usize>),
    /// The heights, and the colour of the cover.
    Bars(Heights, Option<Hsla>),
}

/// The surface on one display.
pub(super) struct Piece {
    kind: Kind,
    of: Sources,
    display: DisplayId,
    surface: Option<Surface>,
    seen: Seen,
    seat: Bounds<Pixels>,
    parts: Vec<Part>,
}

/// Makes the one of a display, where the bar has room for it.
pub(super) fn open(
    kind: Kind,
    display: DisplayId,
    seat: &Seat,
    of: Sources,
    cx: &mut App,
) -> anyhow::Result<Entity<Piece>> {
    let piece = cx.new(|_| Piece {
        kind,
        of: of.clone(),
        display,
        surface: None,
        seen: Seen::Nothing,
        seat: Bounds::default(),
        parts: Vec::new(),
    });
    let name = match kind {
        Kind::Cover => "now-playing-cover",
        Kind::Bars => "now-playing-spectrum",
    };
    let options =
        SurfaceOptions { role: Role::BarItem, name: name.into(), display: Some(display), size: size(px(1.), px(1.)) };
    let view = piece.clone();
    let surface = open_surface(
        cx,
        options,
        |_, _| {},
        move |window, cx| {
            // The button of the bar has the pointer.
            window.set_input_region(Some(&[]));
            view.update(cx, |_, cx| {
                cx.observe_in(&of.playing, window, |piece, _, window, cx| piece.follow(window, cx)).detach();
                match kind {
                    Kind::Cover => cx.observe_in(&of.moving, window, |piece, _, window, cx| piece.follow(window, cx)),
                    Kind::Bars => cx.observe_in(&of.spectrum, window, |piece, _, window, cx| piece.follow(window, cx)),
                }
                .detach();
                cx.observe_global_in::<Look>(window, |piece, window, cx| piece.follow(window, cx)).detach();
                cx.observe_window_visibility(window, |piece, _, window, cx| piece.see(window, cx)).detach();
                // A configure takes back what was asked for before it.
                cx.observe_window_bounds(window, |piece, window, cx| piece.follow(window, cx)).detach();
            });
            view
        },
    )?;
    // Without a place it would be shown at the corner of the display.
    surface.set_anchor(&seat.bar, seat.rect);
    let window = surface.window();
    piece.update(cx, |piece, _| piece.surface = Some(surface));
    window.update(cx, |_, window, cx| {
        piece.update(cx, |piece, cx| {
            piece.follow(window, cx);
            piece.see(window, cx);
        });
    })?;
    Ok(piece)
}

impl Piece {
    /// Where the bars can be seen, all that moves may move.
    fn see(&self, window: &Window, cx: &mut Context<Self>) {
        if self.kind == Kind::Bars {
            let is_seen = window.visibility() == WindowVisibility::Visible;
            tracing::trace!("SEE {is_seen}");
            self.of.spectrum.update(cx, |spectrum, cx| spectrum.see(self.display, is_seen, cx));
        }
    }

    fn room(&self, style: &Style) -> Size<Pixels> {
        let (wide, high) = match self.kind {
            Kind::Cover => (COVER, COVER),
            Kind::Bars => BARS,
        };
        size(style.em(wide), style.em(high))
    }

    /// Shows what there is now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let style = Look::of(cx).desktop.on(window);
        let playing = self.of.playing.read(cx);
        let seat = playing.seats.get(&self.display).filter(|_| playing.current().is_some()).cloned();
        let seen = match self.kind {
            _ if seat.is_none() => Seen::Nothing,
            Kind::Cover => Seen::Cover(playing.covers, self.of.moving.read(cx).number()),
            Kind::Bars => Seen::Bars(self.of.spectrum.read(cx).bars, playing.accent()),
        };
        let room = self.room(&style);
        if let (Some(seat), Some(surface)) = (seat, &self.surface) {
            let left = if style.is_rtl() == (self.kind == Kind::Cover) {
                seat.rect.right() - room.width
            } else {
                seat.rect.left()
            };
            let top = style.shell.look.grid.round((style.bar_height() - room.height) / 2.);
            let place = Bounds { origin: point(left, top), size: room };
            if self.seat != place {
                surface.set_anchor(&seat.bar, place);
                self.seat = place;
            }
        }
        let picture = parts::in_inks(room, cx);
        tracing::trace!("FOLLOW bars={} has {:?} wants {picture:?}", self.kind == Kind::Bars, window.viewport_size());
        if window.viewport_size() != picture {
            window.resize(picture);
        }
        if self.seen != seen {
            self.seen = seen;
            cx.notify();
        }
    }

    /// It in one ink.
    fn content(&self, ink: Hsla, style: &Style, window: &Window, cx: &mut App) -> Option<Div> {
        let at = div().absolute().left_0();
        match self.seen {
            Seen::Nothing => None,
            Seen::Cover(..) => {
                let side = style.em(COVER);
                let picture = cover(&self.of.playing, &self.of.moving, side, window.scale_factor(), cx);
                let (radius, note) = (style.em(4.), style.em(13.));
                Some(at.child(framed(picture, Frames { side, radius, note, behind: white().opacity(0.1), ink }, style)))
            }
            Seen::Bars(heights, accent) => {
                let color = tinted(accent, ink, if is_dark(ink) { 0.27 } else { 1. });
                Some(at.child(bars(heights, color, style)))
            }
        }
    }
}

fn bars(heights: Heights, color: Hsla, style: &Style) -> Div {
    let [apart, thick, wide, high] = [APART, THICK, BARS.0, BARS.1].map(|length| style.em(length));
    let bars = canvas(
        |_, _, _| {},
        move |room, (), window, _| {
            for (bar, height) in heights.into_iter().enumerate() {
                let long = thick + (high - thick) * height;
                let from = room.origin + point(apart * bar as f32, (high - long) / 2.);
                let bar = Bounds { origin: from, size: size(thick, long) };
                window.paint_quad(fill(bar, color).corner_radii(thick / 2.));
            }
        },
    );
    div().w(wide).h(high).child(bars.size_full())
}

impl Render for Piece {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        tracing::trace!("DRAW bars={} at {:?}", self.kind == Kind::Bars, window.viewport_size());
        let look = Look::of(cx);
        let style = look.desktop.on(window);
        let inks = [look.desktop.bar.ink, look.overview.bar.ink];
        let room = self.room(&style);
        let pieces = parts::inks(room, cx);
        let all = div().relative().size_full();
        let Some(first) = self.content(inks[0], &style, window, cx) else { return all };
        let second = if pieces.is_empty() { None } else { self.content(inks[1], &style, window, cx) };
        let piece = cx.entity();
        all.child(first.top_0()).children(second.map(|second| second.top(room.height))).child(
            canvas(
                |_, _, _| {},
                move |_, (), _, cx| {
                    piece.update(cx, |piece, _| {
                        if let Some(surface) = piece.surface.as_ref().filter(|_| piece.parts != pieces) {
                            parts::set(surface.role(), &pieces);
                            piece.parts = pieces;
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }
}
