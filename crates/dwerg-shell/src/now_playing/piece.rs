//! What of the item in the bar changes many times a second: the cover, which can move, and the bars of the sound. Each is a
//! surface as large as itself on every display, so that nothing else is drawn again with it. The bars are parts of theirs
//! and the picture under them stays empty, since a frame of GPUI costs far more than six rectangles.

use std::sync::Arc;

use dwerg_services::media::spectrum::{BANDS, Heights};
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Div, Entity, Hsla, IntoElement, ParentElement, Pixels, Render,
        RenderImage, Size, Styled, Window, WindowVisibility, canvas, div, point, px, size, white,
    },
    style::Style,
};

use super::{Frames, Ground, NowPlaying, Seat, cover, framed, is_dark, moving::Moving, spectrum::Spectrum, tinted};
use crate::{
    look::Look,
    parts::{self, Driver, Kind as Shows, Part, Stop},
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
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
    /// The cover, and for which side and scale it was made.
    picture: Option<Arc<RenderImage>>,
    made_for: (Pixels, f32),
    ground: Ground,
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
        picture: None,
        made_for: (px(0.), 0.),
        ground: seat.ground,
        seat: Bounds::default(),
        parts: Vec::new(),
    });
    let name = match kind {
        Kind::Cover => "now-playing-cover",
        Kind::Bars => "now-playing-spectrum",
    };
    let options =
        SurfaceOptions { role: Role::BarItem, name: name.into(), display: Some(display), size: size(px(1.), px(1.)) };
    let (view, heard) = (piece.clone(), piece.downgrade());
    let surface = open_surface(
        cx,
        options,
        move |event, cx| {
            if let SurfaceEvent::Update(serial) = event {
                heard.update(cx, |piece, cx| piece.answer(serial, cx)).ok();
            }
        },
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
                cx.observe_window_visibility(window, |piece, _, window, cx| {
                    piece.see(window, cx);
                    piece.follow(window, cx);
                })
                .detach();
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
    /// The compositor wants the picture of now.
    fn answer(&mut self, serial: u32, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.clone() else { return };
        if self.kind == Kind::Cover {
            surface.ready(serial);
            return cx.notify();
        }
        let piece = cx.entity();
        cx.defer(move |cx| {
            let answered = surface.window().update(cx, |_, window, cx| {
                piece.update(cx, |piece, cx| {
                    piece.follow(window, cx);
                    surface.ready(serial);
                    surface.show_parts(&piece.parts);
                });
            });
            if let Err(error) = answered {
                tracing::debug!("the bars went with their display: {error}");
            }
        });
    }

    /// Where the bars can be seen, all that moves may move.
    fn see(&self, window: &Window, cx: &mut Context<Self>) {
        if self.kind == Kind::Bars {
            let is_seen = window.visibility() == WindowVisibility::Visible;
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
        let playing = self.of.playing.read(cx);
        let seat = playing.seats.get(&self.display).filter(|_| playing.current().is_some()).cloned();
        let ground = seat.as_ref().map_or(self.ground, |seat| seat.ground);
        let style = ground.style(window, cx);
        // They can move on another display while nobody sees this one.
        let is_seen = window.visibility() == WindowVisibility::Visible;
        let seen = match (self.kind, self.seen) {
            _ if seat.is_none() => Seen::Nothing,
            (Kind::Cover, Seen::Cover(_, last)) if !is_seen => Seen::Cover(playing.covers, last),
            (Kind::Cover, _) => Seen::Cover(playing.covers, self.of.moving.read(cx).number()),
            (Kind::Bars, _) if !is_seen => Seen::Bars([0.; BANDS], playing.accent()),
            (Kind::Bars, _) => Seen::Bars(self.of.spectrum.read(cx).bars, playing.accent()),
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
        let picture = match self.kind {
            Kind::Cover => parts::in_inks(room, &style, cx),
            Kind::Bars => room,
        };
        if let Some(surface) = &self.surface {
            surface.fit(window, picture);
        }
        let is_new = (self.seen, self.ground) != (seen, ground);
        (self.seen, self.ground) = (seen, ground);
        match self.kind {
            Kind::Cover if is_new => {
                self.take_picture(&style, window, cx);
                cx.notify();
            }
            Kind::Cover => {}
            Kind::Bars => self.show_bars(&style, window, cx),
        }
    }

    /// Not while it is drawn, or GPUI would draw it again for each picture of the film, on a display that nobody sees too.
    fn take_picture(&mut self, style: &Style, window: &Window, cx: &mut App) {
        let (side, scale) = (style.em(COVER), window.scale_factor());
        self.picture = cover(&self.of.playing, &self.of.moving, side, scale, cx);
        self.made_for = (side, scale);
    }

    /// From what it has seen: GPUI draws a window again for whatever changes that was read while it was drawn.
    fn show_bars(&mut self, style: &Style, window: &Window, cx: &App) {
        let parts = match self.seen {
            Seen::Bars(heights, accent) => bars(heights, accent, style, window, cx),
            _ => Vec::new(),
        };
        if let Some(surface) = self.surface.as_ref().filter(|_| self.parts != parts) {
            surface.show_parts(&parts);
            self.parts = parts;
        }
    }

    /// It in one ink.
    fn content(&self, ink: Hsla, style: &Style) -> Option<Div> {
        let at = div().absolute().left_0();
        match self.seen {
            Seen::Nothing | Seen::Bars(..) => None,
            Seen::Cover(..) => {
                let side = style.em(COVER);
                let picture = self.picture.clone();
                let (radius, note) = (style.em(4.), style.em(13.));
                Some(at.child(framed(picture, Frames { side, radius, note, behind: white().opacity(0.1), ink }, style)))
            }
        }
    }
}

/// The bars, on whole pixels, so that a step too small to be seen is none.
fn bars(heights: Heights, accent: Option<Hsla>, style: &Style, window: &Window, cx: &App) -> Vec<Part> {
    let [apart, thick, high] = [APART, THICK, BARS.1].map(|length| style.em(length));
    let colors = [style.bar.ink, Look::of(cx).overview.bar.ink]
        .map(|ink| tinted(accent, ink, if is_dark(ink) { 0.27 } else { 1. }));
    let bar = |(bar, height): (usize, f32)| {
        let long = thick + (high - thick) * height;
        let [left, top] = [apart * bar as f32, (high - long) / 2.];
        let [left, top, right, bottom] = [left, top, left + thick, top + long].map(|edge| window.pixel_snap(edge));
        let rect = Bounds::from_corners(point(left, top), point(right, bottom));
        let stop = |color| Stop::solid(rect, thick / 2., color);
        let stops = vec![(0, stop(colors[0])), (1, stop(colors[1]))];
        Part::new(Shows::Solid, Driver::Overview, Size::default(), stops)
    };
    heights.into_iter().enumerate().map(bar).collect()
}

impl Render for Piece {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = self.ground.style(window, cx);
        if self.kind == Kind::Bars {
            // The pixels are others at another scale.
            self.show_bars(&style, window, cx);
            return div();
        }
        if self.made_for != (style.em(COVER), window.scale_factor()) {
            self.take_picture(&style, window, cx);
        }
        let inks = [style.bar.ink, Look::of(cx).overview.bar.ink];
        let room = self.room(&style);
        let pieces = parts::inks(room, &style, cx);
        let all = div().relative().size_full();
        let Some(first) = self.content(inks[0], &style) else { return all };
        let second = if pieces.is_empty() { None } else { self.content(inks[1], &style) };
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
