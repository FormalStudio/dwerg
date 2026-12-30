//! The banner of the notification that is new.
//!
//! Its picture has the card twice, expanded and under that with one line of its text. The compositor takes one to the
//! other, so neither the pointer nor what turns round on the way has to wait for a picture.

use std::time::{Duration, Instant};

use dwerg_protocol::client::dwerg_surface_v1::Curve;
use dwerg_services::notices::Urgency;
use dwerg_settings::{Either, Position};
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Entity, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Render, Role as Name, Size, StatefulInteractiveElement, Styled, Task, Window, canvas,
        div, px, size,
    },
    style::Style,
};
use nd_adwaita::{Fades, shell::BANNER_WIDTH};

use super::{
    Kept, Notifications,
    card::{self, Card, Cards, Hands, Key, On},
};
use crate::{
    focus,
    look::Look,
    panel::Clock,
    parts::{self, Driver, Kind, Part, Stop},
    surface::{
        Role, State, Surface, SurfaceEvent, SurfaceOptions, Waits, open_surface, wayland_flush, when_somebody_is_there,
    },
    words,
};

/// How long it takes to expand.
const EXPANDS: u32 = 200;
/// The number of the surface at which it has expanded.
const WHOLE: u32 = 100;
/// How long it stays after the pointer has left, and after one has left that it came up under.
const LEFT: Duration = Duration::from_millis(200);
const LEFT_FIRST: Duration = Duration::from_millis(600);

/// What the pointer does with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointer {
    /// It is somewhere else.
    Away,
    /// It lay where the banner came up, and has not been away since.
    Rests,
    /// It is on it.
    On,
}

/// The surface of it on the main display.
pub(crate) struct Banner {
    notices: Entity<Notifications>,
    clock: Entity<Clock>,
    surface: Option<Surface>,
    /// What it shows, or has shown last while it closes.
    kept: Option<Kept>,
    is_expanded: bool,
    is_open: bool,
    /// It can still be seen while it closes.
    is_seen: bool,
    /// It has come to rest where it opens.
    rests: bool,
    /// The next frame with the right picture has to open it.
    owes: bool,
    pointer: Pointer,
    has_keyboard: bool,
    /// Nobody can see it behind the lock, so its time begins after that.
    is_locked: bool,
    /// When it has been there for long enough, once somebody was there to see it.
    ends: Option<Instant>,
    waits: Option<Waits>,
    closes: Task<()>,
    hands: Hands<Key>,
    parts: Vec<Part>,
}

/// Where the two cards are in the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    wide: Pixels,
    /// How high it is with all of it.
    whole: Pixels,
    /// How high it is with a line, when that is less.
    line: Option<Pixels>,
}

impl Shape {
    fn new(kept: &Kept, style: &Style, window: &Window) -> Self {
        let wide = style.em(BANNER_WIDTH.into());
        let high = |expanded| card::height(kept, wide, expanded, style, window);
        let has_more = card::has_more(kept, wide, style, window);
        Self { wide, whole: high(true), line: has_more.then(|| high(false)) }
    }

    fn size(self) -> Size<Pixels> {
        size(self.wide, self.whole + self.line.unwrap_or_default())
    }

    fn parts(self, is_low: bool) -> Vec<Part> {
        let room = |top, high| card::room(px(0.), top, self.wide, high);
        let whole = room(px(0.), self.whole);
        let part = |kind, size, [line, whole]: [Stop; 2]| {
            Part::new(kind, Driver::Track, size, vec![(0, line), (WHOLE, whole)])
        };
        let Some(line) = self.line else {
            let stops = [Stop::picture(whole); 2];
            return vec![part(Kind::Frame, whole.size, stops), part(Kind::Picture, whole.size, stops)];
        };
        // At the lower edge it grows upwards.
        let top = if is_low { line - self.whole } else { px(0.) };
        let there = Stop::picture(room(top, self.whole));
        let from = |top_of_picture, high| {
            let of = room(top_of_picture, high);
            [px(0.), top].map(|top| Stop { rect: room(top, high), ..Stop::picture(of) })
        };
        let [near, far] = from(self.whole, line);
        // The banner fades as it comes and goes, and what lies under the one in front would be seen through that.
        let [first, last] = from(px(0.), self.whole);
        let begun = Stop { rect: room(top / WHOLE as f32, self.whole), ..first };
        let stops = vec![(0, first.faint(0.)), (1, begun), (WHOLE, last)];
        vec![
            part(Kind::Frame, whole.size, [Stop::picture(room(px(0.), line)), there]),
            Part::new(Kind::Picture, Driver::Track, whole.size, stops),
            // The one in front has the pointer for as long as anything of it is seen.
            part(Kind::Picture, size(self.wide, line), [near, far.faint(0.)]),
        ]
    }
}

/// Makes it, closed, unless there is something for it to show.
pub(crate) fn open(
    display: DisplayId,
    notices: Entity<Notifications>,
    clock: Entity<Clock>,
    cx: &mut App,
) -> anyhow::Result<Entity<Banner>> {
    let banner = cx.new(|cx| {
        cx.observe(&notices, |banner: &mut Banner, _, cx| banner.follow(cx)).detach();
        cx.observe(&clock, |banner, _, cx| {
            if banner.is_open {
                cx.notify();
            }
        })
        .detach();
        Banner {
            notices: notices.clone(),
            clock,
            surface: None,
            kept: None,
            is_expanded: false,
            is_open: false,
            is_seen: false,
            rests: false,
            owes: false,
            pointer: Pointer::Away,
            has_keyboard: false,
            is_locked: false,
            ends: None,
            waits: None,
            closes: Task::ready(()),
            hands: Hands::default(),
            parts: Vec::new(),
        }
    });
    let options = SurfaceOptions {
        role: Role::Banner,
        name: "banner".into(),
        display: Some(display),
        size: size(BANNER_WIDTH, px(1.)),
    };
    let (view, heard) = (banner.clone(), banner.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |banner, cx| banner.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    banner.update(cx, |banner, _| banner.surface = Some(surface));
    // One on another display was still closing.
    if notices.read(cx).now().is_none() {
        notices.update(cx, Notifications::has_closed);
    }
    banner.update(cx, Banner::follow);
    Ok(banner)
}

impl Banner {
    /// Takes it away.
    pub fn remove(&self, cx: &mut App) {
        let Some(surface) = &self.surface else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the banner went with its display: {error}");
        }
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Settled(State::Open) => self.rests = true,
            SurfaceEvent::Closed(_) => (self.is_open, self.rests) = (false, false),
            SurfaceEvent::Settled(State::Closed) if !self.is_open => {
                self.is_seen = false;
                self.gone(cx);
            }
            _ => {}
        }
    }

    /// Nothing of it can be seen, so the next one can have it.
    fn gone(&mut self, cx: &mut Context<Self>) {
        self.kept = None;
        self.hands.keep(|_| false);
        let notices = self.notices.clone();
        cx.defer(move |cx| notices.update(cx, Notifications::has_closed));
    }

    /// Shows what has the banner now.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let (now, is_locked) = (self.notices.read(cx).now().cloned(), self.notices.read(cx).is_locked);
        let is_told = std::mem::replace(&mut self.is_locked, is_locked) != is_locked;
        match (now, &self.kept) {
            (None, Some(_)) => self.close(cx),
            (None, None) => {}
            // An app has another name.
            (Some(now), Some(kept)) if now == *kept => {
                if is_told {
                    self.count(cx);
                }
                cx.notify();
            }
            (Some(now), kept) => {
                let is_critical = now.notice.urgency == Urgency::Critical;
                let is_another = kept.as_ref().is_none_or(|kept| kept.number != now.number);
                self.is_expanded = is_critical || !is_another && self.is_expanded;
                if is_another {
                    self.pointer = Pointer::Away;
                }
                self.kept = Some(now);
                self.owes = true;
                self.measure(cx);
                self.count(cx);
            }
        }
    }

    /// Lets it stay for its whole time from now on, or from when somebody is there.
    fn count(&mut self, cx: &mut Context<Self>) {
        (self.ends, self.waits, self.closes) = (None, None, Task::ready(()));
        let is_critical = self.kept.as_ref().is_some_and(|kept| kept.notice.urgency == Urgency::Critical);
        let notices = self.notices.read(cx);
        let stays = match notices.wanted().time {
            Either::That(seconds) => Duration::from_secs(seconds.into()),
            Either::This(_) => return,
        };
        if is_critical || self.is_locked {
            return;
        }
        let stays = notices.times.stays.unwrap_or(stays);
        let banner = cx.weak_entity();
        self.waits = when_somebody_is_there(cx, move |cx| {
            cx.defer(move |cx| {
                let begin = |banner: &mut Self, cx: &mut Context<Self>| {
                    banner.ends = Some(Instant::now() + stays);
                    banner.close_after(Duration::ZERO, cx);
                };
                banner.update(cx, begin).ok();
            });
        });
    }

    /// Closes it when its time is over, and not before this much more. Something that holds it goes first.
    fn close_after(&mut self, more: Duration, cx: &mut Context<Self>) {
        let Some(ends) = self.ends.filter(|_| self.pointer != Pointer::On && !self.has_keyboard) else {
            self.closes = Task::ready(());
            return;
        };
        let time = ends.saturating_duration_since(Instant::now()).max(more);
        self.closes = cx.spawn(async move |banner, cx| {
            cx.background_executor().timer(time).await;
            banner.update(cx, |banner, cx| banner.close(cx)).ok();
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        (self.ends, self.waits, self.closes) = (None, None, Task::ready(()));
        self.owes = false;
        self.let_go();
        if let Some(surface) = self.surface.as_ref().filter(|_| self.is_open) {
            self.is_open = false;
            surface.close();
            wayland_flush(surface.role());
        } else if !self.is_seen {
            self.gone(cx);
        }
    }

    /// The pointer has come or gone.
    fn point(&mut self, is_on: bool, cx: &mut Context<Self>) {
        match (self.pointer, is_on) {
            (Pointer::Away, true) if !self.rests => self.pointer = Pointer::Rests,
            (Pointer::Away, true) => {
                self.pointer = Pointer::On;
                self.close_after(Duration::ZERO, cx);
                self.expand(cx);
            }
            (Pointer::Rests | Pointer::On, false) => {
                let left = if self.pointer == Pointer::Rests { LEFT_FIRST } else { LEFT };
                self.pointer = Pointer::Away;
                self.close_after(left, cx);
            }
            _ => {}
        }
    }

    /// Shows all of it, and so the user has read it.
    fn expand(&mut self, cx: &mut Context<Self>) {
        self.is_expanded = true;
        cx.notify();
        if let Some(number) = self.kept.as_ref().map(|kept| kept.number) {
            self.notices.update(cx, |notices, cx| notices.read(number, cx));
        }
    }

    /// Expands it and gives it the keyboard. Escape and what is done with it let go of that.
    pub fn take_keyboard(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(surface), Some(kept)) = (self.surface.clone().filter(|_| self.is_open), &self.kept) else {
            return false;
        };
        let card = self.hands.focus((kept.number, On::Card, 0), cx);
        self.has_keyboard = true;
        surface.set_keyboard(true);
        self.close_after(Duration::ZERO, cx);
        self.expand(cx);
        cx.defer(move |cx| {
            if let Err(error) = surface.window().update(cx, |_, window, cx| window.focus(&card, cx)) {
                tracing::debug!("the banner went before it had the keyboard: {error}");
            }
        });
        true
    }

    fn let_go(&mut self) {
        if let Some(surface) = self.surface.as_ref().filter(|_| self.has_keyboard) {
            surface.set_keyboard(false);
        }
        self.has_keyboard = false;
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.let_go();
            self.close_after(LEFT, cx);
            cx.notify();
        } else if !focus::step(event, rtl, window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    /// Has the size of what it shows.
    pub fn measure(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(surface) = self.surface.clone() else { return };
        let banner = cx.weak_entity();
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                let style = Look::of(cx).desktop.on(window);
                let kept = banner.read_with(cx, |banner, _| banner.kept.clone())?;
                let wanted = kept.map(|kept| Shape::new(&kept, &style, window).size());
                if let Some(wanted) = wanted {
                    surface.fit(window, wanted);
                }
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::debug!("there is no banner: {error}");
            }
        });
    }

    /// Has the compositor show the picture in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, pieces: Vec<Part>, time: u32) {
        let Some(surface) = &self.surface else { return };
        let role = surface.role();
        if self.parts != pieces {
            parts::set(role, &pieces);
            self.parts = pieces;
        }
        let opens = std::mem::take(&mut self.owes) && !self.is_open;
        // What cannot be seen has nothing to move.
        let time = if opens && !self.is_seen { 0 } else { time };
        let to = if self.is_expanded { WHOLE } else { 0 };
        role.set_track(0, to.into(), time, Curve::EaseOutQuad);
        if opens {
            role.open();
            (self.is_open, self.is_seen) = (true, true);
        }
    }
}

impl Cards for Banner {
    fn fades(&mut self) -> &mut Fades<Key> {
        &mut self.hands.fades
    }

    fn press(&mut self, (number, on, _): Key, _: &mut Window, cx: &mut Context<Self>) {
        let notices = self.notices.clone();
        self.close(cx);
        // It hears of what becomes of it.
        cx.defer(move |cx| {
            notices.update(cx, |notices, cx| match on {
                On::Card | On::Expand => notices.open(number, cx),
                On::Close => notices.dismiss(number, cx),
                On::Button(button) => notices.press(number, button, cx),
            });
        });
    }
}

impl Render for Banner {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let root = div().id("banner").relative().size_full();
        let is_on = window.is_window_hovered();
        if is_on != (self.pointer != Pointer::Away) {
            cx.defer_in(window, move |banner, _, cx| banner.point(is_on, cx));
        }
        let Some(kept) = self.kept.clone() else { return root };
        let shape = Shape::new(&kept, &style, window);
        if window.viewport_size() != crate::surface::viewport(shape.size()) {
            return root;
        }
        let notices = self.notices.read(cx);
        let (sender, now) = (notices.sender(&kept.notice, cx), self.clock.read(cx).now());
        let is_low =
            matches!(notices.wanted().position, Position::BottomLeft | Position::Bottom | Position::BottomRight);
        let (pieces, time) = (shape.parts(is_low), if style.time().is_some() { EXPANDS } else { 0 });
        let banner = cx.entity();
        let cut = canvas(|_, _, _| {}, move |_, (), _, cx| banner.update(cx, |banner, _| banner.cut(pieces, time)));
        let draw = |expanded: bool, room: Bounds<Pixels>| {
            let card = Card {
                kept: &kept,
                sender: sender.clone(),
                hands: &self.hands,
                now,
                expanded,
                expands: false,
                depth: 0.,
                dim: 0.,
                copy: usize::from(!expanded),
                content: 1.,
                order: 0,
            };
            card.draw(room, &style, window, cx)
        };
        let rtl = style.is_rtl();
        root.role(Name::Alert)
            .aria_label(words::NOTIFICATIONS)
            .on_key_down(cx.listener(move |banner, event, window, cx| banner.key(event, rtl, window, cx)))
            .child(draw(true, card::room(px(0.), px(0.), shape.wide, shape.whole)))
            .children(shape.line.map(|line| draw(false, card::room(px(0.), shape.whole, shape.wide, line))))
            .child(cut.absolute().size_0())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_grows_away_from_the_edge_that_it_is_at() {
        let shape = Shape { wide: px(513.), whole: px(179.), line: Some(px(102.)) };
        assert_eq!(shape.size(), size(px(513.), px(281.)));
        for (is_low, top) in [(false, 0.), (true, -77.)] {
            let parts = shape.parts(is_low);
            let rects = |part: &Part| part.stops.iter().map(|(_, stop)| stop.rect).collect::<Vec<_>>();
            let room = |top, high| card::room(px(0.), px(top), px(513.), px(high));
            assert_eq!(rects(&parts[0]), [room(0., 102.), room(top, 179.)], "the frame");
            assert_eq!(rects(&parts[1]), [room(0., 179.), room(top / 100., 179.), room(top, 179.)], "all of it");
            let seen = |part: &Part| part.stops.iter().map(|(_, stop)| stop.opacity).collect::<Vec<_>>();
            assert_eq!(seen(&parts[1]), [0., 1., 1.], "nothing is under the line when that fades");
            assert_eq!(rects(&parts[2]), [room(0., 102.), room(top, 102.)], "one line of it");
            assert_eq!(parts[2].stops.iter().map(|(_, stop)| stop.source.y).collect::<Vec<_>>(), [px(179.); 2]);
            assert_eq!(seen(&parts[2]), [1., 0.]);
        }
        let short = Shape { line: None, ..shape };
        assert_eq!(short.size(), size(px(513.), px(179.)));
        assert_eq!(short.parts(true).len(), 2);
    }
}
