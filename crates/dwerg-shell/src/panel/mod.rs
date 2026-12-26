//! The top bar.

mod items;
mod notch;
mod pieces;
mod seat;
mod time;

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_services::audio::{Level, Way};
use dwerg_settings::{Bar, BarDisplays, Either, Settings};
use dwerg_ui::{
    bar::{MARGIN, OPEN},
    dots::Dots,
    gpui::{
        AnyElement, App, AppContext, Bounds, ClickEvent, Context, DisplayId, Div, Entity, FocusHandle,
        InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role as Name, ScrollDelta,
        ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point,
        prelude::FluentBuilder, px, size,
    },
    style::Style,
};
use nd_adwaita::{Fades, Glyph, ease::OUT_QUAD, fade::Held};
use notch::{INSET, Notch};
use pieces::{Is, Pieces};

pub use items::{Item, Items};
pub(crate) use seat::Seats;
pub use time::Clock;
use time::Time;

use crate::{
    focus,
    held::{follow, held},
    light::Light,
    look::Look,
    machine::Machine,
    model::{Desktop, Overview, Seen},
    notifications::{LIST, Notifications},
    now_playing::{self, Ground, NowPlaying, Seat},
    osd,
    parts::{self, Part},
    quick::{self, tiles},
    sound::Sound,
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// How long a button takes to its new colour.
const FADE: f64 = 0.15;
/// Between what plays and the ends of its button.
const BESIDE: f32 = 9.;
/// The wheel goes one workspace further and then waits this long.
const STEP: Duration = Duration::from_millis(150);

/// The icons at the end of the bar, from which the quick settings open.
#[derive(Default)]
pub struct Status {
    /// Those that it has whatever the machine does, for a picture of it.
    given: Option<Vec<Glyph>>,
    pub(crate) seats: Seats,
}

impl Status {
    /// Has these icons for ever, each with what draws it where the theme lacks it.
    pub fn of(icons: Vec<Glyph>) -> Self {
        Self { given: Some(icons), ..Self::default() }
    }
}

/// What the shell shows of the desktop and of the machine.
#[derive(Clone)]
pub struct Shown {
    /// The desktop.
    pub desktop: Entity<Desktop>,
    /// The time.
    pub clock: Entity<Clock>,
    /// The machine: its networks, its battery and what else it has.
    pub machine: Entity<Machine>,
    /// The icons of all that.
    pub status: Entity<Status>,
    /// The sound devices.
    pub sound: Entity<Sound>,
    /// The light of the built-in display.
    pub light: Entity<Light>,
    /// The notifications.
    pub notices: Entity<Notifications>,
    /// What plays.
    pub playing: Entity<NowPlaying>,
}

impl Shown {
    /// The icons of the machine's state, in their order.
    fn icons(&self, cx: &App) -> Vec<Glyph> {
        if let Some(given) = &self.status.read(cx).given {
            return given.clone();
        }
        let look = Look::of(cx);
        let heard = |level: Level| if level.muted { 0. } else { level.volume };
        let speakers = self.sound.read(cx).device(Way::Out);
        let sound = speakers.map(|device| osd::speaker(heard(device.level), look.desktop.is_rtl()));
        tiles::status(self.machine.read(cx).known(), self.desktop.read(cx).awake.is_some(), sound)
    }

    /// Until when the user keeps the machine awake, in words.
    pub(crate) fn awake_until(&self, cx: &App) -> Option<SharedString> {
        let until = self.desktop.read(cx).awake?;
        Some(until.map_or(words::UNTIL_TURNED_OFF.into(), |until| {
            words::until(&self.clock.read(cx).after(until.saturating_duration_since(Instant::now())))
        }))
    }
}

/// The bar of one display.
pub struct Panel {
    shown: Shown,
    display: DisplayId,
    seen: Seen,
    /// Whether the overview is on its way.
    moving: bool,
    news: News,
    /// Of the machine, and whether what opens from them is open here.
    icons: (Vec<Glyph>, bool),
    /// What the user has set.
    bar: Bar,
    notch: Option<Notch>,
    playing: Option<Playing>,
    /// The time and the state of the system. GPUI draws a window for each change of an entity that it was drawn from, so
    /// these are kept here for a bar that rests.
    time: Time,
    /// Whether the compositor says that it can be seen, or soon can.
    is_seen: bool,
    /// Whether its display is to have no bar. Nothing is drawn for a change then, and a screen reader hears nothing of it.
    rests: bool,
    items: Items,
    /// Of each item in each ink.
    fades: Fades<(Item, Ink)>,
    focus: HashMap<Item, FocusHandle>,
    /// Whether it has the keyboard.
    keyboard: bool,
    surface: Option<Surface>,
    stepped: Option<Instant>,
    /// The workspaces in view with the overview closed and with it open, see [`Pieces::views`].
    views: [usize; 2],
    places: Places,
    /// What it is cut into since its last commit.
    parts: Vec<Part>,
}

/// Where the compositor draws something, once that is laid out.
#[derive(Clone, Default)]
struct Places {
    /// The pill of the workspaces.
    lit: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The row of dots in it.
    dots: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The clock.
    clock: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// What plays.
    playing: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The icons of the machine.
    status: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Whether the pointer is on that.
    pointed: Rc<Cell<bool>>,
}

/// What of the notifications the clock shows.
#[derive(Clone, Copy, Default, PartialEq)]
struct News {
    /// There is one that the user has not seen.
    has_some: bool,
    /// The list is open here.
    is_open: bool,
}

impl News {
    fn new(notices: &Notifications, is_here: impl Fn(DisplayId) -> bool) -> Self {
        Self { has_some: notices.has_news(), is_open: notices.seats.open_on().is_some_and(is_here) }
    }
}

/// What of the players the bar shows itself.
#[derive(Clone, Default, PartialEq)]
struct Playing {
    title: SharedString,
    artist: SharedString,
    shows_title: bool,
    /// Whether it goes around a notch.
    wraps: bool,
    is_open: bool,
}

impl Playing {
    fn new(playing: &NowPlaying, is_here: impl Fn(DisplayId) -> bool) -> Option<Self> {
        let player = playing.current()?;
        let [title, artist] = [player.title(), player.artist()].map(|text| text.to_owned().into());
        let dwerg_settings::NowPlaying { show_title: shows_title, wrap_notch: wraps, .. } = playing.wanted;
        Some(Self { title, artist, shows_title, wraps, is_open: playing.open_on().is_some_and(is_here) })
    }
}

/// Tells where an element's room is.
fn place(at: &Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement + use<> {
    let at = at.clone();
    canvas(move |bounds, _, _| at.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full()
}

/// Which colour the bar is drawn in. Where they are the same it is drawn once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ink {
    /// Over the desktop.
    Desktop,
    /// In the overview.
    Overview,
}

/// Opens the bar of a display.
pub fn open(display: DisplayId, shown: Shown, settings: &Settings, cx: &mut App) -> anyhow::Result<Entity<Panel>> {
    let panel = cx.new(|cx| Panel::new(shown, display, &settings.bar, cx));
    let size = size(px(0.), panel.read(cx).height(cx));
    let options = SurfaceOptions { role: Role::Panel, name: "".into(), display: Some(display), size };
    let (view, hears) = (panel.clone(), panel.clone());
    let listener = move |event, cx: &mut App| {
        hears.update(cx, |panel, cx| panel.hear(event, cx));
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    panel.update(cx, |panel, _| panel.surface = Some(surface));
    Ok(panel)
}

impl Panel {
    fn new(shown: Shown, display: DisplayId, bar: &Bar, cx: &mut Context<Self>) -> Self {
        cx.observe(&shown.desktop, |panel, desktop, cx| {
            panel.look_at_machine(cx);
            let desktop = desktop.read(cx);
            let (seen, moving) = (desktop.seen(panel.display, cx), desktop.moving);
            let look = Look::of(cx);
            // Only what is cut in other pieces for a motion is drawn again when that ends.
            let cuts = moving != panel.moving && panel.has_two_inks(look);
            let before = (panel.seen.clone(), panel.views);
            panel.see(seen, moving);
            if !cuts && before.0 == panel.seen && before.1 == panel.views {
                return;
            }
            // In the overview the search entry goes before it.
            if panel.keyboard && panel.seen.overview != Overview::Closed {
                panel.set_keyboard(false, cx);
            }
            panel.keep_focus(cx);
            panel.draw(cx);
        })
        .detach();
        cx.observe(&shown.clock, |panel, clock, cx| {
            panel.time = clock.read(cx).time.clone();
            panel.draw(cx);
        })
        .detach();
        cx.observe(&shown.status, |panel, _, cx| panel.look_at_machine(cx)).detach();
        cx.observe(&shown.machine, |panel, _, cx| panel.look_at_machine(cx)).detach();
        cx.observe(&shown.sound, |panel, _, cx| panel.look_at_machine(cx)).detach();
        cx.observe(&shown.notices, |panel, notices, cx| {
            let news = News::new(notices.read(cx), |on| panel.is_here(on, cx));
            if panel.news != news {
                panel.news = news;
                panel.draw(cx);
            }
        })
        .detach();
        cx.observe(&shown.playing, |panel, playing, cx| {
            let playing = Playing::new(playing.read(cx), |on| panel.is_here(on, cx));
            if panel.playing != playing {
                panel.playing = playing;
                panel.keep_focus(cx);
                panel.draw(cx);
            }
        })
        .detach();
        let items = Items::new(bar, false);
        let focus = items.all().map(|item| (item, cx.focus_handle().tab_stop(true))).collect();
        let desktop = shown.desktop.read(cx);
        let (seen, moving) = (desktop.seen(display, cx), desktop.moving);
        let news = News::new(shown.notices.read(cx), |on| on == display);
        let playing = Playing::new(shown.playing.read(cx), |on| on == display);
        let (time, icons) = (shown.clock.read(cx).time.clone(), (shown.icons(cx), false));
        let mut panel = Self {
            shown,
            display,
            seen: Seen::default(),
            moving: false,
            news,
            icons,
            bar: bar.clone(),
            notch: None,
            playing,
            time,
            icons,
            is_seen: false,
            rests: false,
            items,
            fades: Fades::default(),
            focus,
            keyboard: false,
            surface: None,
            stepped: None,
            views: [0; 2],
            places: Places::default(),
            parts: Vec::new(),
        };
        panel.see(seen, moving);
        panel
    }

    fn look_at_machine(&mut self, cx: &mut Context<Self>) {
        let is_open = self.shown.status.read(cx).seats.open_on().is_some_and(|on| self.is_here(on, cx));
        let icons = (self.shown.icons(cx), is_open);
        if self.icons != icons {
            self.icons = icons;
            self.draw(cx);
        }
    }

    /// Whether what opens from a bar on that display opens from this one. Where only the primary display has a bar, it is
    /// this one for all of them.
    fn is_here(&self, on: DisplayId, cx: &App) -> bool {
        let is_primary = || self.shown.desktop.read(cx).primary(cx) == Some(self.display);
        on == self.display || self.bar.displays == BarDisplays::Primary && is_primary()
    }

    fn see(&mut self, seen: Seen, moving: bool) {
        // The end that the overview left keeps the workspace that was in view there.
        if moving {
            self.views[usize::from(seen.overview != Overview::Closed)] = seen.at;
        } else {
            self.views = [seen.at; 2];
        }
        (self.seen, self.moving) = (seen, moving);
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Notch(hole) => self.set_notch(Notch::new(hole), cx),
            SurfaceEvent::Seen(seen) => {
                self.is_seen = seen;
                self.draw(cx);
            }
            SurfaceEvent::Update(serial) => {
                self.surface.iter().for_each(|surface| surface.ready(serial));
                cx.notify();
            }
            _ => {}
        }
    }

    /// Draws a change, unless it rests. Behind the lock it goes on.
    fn draw(&mut self, cx: &mut Context<Self>) {
        let belongs = || {
            let primary = self.shown.desktop.read(cx).primary(cx);
            self.bar.displays == BarDisplays::All || primary.is_none_or(|primary| primary == self.display)
        };
        let rests = !self.is_seen && !belongs();
        let rested = std::mem::replace(&mut self.rests, rests);
        if rested && rests {
            return;
        }
        if rests && self.keyboard {
            self.set_keyboard(false, cx);
        }
        if rested != rests {
            self.keep_buffers(!rests, cx);
        }
        cx.notify();
    }

    /// Whether GPUI holds on to what it draws in while nobody sees it.
    fn keep_buffers(&self, keep: bool, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            if let Err(error) = surface.window().update(cx, |_, window, _| window.set_prewarmed(keep)) {
                tracing::debug!("the bar went with its display: {error}");
            }
        });
    }

    /// Its window.
    pub fn surface(&self) -> Option<&Surface> {
        self.surface.as_ref()
    }

    /// The style of the moment for this bar.
    fn style(&self, look: &Look) -> Style {
        let style = look.bar(self.notch.is_some()).clone();
        let height = match self.bar.height {
            Either::This(_) => self.notch.map(|notch| notch.height().max(style.bar_height())),
            Either::That(height) => Some(px(height as f32).max(style.em(24.))),
        };
        style.with_bar_height(height)
    }

    fn has_two_inks(&self, look: &Look) -> bool {
        Pieces::two_inks(look.bar(self.notch.is_some()).bar.ink, look.overview.bar.ink)
    }

    /// The notch that what plays lies around, if it does.
    fn wrapped(&self) -> Option<Notch> {
        let wraps = self.playing.as_ref().is_some_and(|playing| playing.wraps);
        self.notch.filter(|_| wraps && self.items.all().any(|item| item == Item::NowPlaying))
    }

    /// The height of the picture, which has the bar once in each ink.
    fn height(&self, cx: &App) -> Pixels {
        let look = Look::of(cx);
        self.style(look).bar_height() * if self.has_two_inks(look) { 2. } else { 1. }
    }

    /// Follows the settings, and the style with its height.
    pub fn set_bar(&mut self, bar: &Bar, cx: &mut Context<Self>) {
        self.bar = bar.clone();
        self.arrange(false, cx);
    }

    fn set_notch(&mut self, notch: Option<Notch>, cx: &mut Context<Self>) {
        if self.notch != notch {
            self.notch = notch;
            self.arrange(true, cx);
        }
    }

    /// Lays it out anew. What the notch is comes right before the size for the height that the bar had without it.
    fn arrange(&mut self, by_notch: bool, cx: &mut Context<Self>) {
        let items = Items::new(&self.bar, self.notch.is_some());
        for item in items.all() {
            self.focus.entry(item).or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        if self.keyboard && items != self.items {
            self.set_keyboard(false, cx);
        }
        self.items = items;
        self.draw(cx);
        let Some(surface) = self.surface.clone() else { return };
        let panel = cx.entity();
        cx.defer(move |cx| {
            let height = panel.read(cx).height(cx);
            let done = surface.window().update(cx, |_, window, cx| {
                let now = window.viewport_size();
                if now.height == height {
                    return;
                }
                // How wide the display is comes with the first size.
                if by_notch || now.width <= px(1.) {
                    surface.ask_height(height, by_notch, cx);
                } else {
                    window.resize(size(now.width, height));
                }
            });
            if let Err(error) = done {
                tracing::debug!("the bar went with its display: {error}");
            }
        });
    }

    /// Takes the keyboard and begins at the first item. Escape and a click let go of it.
    pub fn take_keyboard(&mut self, cx: &mut Context<Self>) {
        let first = self.items.all().find(|item| self.shows(*item)).and_then(|item| self.focus.get(&item)).cloned();
        let (Some(first), Some(surface)) = (first, self.surface.clone()) else { return };
        self.set_keyboard(true, cx);
        cx.defer(move |cx| {
            let focused = surface.window().update(cx, |_, window, cx| window.focus(&first, cx));
            if let Err(error) = focused {
                tracing::debug!("the bar went before it had the keyboard: {error}");
            }
        });
    }

    /// Whether an item has something to show, once the compositor has told of the desktop.
    fn shows(&self, item: Item) -> bool {
        match item {
            Item::Input => self.seen.layout.is_some(),
            Item::NowPlaying => self.playing.is_some(),
            _ => true,
        }
    }

    /// Has the keyboard go on to a neighbour of an item that has nothing to show any more.
    fn keep_focus(&self, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.clone().filter(|_| self.keyboard) else { return };
        let all: Vec<_> = self.items.all().collect();
        let panel = cx.weak_entity();
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                panel.update(cx, |panel, cx| {
                    let focused = |item: &Item| panel.focus.get(item).is_some_and(|handle| handle.is_focused(window));
                    let Some(at) = all.iter().position(|item| focused(item) && !panel.shows(*item)) else { return };
                    let next = all[at..].iter().chain(all[..at].iter().rev()).find(|item| panel.shows(**item));
                    match next.and_then(|item| panel.focus.get(item)).cloned() {
                        Some(next) => window.focus(&next, cx),
                        None => panel.set_keyboard(false, cx),
                    }
                })
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::debug!("the bar went before the keyboard did: {error}");
            }
        });
    }

    fn set_keyboard(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(surface) = &self.surface {
            surface.set_keyboard(on);
        }
        self.keyboard = on;
        cx.notify();
    }

    /// Does what a click on the item does.
    fn press(&self, item: Item, by_key: bool, cx: &mut App) {
        if matches!(item, Item::Clock | Item::Date | Item::Time) {
            self.shown.notices.update(cx, |notices, _| notices.seats.press(self.display));
        }
        if item == Item::NowPlaying {
            self.shown.playing.update(cx, |playing, _| playing.pressed(self.display, by_key));
        }
        if item == Item::Status {
            self.shown.status.update(cx, |status, _| status.seats.press(self.display));
        }
        let desktop = self.shown.desktop.read(cx);
        match item {
            Item::Workspaces => desktop.show(match desktop.overview {
                Overview::Closed => Overview::Windows,
                _ => Overview::Closed,
            }),
            Item::Clock | Item::Date | Item::Time => desktop.toggle(LIST),
            Item::NowPlaying => desktop.toggle(now_playing::NAME),
            Item::Input => desktop.next_layout(),
            Item::Status => desktop.toggle(quick::NAME),
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &Context<Self>) {
        let by = match event.delta {
            ScrollDelta::Lines(lines) => lines.y + lines.x,
            ScrollDelta::Pixels(pixels) => (pixels.y + pixels.x).as_f32(),
        };
        let waits = self.stepped.is_some_and(|last| last.elapsed() < STEP);
        let Some(output) = self.seen.output.filter(|_| by != 0. && !waits) else { return };
        self.stepped = Some(Instant::now());
        self.shown.desktop.read(cx).step(output, if by < 0. { 1 } else { -1 });
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let playing = self.focus.get(&Item::NowPlaying).is_some_and(|handle| handle.is_focused(window));
        if event.keystroke.key == "escape" {
            self.set_keyboard(false, cx);
        } else if event.keystroke.key == "down" && playing {
            self.press(Item::NowPlaying, true, cx);
        } else if !focus::step(event, rtl, window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    /// An item with its name, or nothing while it has nothing to show.
    fn item(&self, item: Item, drawn: Ink, style: &Style, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let ink = match drawn {
            Ink::Desktop => style.bar.ink,
            Ink::Overview => Look::of(cx).overview.bar.ink,
        };
        let news = self.news.has_some.then_some(ink);
        let spoken = |clock: SharedString| if news.is_some() { words::with_news(&clock) } else { clock };
        let (name, content): (SharedString, AnyElement) = match item {
            Item::Workspaces => {
                let Seen { workspaces: count, at, .. } = self.seen;
                if count == 0 {
                    return None;
                }
                let row = style.bar_dots(&Dots::new(style, count));
                let pill = div().relative().flex().items_center().h_full();
                let pill = match drawn {
                    Ink::Desktop => pill.child(row.child(place(&self.places.dots))).child(place(&self.places.lit)),
                    Ink::Overview => pill.child(row),
                };
                (words::activities(at + 1, count), pill.into_any_element())
            }
            Item::Clock => {
                let text = self.time.text.clone();
                let text = if self.items.middle.contains(&item) {
                    style.bar_clock(text, news)
                } else {
                    style.bar_time(text, style.em(13.), news)
                };
                let text = if drawn == Ink::Desktop { text.child(place(&self.places.clock)) } else { text };
                (spoken(self.time.spoken.clone()), text.into_any_element())
            }
            Item::Date | Item::Time => {
                let half = usize::from(item == Item::Time);
                let [text, said] = [self.time.halves(), self.time.spoken_halves()].map(|halves| halves[half].clone());
                if text.is_empty() {
                    return None;
                }
                let (said, news) = if item == Item::Time { (spoken(said), news) } else { (said, None) };
                (said, style.bar_time(text, style.em(6.), news).into_any_element())
            }
            Item::NowPlaying => {
                let Playing { title, artist, shows_title, .. } = self.playing.as_ref()?;
                let wide = match self.wrapped() {
                    Some(notch) => {
                        let ((from, to), [start, end]) = (notch.gap(), now_playing::beside(style));
                        start + (to - from) + end
                    }
                    None => now_playing::width(if *shows_title { title } else { "" }, style, window),
                };
                // It has a surface of its own over this.
                let room = div().relative().mx(style.em(BESIDE)).w(wide).h_full();
                let room = if drawn == Ink::Desktop { room.child(place(&self.places.playing)) } else { room };
                (words::playing(title, artist), room.into_any_element())
            }
            Item::Input => {
                let layout = self.seen.layout.as_ref()?;
                (words::keyboard(&layout.name), style.bar_text(layout.short.clone()).into_any_element())
            }
            Item::Status => {
                let icons = div().relative().h_full().child(style.bar_icons(self.icons.0.iter().copied(), ink));
                let icons = if drawn == Ink::Desktop { icons.child(place(&self.places.status)) } else { icons };
                (words::SYSTEM.into(), icons.into_any_element())
            }
        };
        let lit = item == Item::Workspaces && self.seen.overview != Overview::Closed;
        let open = match item {
            Item::Clock | Item::Date | Item::Time => self.news.is_open,
            Item::NowPlaying => self.playing.as_ref().is_some_and(|playing| playing.is_open),
            Item::Status => self.icons.1,
            _ => lit,
        };
        let [a, b] = [Ink::Desktop, Ink::Overview].map(|ink| held(&self.fades, (item, ink), window));
        let held = Held { hovered: a.hovered || b.hovered, pressed: a.pressed || b.pressed };
        if item == Item::NowPlaying && drawn == Ink::Desktop {
            self.places.pointed.set(held.hovered);
        }
        let time = style.time();
        let to = if lit { style.bar_fill_over(ink, true, held) } else { style.bar_fill(ink, open, held) };
        let (fill, moving) =
            self.fades.sample((item, drawn), to, time.unwrap_or(0.), time.map_or(0., |_| FADE), OUT_QUAD);
        if moving {
            window.request_animation_frame();
        }
        let handle = self.focus.get(&item)?;
        let ring = self.keyboard && handle.is_focused(window);
        let button = div()
            .id(SharedString::from(format!("{item:?} {drawn:?}")))
            .when(drawn == Ink::Desktop, |button| button.track_focus(handle))
            .when(drawn == Ink::Desktop && !self.rests, |button| {
                let button = button.role(Name::Button).aria_label(name);
                button.when(item != Item::Input, |button| button.aria_expanded(open))
            })
            .on_click(cx.listener(move |panel, event: &ClickEvent, _, cx| {
                let by_key = matches!(event, ClickEvent::Keyboard(_));
                if panel.keyboard && !by_key {
                    panel.set_keyboard(false, cx);
                }
                panel.press(item, by_key, cx);
            }))
            .when(item == Item::Workspaces, |button| {
                button.on_scroll(cx.listener(|panel, event: &ScrollEvent, _, cx| panel.scroll(event, cx)))
            });
        let button = follow(button, (item, drawn), |panel: &mut Self| &mut panel.fades, cx);
        Some(style.bar_button(button, ink, fill, ring, content).into_any_element())
    }

    /// The bar in one of its inks.
    fn row(&self, ink: Ink, style: &Style, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let wrapped = self.wrapped();
        let list = |items: &[Item]| -> Vec<AnyElement> {
            let items = items.iter().filter(|item| wrapped.is_none() || **item != Item::NowPlaying);
            items.filter_map(|item| self.item(*item, ink, style, window, cx)).collect()
        };
        let Items { start, middle, after, end } = &self.items;
        let [start, middle, after, end] = [start, middle, after, end].map(|items| list(items));
        // Both sides take the same share, so the middle is in the middle until one of them needs more.
        let side = || style.row().flex_1().min_w_0();
        let [start, end] = [style.at_start(side()).children(start), style.at_end(side()).children(end)];
        let [middle, after] = [middle, after].map(|items| style.row().flex_none().children(items));
        let row = style.row().w_full().h(style.bar_height());
        let Some(notch) = self.notch else { return row.child(start).child(middle).child(end) };
        // What has no room ends at the notch and never goes on behind it.
        let (mut from, mut to) = notch.gap();
        let around = wrapped.and_then(|_| self.item(Item::NowPlaying, ink, style, window, cx));
        if around.is_some() {
            let [mut left, mut right] = now_playing::beside(style).map(|side| side + style.em(BESIDE) + MARGIN);
            if style.is_rtl() {
                std::mem::swap(&mut left, &mut right);
            }
            (from, to) = (from - left, to + right);
        }
        let left = |side: Div| side.flex_none().w(from - INSET).overflow_hidden();
        let right = |side: Div| side.flex_1().min_w_0().overflow_hidden();
        let start = style.row().child(start.overflow_hidden()).child(middle);
        let end = style.row().child(after).child(end.overflow_hidden());
        let (start, end) = if style.is_rtl() { (right(start), left(end)) } else { (left(start), right(end)) };
        row.px(INSET).child(start).child(div().flex_none().w(to - from).children(around)).child(end)
    }

    /// What the compositor draws of it, now that everything has its place.
    fn pieces(&self, style: &Style, cx: &App) -> Pieces {
        Pieces {
            desktop: style.bar,
            overview: Look::of(cx).overview.bar.ink,
            // Half a pixel, as far as the display has one.
            hairline: px(1. / style.shell.look.grid.scale().round().max(1.)),
            lit: self.places.lit.get().map(|pill| (pill, OPEN)),
            dots: self.places.dots.get().map(|row| (Dots::new(style, self.seen.workspaces), row)),
            rtl: style.is_rtl(),
            views: self.views,
            overview_is: match self.seen.overview {
                _ if self.moving => Is::Moving,
                Overview::Closed => Is::Closed,
                _ => Is::Open,
            },
        }
    }

    /// Tells what opens from the bar, or stands over it, where its place is.
    fn seat(&self, cx: &mut App) {
        let Some(bar) = self.surface.clone() else { return };
        let height = self.style(Look::of(cx)).bar_height();
        let gap = self.notch.map(|notch| {
            let (from, to) = notch.gap();
            Bounds { origin: point(from, px(0.)), size: size(to - from, height) }
        });
        // The list opens from the middle of a clock that a notch divides.
        let clock = gap.filter(|_| self.items.after.contains(&Item::Time)).or(self.places.clock.get());
        // Its surface goes over the bar, which cannot cut it off at the notch.
        let gap = gap.filter(|_| self.wrapped().is_some());
        let has_room = |rect: &Bounds<Pixels>| gap.is_some() || !self.notch.is_some_and(|notch| notch.is_behind(*rect));
        let ground = Ground { has_notch: self.notch.is_some(), height };
        let seat = self.places.playing.get().filter(has_room);
        let seat = seat.map(|rect| Seat { bar: bar.clone(), rect, ground, gap });
        let is_pointed = seat.is_some() && self.places.pointed.get();
        let status = self.places.status.get();
        let (shown, display) = (self.shown.clone(), self.display);
        // Nobody hears of a change that is made while GPUI draws.
        cx.defer(move |cx| {
            if let Some(clock) = clock {
                shown.notices.update(cx, |notices, cx| notices.sit(display, &bar, clock, cx));
            }
            if let Some(rect) = status {
                shown.status.update(cx, |status, cx| {
                    if status.seats.sit(display, &bar, rect) {
                        cx.notify();
                    }
                });
            }
            shown.playing.update(cx, |playing, cx| {
                playing.sit(display, seat, cx);
                playing.hover(display, is_pointed, cx);
            });
        });
    }

    /// Has the compositor draw it in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, parts: Vec<Part>) {
        if let Some(surface) = self.surface.as_ref().filter(|_| self.parts != parts) {
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let style = self.style(look).on(window);
        let two = self.has_two_inks(look);
        self.places = Places::default();
        let rtl = style.is_rtl();
        let panel = cx.entity();
        div()
            .id("bar")
            .when(!self.rests, |bar| bar.role(Name::Toolbar).aria_label(words::TOP_BAR))
            .on_key_down(cx.listener(move |panel, event, window, cx| panel.key(event, rtl, window, cx)))
            .relative()
            .size_full()
            .child(self.row(Ink::Desktop, &style, window, cx))
            .children(two.then(|| self.row(Ink::Overview, &style, window, cx)))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), _, cx| {
                        let size = size(bounds.size.width, style.bar_height());
                        let parts = panel.read(cx).pieces(&style, cx).parts(size);
                        panel.update(cx, |panel, cx| {
                            panel.cut(parts);
                            panel.seat(cx);
                        });
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }
}
