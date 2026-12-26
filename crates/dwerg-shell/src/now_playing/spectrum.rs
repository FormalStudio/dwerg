//! The six bars that move with what plays: how high they are, for every display, and the surface of each display for them.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use dwerg_services::media::{
    capture::{Capture, Source},
    spectrum::{BANDS, Heights, step},
};
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Div, Entity, EventEmitter, Hsla, IntoElement, ParentElement,
        Pixels, Render, Styled, Task, Window, WindowVisibility, canvas, div, fill, point, px, size,
    },
    style::Style,
};

use super::{NowPlaying, Seat, is_dark, tinted};
use crate::{
    look::Look,
    model::Desktop,
    parts::{self, Part},
    sound::Sound,
    surface::{Role, Surface, SurfaceOptions, open_surface},
};

/// The room of them, at a font of 11 pt.
pub(super) const ROOM: (f32, f32) = (22., 18.);
/// Between the middles of two, and how thick one is.
const APART: f32 = 4.;
const THICK: f32 = 2.;

pub(super) const STEP: Duration = Duration::from_millis(33);
/// How long a player may play before its stream is there. Then all that is heard counts.
const OPENS: Duration = Duration::from_secs(2);
/// After something could not be listened to.
const AGAIN: Duration = Duration::from_secs(1);

/// What a step tells to those that have something to do as well, so that they do not wake up by themselves.
pub(super) enum Beat {
    Step,
    /// The steps have ended.
    Rest,
}

/// How high the bars are.
pub(super) struct Spectrum {
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    sound: Entity<Sound>,
    bars: Heights,
    /// Where somebody can see them.
    seen: HashSet<DisplayId>,
    /// Whether something plays that they are to move with.
    listens: bool,
    /// What the player plays into, and since when there is nothing.
    stream: Option<Source>,
    lost: Option<Instant>,
    capture: Option<(Source, Capture)>,
    /// When it may be tried again.
    waits: Option<Instant>,
    steps: Option<Task<()>>,
}

impl EventEmitter<Beat> for Spectrum {}

impl Spectrum {
    pub fn new(
        playing: Entity<NowPlaying>,
        desktop: Entity<Desktop>,
        sound: Entity<Sound>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playing, |spectrum, _, cx| spectrum.follow(cx)).detach();
        cx.observe(&desktop, |spectrum, _, cx| spectrum.follow(cx)).detach();
        cx.observe(&sound, |spectrum, _, cx| spectrum.follow(cx)).detach();
        cx.observe_global::<Look>(|spectrum, cx| spectrum.follow(cx)).detach();
        Self {
            playing,
            desktop,
            sound,
            bars: [0.; BANDS],
            seen: HashSet::new(),
            listens: false,
            stream: None,
            lost: None,
            capture: None,
            waits: None,
            steps: None,
        }
    }

    /// Whether [`Beat::Step`] comes.
    pub fn is_stepping(&self) -> bool {
        self.steps.is_some()
    }

    fn see(&mut self, display: DisplayId, is_seen: bool, cx: &mut Context<Self>) {
        if is_seen {
            self.seen.insert(display)
        } else {
            self.seen.remove(&display)
        };
        self.follow(cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let playing = self.playing.read(cx);
        let desktop = self.desktop.read(cx);
        let can_move = Look::of(cx).desktop.time().is_some()
            && self.seen.iter().any(|display| playing.seats.contains_key(display) && !desktop.is_covered(*display, cx));
        let player = playing.current().filter(|player| can_move && player.is_playing());
        if let Some(bars) = playing.bars {
            let bars = player.map_or([0.; BANDS], |_| bars);
            return self.show(bars, cx);
        }
        self.listens = player.is_some();
        if let Some(player) = player {
            let before = self.capture.as_ref().map(|(source, _)| source);
            self.stream = Source::of(player, self.sound.read(cx).known(), before);
            self.listen();
        } else {
            (self.stream, self.lost, self.capture, self.waits) = (None, None, None, None);
        }
        if self.listens || can_move && self.bars != [0.; BANDS] {
            self.go(cx);
        } else {
            self.rest(cx);
        }
    }

    /// Takes steps until nothing plays and the bars are down.
    fn go(&mut self, cx: &mut Context<Self>) {
        if self.steps.is_some() {
            return;
        }
        self.steps = Some(cx.spawn(async move |spectrum, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor().timer(STEP).await;
                let now = Instant::now();
                let since = now.duration_since(std::mem::replace(&mut last, now));
                if spectrum.update(cx, |spectrum, cx| spectrum.step(since, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn step(&mut self, since: Duration, cx: &mut Context<Self>) {
        if self.listens {
            self.listen();
        }
        let heard = self.capture.as_ref().and_then(|(_, capture)| capture.heard()).unwrap_or_default();
        if step(&mut self.bars, &heard, since) {
            cx.notify();
        } else if !self.listens {
            return self.rest(cx);
        }
        cx.emit(Beat::Step);
    }

    /// Has them all down, without another step.
    fn rest(&mut self, cx: &mut Context<Self>) {
        self.show([0.; BANDS], cx);
        if self.steps.take().is_some() {
            cx.emit(Beat::Rest);
        }
    }

    /// Listens to the player's stream, or to all there is when it has none.
    fn listen(&mut self) {
        let now = Instant::now();
        let source = match &self.stream {
            Some(stream) => {
                self.lost = None;
                Some(stream.clone())
            }
            None if now.duration_since(*self.lost.get_or_insert(now)) >= OPENS => Some(Source::Everything),
            None => None,
        };
        if self.capture.as_ref().is_some_and(|(_, capture)| capture.heard().is_none()) {
            (self.capture, self.waits) = (None, Some(now + AGAIN));
        }
        if self.capture.as_ref().map(|(source, _)| source) == source.as_ref() {
            return;
        }
        self.capture = None;
        if self.waits.is_some_and(|until| now < until) {
            return;
        }
        self.waits = None;
        let Some(source) = source else { return };
        match Capture::start(&source) {
            Ok(capture) => self.capture = Some((source, capture)),
            Err(error) => {
                tracing::warn!("the bars of what plays do not move: {error}");
                self.waits = Some(now + AGAIN);
            }
        }
    }

    fn show(&mut self, bars: Heights, cx: &mut Context<Self>) {
        if self.bars != bars {
            self.bars = bars;
            cx.notify();
        }
    }
}

/// The surface on one display.
pub(super) struct Bars {
    playing: Entity<NowPlaying>,
    spectrum: Entity<Spectrum>,
    display: DisplayId,
    surface: Option<Surface>,
    /// What is drawn: the heights, the colour of the cover, and whether there is anything.
    seen: (Heights, Option<Hsla>, bool),
    seat: Bounds<Pixels>,
    parts: Vec<Part>,
}

/// Makes the one of a display, where the bar has room for it.
pub(super) fn open(
    display: DisplayId,
    seat: Seat,
    playing: Entity<NowPlaying>,
    spectrum: Entity<Spectrum>,
    cx: &mut App,
) -> anyhow::Result<Entity<Bars>> {
    let bars = cx.new(|_| Bars {
        playing: playing.clone(),
        spectrum: spectrum.clone(),
        display,
        surface: None,
        seen: ([0.; BANDS], None, false),
        seat: Bounds::default(),
        parts: Vec::new(),
    });
    let options = SurfaceOptions {
        role: Role::BarItem,
        name: "now-playing-spectrum".into(),
        display: Some(display),
        size: size(px(1.), px(1.)),
    };
    let view = bars.clone();
    let surface = open_surface(
        cx,
        options,
        |_, _| {},
        move |window, cx| {
            // The button of the bar has the pointer.
            window.set_input_region(Some(&[]));
            view.update(cx, |_, cx| {
                cx.observe_in(&playing, window, |bars, _, window, cx| bars.follow(window, cx)).detach();
                cx.observe_in(&spectrum, window, |bars, _, window, cx| bars.follow(window, cx)).detach();
                cx.observe_global_in::<Look>(window, |bars, window, cx| bars.follow(window, cx)).detach();
                cx.observe_window_visibility(window, |bars, _, window, cx| bars.see(window, cx)).detach();
                // A configure takes back what was asked for before it.
                cx.observe_window_bounds(window, |bars, window, cx| bars.follow(window, cx)).detach();
            });
            view
        },
    )?;
    // Without a place it would be shown at the corner of the display.
    surface.set_anchor(&seat.bar, seat.rect);
    let window = surface.window();
    bars.update(cx, |bars, _| bars.surface = Some(surface));
    window.update(cx, |_, window, cx| {
        bars.update(cx, |bars, cx| {
            bars.follow(window, cx);
            bars.see(window, cx);
        });
    })?;
    Ok(bars)
}

impl Bars {
    fn see(&self, window: &Window, cx: &mut Context<Self>) {
        let is_seen = window.visibility() == WindowVisibility::Visible;
        self.spectrum.update(cx, |spectrum, cx| spectrum.see(self.display, is_seen, cx));
    }

    /// Shows what there is now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let style = Look::of(cx).desktop.on(window);
        let playing = self.playing.read(cx);
        let seat = playing.seats.get(&self.display).filter(|_| playing.current().is_some()).cloned();
        let seen = (self.spectrum.read(cx).bars, playing.accent(), seat.is_some());
        let room = size(style.em(ROOM.0), style.em(ROOM.1));
        if let (Some(seat), Some(surface)) = (seat, &self.surface) {
            // At the end of the item, whatever its title is.
            let left = if style.is_rtl() { seat.rect.left() } else { seat.rect.right() - room.width };
            let top = style.shell.look.grid.round((style.bar_height() - room.height) / 2.);
            let place = Bounds { origin: point(left, top), size: room };
            if self.seat != place {
                surface.set_anchor(&seat.bar, place);
                self.seat = place;
            }
        }
        let picture = parts::in_inks(room, cx);
        if window.viewport_size() != picture {
            window.resize(picture);
        }
        if self.seen != seen {
            self.seen = seen;
            cx.notify();
        }
    }

    fn row(&self, ink: Hsla, style: &Style) -> Div {
        let (heights, accent, _) = self.seen;
        let color = accent.map_or(ink, |accent| tinted(Some(accent), ink, if is_dark(ink) { 0.27 } else { 1. }));
        let [apart, thick, wide, high] = [APART, THICK, ROOM.0, ROOM.1].map(|length| style.em(length));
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
        div().absolute().left_0().w(wide).h(high).child(bars.size_full())
    }
}

impl Render for Bars {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let style = look.desktop.on(window);
        let inks = [look.desktop.bar.ink, look.overview.bar.ink];
        let all = div().relative().size_full();
        if !self.seen.2 {
            return all;
        }
        let room = size(style.em(ROOM.0), style.em(ROOM.1));
        let pieces = parts::inks(room, cx);
        let under = (!pieces.is_empty()).then(|| self.row(inks[1], &style).top(room.height));
        let bars = cx.entity();
        all.child(self.row(inks[0], &style)).children(under).child(
            canvas(
                |_, _, _| {},
                move |_, (), _, cx| {
                    bars.update(cx, |bars, _| {
                        if let Some(surface) = bars.surface.as_ref().filter(|_| bars.parts != pieces) {
                            parts::set(surface.role(), &pieces);
                            bars.parts = pieces;
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }
}
