//! The panel of what plays, a popup under the item in the bar.

use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_services::media::{Player, Press, Repeat};
use dwerg_ui::{
    gpui::{
        Animation, AnimationExt as _, AnyElement, App, AppContext, Bounds, Context, DisplayId, Div, Entity,
        FocusHandle, FontFeatures, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
        MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Role as Name, ScrollDelta,
        ScrollEvent, ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Task, Window,
        black, canvas, div, linear_color_stop, linear_gradient, point, prelude::FluentBuilder, px, rgb, size, white,
    },
    style::Style,
};
use nd_adwaita::{
    Fades, Glyph,
    button::STROKE,
    ease::{OUT_QUAD, bezier},
    glyph, morph, ring,
};
use nd_icons::Icon;

use super::{
    Frames, NAME, NOTE, NowPlaying, Text, clock, cover, framed, is_dark,
    moving::Moving,
    spectrum::{Beat, STEP, Spectrum},
    tinted,
};
use crate::{
    apps::Apps,
    focus,
    held::{follow, held},
    icon::AppIcon,
    look::Look,
    model::Desktop,
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Reason, Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

// Lengths of the extension at a font of 11 pt.
const WIDTH: f32 = 366.;
const RADIUS: f32 = 36.;
/// From the edge of the panel to what is in it, its border included.
const PADDING: f32 = 19.;
const INSIDE: f32 = WIDTH - PADDING * 2.;
const COVER: f32 = 112.;
/// Round the cover, the slider and every button, for the ring of the focus.
const BORDER: f32 = 2.;
const HEADER: f32 = COVER + BORDER * 2.;
const CONTROL: f32 = 40.;
const PLAY: f32 = 52.;
const SEEK: f32 = 28.;
const TIMES: f32 = 24.;
const KNOB: f32 = 8.;
/// What is free at each side of the button of the players, for a time with hours.
const BESIDE: f32 = 73.9;
/// The rows of the players: the one that chooses by itself, and the others.
const ROWS: (f32, f32) = (35., 52.);
/// How much of them there is room for, and over how much they fade where there are more.
const LIST: f32 = 240.;
const SHADE: f32 = 18.;
/// The button for Cider's permission, and what is free above it.
const CONNECT: (f32, f32) = (35., 10.);

const TITLE: Text = Text::new(1.2, FontWeight::BOLD);
/// How high a title is that is cut off after two lines.
const TITLE_HIGH: f32 = 47.52;
const PLAIN: Text = Text::new(1., FontWeight::NORMAL);
const ALBUM: Text = Text::new(0.93, FontWeight::NORMAL);
const TRACK: Text = Text::new(0.9, FontWeight::NORMAL);
const SMALL: Text = Text::new(0.84, FontWeight::NORMAL);

const SECOND: f32 = 225. / 255.;
const DISABLED: f32 = 160. / 255.;

const HOVERS: f64 = 0.15;
const PRESSES: f64 = 0.1;
const LABELS: Duration = Duration::from_millis(150);
const TICK: Duration = Duration::from_millis(250);

/// What can be pressed, in the order in which Tab goes through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Cover,
    Like,
    Seek,
    Source,
    Shuffle,
    Previous,
    Play,
    Next,
    Repeat,
    Connect,
    /// A line of the list: the first chooses by itself.
    Row(usize),
}

/// A line of the list.
#[derive(Clone, PartialEq)]
struct Source {
    bus_name: Option<String>,
    name: SharedString,
    icon: Option<SharedString>,
    title: SharedString,
    is_playing: bool,
    is_selected: bool,
}

/// All it shows of the player but the time.
#[derive(Clone, PartialEq)]
struct Shown {
    bus_name: String,
    /// What it is called, which can be nothing.
    name: SharedString,
    icon: Option<SharedString>,
    title: SharedString,
    artist: SharedString,
    album: SharedString,
    length: Option<Duration>,
    is_playing: bool,
    can_seek: bool,
    can_go_previous: bool,
    can_toggle: bool,
    can_go_next: bool,
    liked: Option<bool>,
    shuffle: Option<bool>,
    repeat: Option<Repeat>,
    /// See [`Player::wants_permission`].
    connects: Option<bool>,
    cover: usize,
    sources: Vec<Source>,
}

impl Shown {
    fn new(playing: &NowPlaying, apps: &Apps, cx: &App) -> Option<Self> {
        let of = |player: &Player| {
            let app = apps.of_player(player, cx).map(|[_, name, icon]| (name, icon));
            let (name, icon) = app.map(|(name, icon)| (name, Some(icon))).unwrap_or_default();
            (if name.is_empty() { player.name().to_owned().into() } else { name }, icon)
        };
        let player = playing.current()?;
        let text = |text: &str| SharedString::from(text.to_owned());
        let selected = playing.players.selected();
        let mut sources: Vec<_> = playing
            .players
            .sources()
            .map(|player| {
                let (name, icon) = of(player);
                Source {
                    bus_name: Some(player.bus_name().to_owned()),
                    name: if name.is_empty() { words::PLAYER.into() } else { name },
                    icon,
                    title: text(player.title()),
                    is_playing: player.is_playing(),
                    is_selected: selected == Some(player.bus_name()),
                }
            })
            .collect();
        if sources.len() < 2 {
            sources.clear();
        } else {
            let none = !sources.iter().any(|source| source.is_selected);
            sources.insert(
                0,
                Source {
                    bus_name: None,
                    name: words::AUTOMATIC.into(),
                    icon: None,
                    title: SharedString::default(),
                    is_playing: false,
                    is_selected: none,
                },
            );
        }
        let (title, artist, album) = (player.title(), player.artist(), player.album());
        let (name, icon) = of(player);
        Some(Self {
            bus_name: player.bus_name().to_owned(),
            name,
            icon,
            title: text(title),
            artist: text(artist),
            album: text(if album == title || album == artist { "" } else { album }),
            length: player.length().filter(|length| !length.is_zero()),
            is_playing: player.is_playing(),
            can_seek: player.can_seek(),
            can_go_previous: player.can_go_previous(),
            can_toggle: player.can_toggle(),
            can_go_next: player.can_go_next(),
            liked: player.liked(),
            shuffle: player.shuffle(),
            repeat: player.repeat(),
            connects: player.wants_permission(),
            cover: playing.covers,
            sources,
        })
    }

    /// Whether both are of one track.
    fn is_same_track(&self, other: &Self) -> bool {
        let track = |shown: &Self| {
            (shown.bus_name.clone(), shown.title.clone(), shown.artist.clone(), shown.album.clone(), shown.length)
        };
        track(self) == track(other)
    }

    /// Whether a key can go to it.
    fn has(&self, key: Key, is_unfolded: bool) -> bool {
        match key {
            Key::Cover => true,
            Key::Like => self.liked.is_some(),
            Key::Seek => self.length.is_some() && self.can_seek,
            Key::Source => !self.sources.is_empty(),
            Key::Shuffle => self.shuffle.is_some(),
            Key::Previous => self.can_go_previous,
            Key::Play => self.can_toggle,
            Key::Next => self.can_go_next,
            Key::Repeat => self.repeat.is_some(),
            Key::Connect => self.connects == Some(false),
            Key::Row(row) => is_unfolded && row < self.sources.len(),
        }
    }
}

/// The slider while it is held.
struct Drag {
    /// The number of the track it began on.
    track: usize,
    share: f32,
}

/// Where what can be pressed is, in the frame that is drawn.
type Places = Vec<(Key, Bounds<Pixels>)>;

/// The panel.
pub(super) struct Sheet {
    playing: Entity<NowPlaying>,
    moving: Entity<Moving>,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    spectrum: Entity<Spectrum>,
    surface: Option<Surface>,
    frame: Option<Size<Pixels>>,
    /// What it shows, which stays while it closes.
    shown: Option<Shown>,
    /// How many tracks there were while it was open.
    tracks: usize,
    is_open: bool,
    /// Not while its display is off, for one.
    is_seen: bool,
    is_unfolded: bool,
    /// Whether the last thing pressed was a key, so that it shows where the focus is.
    by_key: bool,
    drag: Option<Drag>,
    /// When the time is to be looked at again, and what wakes up for it while the bars do not move.
    due: Option<Instant>,
    ticks: Option<Task<()>>,
    /// See [`Sheet::marks`]: how it was drawn last, and how many pixels of a display the slider has.
    marks: [u64; 3],
    dots: f32,
    all: FocusHandle,
    focus: HashMap<Key, FocusHandle>,
    hovers: Fades<Key>,
    /// How far it is pressed, as the alpha of a colour.
    presses: Fades<Key>,
    scroll: ScrollHandle,
    places: Rc<RefCell<Places>>,
    /// What it hangs from on each display, and whether that is a notch.
    anchors: HashMap<DisplayId, (Bounds<Pixels>, bool)>,
}

/// Makes it, closed.
pub(super) fn open(
    playing: Entity<NowPlaying>,
    moving: Entity<Moving>,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    spectrum: Entity<Spectrum>,
    cx: &mut App,
) -> anyhow::Result<Entity<Sheet>> {
    let sheet = cx.new(|cx| Sheet {
        playing: playing.clone(),
        moving: moving.clone(),
        desktop,
        apps: apps.clone(),
        spectrum: spectrum.clone(),
        surface: None,
        frame: None,
        shown: None,
        tracks: 0,
        is_open: false,
        is_seen: false,
        is_unfolded: false,
        by_key: false,
        drag: None,
        due: None,
        ticks: None,
        marks: [0; 3],
        dots: 0.,
        all: cx.focus_handle(),
        focus: HashMap::new(),
        hovers: Fades::default(),
        presses: Fades::default(),
        scroll: ScrollHandle::new(),
        places: Rc::default(),
        anchors: HashMap::new(),
    });
    let first = size(px(WIDTH), px(1.));
    let options = SurfaceOptions { role: Role::Popup, name: NAME.into(), display: None, size: first };
    let (view, heard) = (sheet.clone(), sheet.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |sheet, cx| sheet.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |window, cx| {
        view.update(cx, |_, cx| {
            cx.observe_in(&playing, window, |sheet, _, window, cx| sheet.follow(window, cx)).detach();
            cx.observe(&moving, |sheet, _, cx| {
                if sheet.is_open {
                    cx.notify();
                }
            })
            .detach();
            cx.subscribe(&spectrum, |sheet, _, beat, cx| sheet.beat(beat, cx)).detach();
            cx.observe_in(&apps, window, |sheet, _, window, cx| sheet.follow(window, cx)).detach();
            cx.observe_global_in::<Look>(window, |sheet, window, cx| sheet.follow(window, cx)).detach();
            cx.observe_window_visibility(window, |sheet, visibility, _, cx| {
                sheet.is_seen = visibility.is_visible();
                sheet.tick(cx);
            })
            .detach();
        });
        view
    })?;
    let window = surface.window();
    sheet.update(cx, |sheet, _| sheet.surface = Some(surface));
    window.update(cx, |_, window, cx| sheet.update(cx, |sheet, cx| sheet.follow(window, cx)))?;
    Ok(sheet)
}

impl Sheet {
    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Opened(reason) => {
                self.is_open = true;
                let desktop = self.desktop.clone();
                self.by_key =
                    self.playing.update(cx, |playing, cx| playing.opened(reason == Reason::Key, &desktop, cx));
                let first = if self.by_key { self.handle(Key::Cover, cx) } else { self.all.clone() };
                self.focus_on(first, cx);
            }
            SurfaceEvent::Closed(_) => {
                (self.is_open, self.drag, self.due, self.ticks) = (false, None, None, None);
                self.playing.update(cx, NowPlaying::closed);
            }
            // Until then it can be seen.
            SurfaceEvent::Settled(State::Closed) if !self.is_open => self.unfold(false, cx),
            _ => {}
        }
    }

    fn handle(&mut self, key: Key, cx: &App) -> FocusHandle {
        self.focus.entry(key).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
    }

    /// Gives the keyboard to something once the view is no longer in use.
    fn focus_on(&self, handle: FocusHandle, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            surface.window().update(cx, |_, window, cx| window.focus(&handle, cx)).ok();
        });
    }

    /// Shows what there is now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hang(cx);
        let Some(shown) = Shown::new(self.playing.read(cx), self.apps.read(cx), cx) else {
            // What it showed stays until it is out of sight.
            return self.surface.iter().for_each(Surface::close);
        };
        for row in 0..shown.sources.len() {
            self.handle(Key::Row(row), cx);
        }
        for key in KEYS {
            self.handle(key, cx);
        }
        if self.shown.as_ref().is_none_or(|before| !before.is_same_track(&shown)) {
            self.tracks += usize::from(self.is_open);
        }
        self.is_unfolded &= !shown.sources.is_empty();
        let is_other = self.shown.as_ref() != Some(&shown);
        self.shown = Some(shown);
        self.fit(window, cx);
        self.keep_focus(window, cx);
        self.tick(cx);
        if is_other || self.is_open {
            cx.notify();
        }
    }

    /// Opens from the item of every bar.
    fn hang(&mut self, cx: &App) {
        let Some(surface) = &self.surface else { return };
        for (display, seat) in &self.playing.read(cx).seats {
            let hook = (seat.hook(), seat.gap.is_some());
            let before = self.anchors.get(display).copied();
            if before == Some(hook) {
                continue;
            }
            surface.set_anchor(&seat.bar, hook.0);
            self.anchors.insert(*display, hook);
            // It does not go along when the item comes around the notch, or leaves it.
            let is_moved = before.is_some_and(|(_, was_wrapped)| was_wrapped != hook.1);
            if is_moved && self.playing.read(cx).open == Some(*display) {
                surface.close();
            }
        }
    }

    /// As high as what is in it.
    fn fit(&self, window: &mut Window, cx: &App) {
        let style = Look::of(cx).desktop.on(window);
        let size = self.size(&style);
        if let Some(surface) = &self.surface {
            surface.fit(window, size);
            surface.role().set_radius(style.em(RADIUS).into());
        }
    }

    fn size(&self, style: &Style) -> Size<Pixels> {
        let Some(shown) = &self.shown else { return size(style.em(WIDTH), px(1.)) };
        let seek = if shown.length.is_some() { 6. + SEEK } else { 0. };
        let list = if self.is_unfolded { 4. + list(shown.sources.len()) } else { 0. };
        let connect = if shown.connects.is_some() { CONNECT.0 + CONNECT.1 } else { 0. };
        size(style.em(WIDTH), style.em(PADDING * 2. + HEADER + seek + TIMES + 4. + PLAY + connect + list))
    }

    /// Has the keyboard go on when what it was at is gone.
    fn keep_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let lost =
            self.focus.iter().find(|(key, handle)| handle.is_focused(window) && !shown.has(**key, self.is_unfolded));
        let next = match lost {
            Some((Key::Row(_), _)) if shown.has(Key::Source, false) => Key::Source,
            Some(_) => Key::Cover,
            None => return,
        };
        if let Some(next) = self.focus.get(&next) {
            window.focus(next, cx);
        }
    }

    /// Goes along with the time for as long as somebody can see it go.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let goes = self.is_seen
            && self.is_open
            && self.shown.as_ref().is_some_and(|shown| shown.is_playing && shown.length.is_some());
        if !goes {
            (self.due, self.ticks) = (None, None);
            return;
        }
        let due = *self.due.get_or_insert_with(|| Instant::now() + TICK);
        if self.spectrum.read(cx).is_stepping() {
            self.ticks = None;
        } else if self.ticks.is_none() {
            self.ticks = Some(cx.spawn(async move |sheet, cx| {
                let mut due = due;
                loop {
                    cx.background_executor().timer(due.saturating_duration_since(Instant::now())).await;
                    let Ok(Some(next)) = sheet.update(cx, |sheet, cx| sheet.pass(cx)) else { return };
                    due = next;
                }
            }));
        }
    }

    /// The bars have moved, or do not move any more.
    fn beat(&mut self, beat: &Beat, cx: &mut Context<Self>) {
        match beat {
            // The nearest of their steps does for it.
            Beat::Step if self.due.is_some_and(|due| due <= Instant::now() + STEP / 2) => {
                self.pass(cx);
            }
            Beat::Step if self.ticks.is_none() => {}
            Beat::Step | Beat::Rest => self.tick(cx),
        }
    }

    /// Shows the time there is now. Returns when to look again.
    fn pass(&mut self, cx: &mut Context<Self>) -> Option<Instant> {
        if self.marks(cx) != self.marks {
            cx.notify();
        }
        let now = Instant::now();
        // Counted from when it was due, so that the steps do not add up to a slower time.
        self.due = self.due.map(|due| (due + TICK).max(now));
        self.due
    }

    /// Shows the list of the players or folds it.
    fn unfold(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.is_unfolded == on {
            return;
        }
        self.is_unfolded = on;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
        let (sheet, Some(surface)) = (cx.entity(), self.surface.clone()) else { return };
        cx.defer(move |cx| {
            let fit = |sheet: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                sheet.fit(window, cx);
                sheet.keep_focus(window, cx);
                let at_button = sheet.focus.get(&Key::Source).is_some_and(|handle| handle.is_focused(window));
                if on && sheet.by_key && at_button {
                    sheet.go(Key::Row(0), window, cx);
                }
            };
            surface.window().update(cx, |_, window, cx| sheet.update(cx, |sheet, cx| fit(sheet, window, cx))).ok();
        });
    }

    /// Does what a click is for.
    fn press(&mut self, key: Key, cx: &mut Context<Self>) {
        let press = match key {
            Key::Cover => {
                self.surface.iter().for_each(Surface::close);
                let apps = self.apps.clone();
                return self.playing.update(cx, |playing, cx| playing.raise(&apps, cx));
            }
            Key::Source => return self.unfold(!self.is_unfolded, cx),
            Key::Row(row) => {
                let source = self.shown.as_ref().and_then(|shown| shown.sources.get(row)).cloned();
                self.unfold(false, cx);
                if let Some(source) = source {
                    self.playing.update(cx, |playing, cx| playing.select(source.bus_name, cx));
                }
                return;
            }
            Key::Seek => return,
            Key::Like => Press::Like,
            Key::Shuffle => Press::Shuffle,
            Key::Previous => Press::Previous,
            Key::Play => Press::PlayPause,
            Key::Next => Press::Next,
            Key::Repeat => Press::Repeat,
            Key::Connect => {
                // An open panel would take the first click on Cider's own question.
                self.surface.iter().for_each(Surface::close);
                let apps = self.apps.clone();
                return self.playing.update(cx, |playing, cx| playing.connect(&apps, cx));
            }
        };
        self.playing.update(cx, |playing, cx| playing.press(press, cx));
    }

    /// How far into the track it is, and in what share of it.
    fn at(&self, cx: &App) -> (Duration, f32) {
        let Some(length) = self.shown.as_ref().and_then(|shown| shown.length) else { return Default::default() };
        if let Some(drag) = &self.drag {
            return (length.mul_f32(drag.share), drag.share);
        }
        let playing = self.playing.read(cx);
        let position = playing.current().map(|player| playing.position(player)).unwrap_or_default();
        (position, (position.as_secs_f32() / length.as_secs_f32()).clamp(0., 1.))
    }

    /// What of the time can be seen: the seconds played, the seconds left and where the slider is.
    fn marks(&self, cx: &App) -> [u64; 3] {
        let (position, share) = self.at(cx);
        let length = self.shown.as_ref().and_then(|shown| shown.length).unwrap_or_default();
        [position.as_secs(), seconds_left(length, position), (share * self.dots).round() as u64]
    }

    fn seek(&self, share: f32, cx: &mut Context<Self>) {
        let shown = self.shown.as_ref().filter(|shown| shown.can_seek);
        let Some(length) = shown.and_then(|shown| shown.length) else { return };
        let to = Press::Seek(length.mul_f32(share.clamp(0., 1.)));
        self.playing.update(cx, |playing, cx| playing.press(to, cx));
    }

    /// Has the player go to where the slider was let go, unless another track plays since.
    fn drop_slider(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            if drag.track == self.tracks {
                self.seek(drag.share, cx);
            }
            cx.notify();
        }
    }

    fn go(&self, key: Key, window: &mut Window, cx: &mut App) {
        if let Some(handle) = self.focus.get(&key) {
            window.focus(handle, cx);
        }
        if let Key::Row(row) = key {
            self.scroll.scroll_to_item(row);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rtl = Look::of(cx).desktop.is_rtl();
        let at = self.focus.iter().find(|(_, handle)| handle.is_focused(window)).map(|(key, _)| *key);
        let to = match event.keystroke.key.as_str() {
            "escape" => return self.surface.iter().for_each(Surface::close),
            "left" => Way::Left,
            "right" => Way::Right,
            "up" => Way::Up,
            "down" => Way::Down,
            "tab" => {
                focus::step(event, rtl, window, cx);
                let row = self.focus.iter().find(|(_, handle)| handle.is_focused(window)).map(|(key, _)| *key);
                if let Some(Key::Row(row)) = row {
                    self.scroll.scroll_to_item(row);
                }
                cx.notify();
                return cx.stop_propagation();
            }
            _ => return,
        };
        cx.stop_propagation();
        cx.notify();
        match (at, to) {
            (Some(Key::Seek), Way::Left | Way::Right) => {
                let forward = (to == Way::Right) != rtl;
                self.seek(self.at(cx).1 + if forward { 0.1 } else { -0.1 }, cx);
            }
            (Some(at), to) => {
                let next = nearest(&self.places.borrow(), at, to);
                if let Some(next) = next {
                    self.go(next, window, cx);
                }
            }
            (None, _) => self.go(Key::Cover, window, cx),
        }
    }
}

/// All that there is always one of.
const KEYS: [Key; 10] = [
    Key::Cover,
    Key::Like,
    Key::Seek,
    Key::Source,
    Key::Shuffle,
    Key::Previous,
    Key::Play,
    Key::Next,
    Key::Repeat,
    Key::Connect,
];

/// Rounded up.
fn seconds_left(length: Duration, position: Duration) -> u64 {
    let left = length.saturating_sub(position);
    left.as_secs() + u64::from(left.subsec_nanos() > 0)
}

fn list(rows: usize) -> f32 {
    (ROWS.0 + ROWS.1 * rows.saturating_sub(1) as f32).min(LIST)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// The nearest one beside it in its row, or in the nearest row above or below. Below the last there is the first again.
fn nearest(places: &[(Key, Bounds<Pixels>)], from: Key, way: Way) -> Option<Key> {
    let (_, at) = places.iter().find(|(key, _)| *key == from)?;
    let is_there = |to: &Bounds<Pixels>| {
        let is_beside = to.top() < at.bottom() && at.top() < to.bottom();
        match way {
            Way::Left => is_beside && to.right() <= at.left(),
            Way::Right => is_beside && to.left() >= at.right(),
            Way::Up => to.bottom() <= at.top(),
            Way::Down => to.top() >= at.bottom(),
        }
    };
    let far = |to: &Bounds<Pixels>| {
        let by = to.center() - at.center();
        (by.y.abs(), by.x.abs())
    };
    let there = places.iter().filter(|(_, to)| is_there(to));
    let there = there.min_by(|(_, a), (_, b)| far(a).partial_cmp(&far(b)).unwrap_or(Ordering::Equal));
    there.or_else(|| places.first().filter(|_| way == Way::Down)).map(|(key, _)| *key)
}

/// What the parts of a frame are drawn with.
struct Paint<'a> {
    style: &'a Style,
    window: &'a Window,
    ink: Hsla,
    /// White on a dark surface and black on a light one.
    side: Hsla,
}

impl Paint<'_> {
    fn em(&self, length: f32) -> Pixels {
        self.style.em(length)
    }

    fn ring(&self, color: Hsla, radius: Pixels, out: f32, width: f32) -> Div {
        ring::outline(self.style.shell.look.grid, color, radius, px(out), px(width))
    }
}

impl Sheet {
    /// Whether a key has the focus on it.
    fn is_focused(&self, key: Key, window: &Window) -> bool {
        self.by_key && self.focus.get(&key).is_some_and(|handle| handle.is_focused(window))
    }

    /// Makes an element something to press, with its name.
    fn pressable(&self, key: Key, name: SharedString, element: Div, cx: &Context<Self>) -> Stateful<Div> {
        let element = element.id(SharedString::from(format!("{key:?}"))).role(Name::Button).aria_label(name);
        let is_on = self.shown.as_ref().is_some_and(|shown| shown.has(key, true));
        if !is_on {
            return element.when(key != Key::Connect, |element| element.opacity(DISABLED));
        }
        let places = self.places.clone();
        let element = element
            .relative()
            .when_some(self.focus.get(&key), |element, handle| element.track_focus(handle))
            .on_click(cx.listener(move |sheet, _, _, cx| sheet.press(key, cx)))
            .child(
                canvas(move |bounds, _, _| places.borrow_mut().push((key, bounds)), |_, (), _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            );
        follow(element, key, |sheet: &mut Self| &mut sheet.hovers, cx)
    }

    /// How much of the pointer is on something, and how much smaller it is while it is pressed.
    fn touched(&self, key: Key, paint: &Paint<'_>) -> (f32, f32) {
        let held = held(&self.hovers, key, paint.window);
        let time = paint.style.time();
        // A share that goes from one value to another, as a colour's alpha.
        let share = |fades: &Fades<Key>, on: bool, over: f64| {
            let to = black().opacity(if on { 1. } else { 0. });
            let over = if time.is_some() { over } else { 0. };
            let (now, moving) = fades.sample(key, to, time.unwrap_or_default(), over, OUT_QUAD);
            if moving {
                paint.window.request_animation_frame();
            }
            now.a
        };
        let hover = share(&self.hovers, held.hovered, HOVERS);
        let press = share(&self.presses, held.pressed && time.is_some(), PRESSES);
        (hover, 1. - 0.04 * press)
    }

    /// A round button. `on` is whether it is switched on, if it is one that can be.
    fn control(
        &self,
        key: Key,
        name: &'static str,
        sign: Glyph,
        on: bool,
        paint: &Paint<'_>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (hover, scale) = self.touched(key, paint);
        let has_focus = self.is_focused(key, paint.window);
        let whole = paint.em(if key == Key::Play { PLAY } else { CONTROL });
        // Everything about the middle, so that it gets smaller to there.
        let round = |side: Pixels| {
            let (side, edge) = (side * scale, (whole - side * scale) / 2.);
            div().absolute().left(edge).top(edge).size(side).rounded(side / 2.)
        };
        let ring =
            |side: Pixels, color, out: f32, width: f32| round(side).child(paint.ring(color, side / 2., out, width));
        let mut face = Vec::new();
        let (side, ink) = if key == Key::Play {
            let grey: Hsla = rgb(0x808080).into();
            face.push(round(whole).bg(paint.ink));
            if has_focus {
                face.push(ring(whole, paint.style.shell.accent[0], 0., 3.));
            } else if hover > 0. {
                face.push(ring(whole, grey.opacity(0.35 * hover), 0., 4.));
            }
            (paint.em(24.), if is_dark(paint.ink) { white() } else { black() })
        } else {
            if on {
                let inside = whole - paint.em(BORDER) * 2.;
                face.push(round(inside).bg(paint.side.opacity(0.14 - 0.04 * hover)));
                face.push(ring(inside, paint.side.opacity(0.55), -1., 1.));
            } else {
                face.push(round(whole).bg(paint.side.opacity(0.1 * hover)));
            }
            if has_focus {
                face.push(ring(whole, paint.side.opacity(0.8), -BORDER, BORDER));
            }
            (paint.em(16.), paint.ink)
        };
        // Adwaita has the star that is not filled fainter than its other icons.
        if key == Key::Like && !on {
            face.push(round(side).rounded_none().child(glyph(sign, side * scale, ink.opacity(0.45), STROKE)));
        }
        let icon = match key {
            Key::Play | Key::Repeat | Key::Like => morph("state", sign, side * scale, ink, STROKE, paint.style.time()),
            _ => glyph(sign, side * scale, ink, STROKE),
        };
        face.push(round(side).rounded_none().child(icon));
        self.pressable(key, name.into(), div().flex_none().size(whole), cx).children(face)
    }

    /// The cover, what plays, and whether that is liked.
    fn header(&self, shown: &Shown, paint: &Paint<'_>, cx: &mut Context<Self>) -> Div {
        let style = paint.style;
        let (side, scale) = (paint.em(COVER), paint.window.scale_factor());
        let picture = cover(&self.playing, &self.moving, side, scale, cx);
        let frames = Frames {
            side,
            radius: paint.em(12.),
            note: paint.em(40.),
            behind: paint.side.opacity(0.1),
            ink: paint.ink,
        };
        let name = if shown.name.is_empty() { words::OPEN_PLAYER.into() } else { words::open(&shown.name) };
        let (hover, _) = self.touched(Key::Cover, paint);
        let radius = paint.em(14.);
        let ring = match (self.is_focused(Key::Cover, paint.window), hover) {
            (true, _) => Some(paint.ring(paint.side.opacity(0.8), radius, -BORDER, BORDER)),
            (_, 0.) => None,
            (_, hover) => Some(paint.ring(style.shell.accent[0].opacity(hover), radius, 0., 2.)),
        };
        let cover = div().flex_none().size(paint.em(HEADER)).p(paint.em(BORDER)).rounded(radius);
        let cover = self.pressable(Key::Cover, name, cover, cx).child(framed(picture, frames, style)).children(ring);
        let like = shown.liked.map(|liked| {
            let (name, sign) = match liked {
                true => (words::LIKED, "starred-symbolic"),
                false => (words::NOT_LIKED, "non-starred-symbolic"),
            };
            self.control(Key::Like, name, Glyph::symbolic(Icon::Star, sign), liked, paint, cx)
        });
        let beside = if like.is_some() { 16. + CONTROL } else { 0. };
        let wide = paint.em(INSIDE - HEADER - 16. - beside);
        let labels = self.labels(shown, wide, paint);
        style
            .row()
            .flex_none()
            .h(paint.em(HEADER))
            .gap(paint.em(16.))
            .child(cover)
            .child(div().w(wide).child(labels))
            .children(like)
    }

    /// The title, the artist and the album, which come in with another track.
    fn labels(&self, shown: &Shown, wide: Pixels, paint: &Paint<'_>) -> AnyElement {
        let style = paint.style;
        let lines = TITLE.lines(&shown.title, wide, style, paint.window);
        let high = match lines {
            1 | 2 => TITLE.line(style) * lines as f32,
            _ => {
                let grid = style.shell.look.grid.scale();
                px((paint.em(TITLE_HIGH).as_f32() * grid).ceil() / grid)
            }
        };
        let title = TITLE.on(div(), style).h(high).line_clamp(2).text_ellipsis().child(shown.title.clone());
        let more = |text: Text, above: f32, label: &SharedString| {
            let line = text.on(div(), style).mt(paint.em(above)).h(text.line(style)).truncate();
            (!label.is_empty()).then(|| line.child(label.clone()))
        };
        let labels = div()
            .flex()
            .flex_col()
            .w(wide)
            .when(style.is_rtl(), |labels| labels.text_right())
            .child(title)
            .children(more(PLAIN, 3., &shown.artist))
            .children(more(ALBUM, 2., &shown.album).map(|album| album.opacity(SECOND)));
        if self.tracks == 0 || style.time().is_none() {
            return labels.into_any_element();
        }
        let comes = Animation::new(LABELS).with_easing(|t| bezier(OUT_QUAD, t));
        let first = 130. / 255.;
        labels
            .with_animation(("labels", self.tracks), comes, move |labels, t| labels.opacity(first + (1. - first) * t))
            .into_any_element()
    }

    /// The slider of the time.
    fn slider(&self, shown: &Shown, share: f32, paint: &Paint<'_>, cx: &Context<Self>) -> Div {
        let (wide, high, knob) = (paint.em(INSIDE - BORDER * 2.), paint.em(SEEK - BORDER * 2.), paint.em(KNOB));
        let rtl = paint.style.is_rtl();
        // With a handle the ends are where that is still whole.
        let end = if shown.can_seek { knob + (wide - knob * 2.) * share } else { wide * share };
        let accent = self.playing.read(cx).accent();
        let fill = tinted(accent, paint.ink, if is_dark(paint.ink) { 0.27 } else { 0.48 });
        let thick = paint.em(4.);
        let bar = |long: Pixels, color: Hsla| {
            let bar = div().absolute().top((high - thick) / 2.).w(long).h(thick).rounded(thick / 2.).bg(color);
            if rtl { bar.right_0() } else { bar.left_0() }
        };
        let handle = shown.can_seek.then(|| {
            let left = if rtl { wide - end } else { end } - knob;
            div().absolute().left(left).top(high / 2. - knob).size(knob * 2.).rounded(knob).bg(paint.ink)
        });
        let room = Rc::new(Cell::new(Bounds::default()));
        let share_at = move |room: Bounds<Pixels>, x: Pixels| {
            let from = if rtl { room.right() - x } else { x - room.left() };
            ((from - knob) / (room.size.width - knob * 2.)).clamp(0., 1.)
        };
        let (sheet, laid) = (cx.entity(), room.clone());
        let pointer = canvas(
            move |bounds, _, _| laid.set(bounds),
            move |bounds, (), window, _| {
                // Wherever the pointer goes while the button is down. A quick click ends before a frame that knows of it.
                let moved = sheet.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                    moved.update(cx, |sheet, cx| {
                        if let Some(drag) = &mut sheet.drag {
                            drag.share = share_at(bounds, event.position.x);
                            cx.notify();
                        }
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                    sheet.update(cx, |sheet, cx| sheet.drop_slider(cx));
                });
            },
        );
        let slider = div()
            .id("seek")
            .relative()
            .w(wide)
            .h(high)
            .role(if shown.can_seek { Name::Slider } else { Name::Meter })
            .aria_label(words::POSITION)
            .aria_numeric_value(f64::from(share * 100.).round())
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .child(bar(wide, paint.ink.opacity(0.24)))
            .child(bar(end, fill))
            .children(handle)
            .child(pointer.absolute().top_0().left_0().size_full());
        let slider = if shown.can_seek {
            slider
                .when_some(self.focus.get(&Key::Seek), |slider, handle| slider.track_focus(handle))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |sheet, event: &MouseDownEvent, _, cx| {
                        let share = share_at(room.get(), event.position.x);
                        sheet.drag = Some(Drag { track: sheet.tracks, share });
                        cx.notify();
                    }),
                )
                .on_scroll(cx.listener(|sheet, event: &ScrollEvent, _, cx| {
                    let lines = match event.delta {
                        ScrollDelta::Lines(lines) => lines.y,
                        ScrollDelta::Pixels(pixels) => pixels.y.as_f32() / 40.,
                    };
                    sheet.seek(sheet.at(cx).1 + lines * 0.02, cx);
                    cx.stop_propagation();
                }))
        } else {
            slider
        };
        let places = self.places.clone();
        let place = canvas(move |bounds, _, _| places.borrow_mut().push((Key::Seek, bounds)), |_, (), _, _| {});
        let has_focus = shown.can_seek && self.is_focused(Key::Seek, paint.window);
        let ring = has_focus.then(|| paint.ring(paint.side.opacity(0.8), paint.em(14.), -BORDER, BORDER));
        div()
            .relative()
            .flex_none()
            .mt(paint.em(6.))
            .h(paint.em(SEEK))
            .p(paint.em(BORDER))
            .children(shown.can_seek.then(|| place.absolute().top_0().left_0().size_full()))
            .child(slider)
            .children(ring)
    }

    /// The time, and which player it is of.
    fn times(&self, shown: &Shown, position: Duration, paint: &Paint<'_>, cx: &Context<Self>) -> Div {
        let style = paint.style;
        let figures = FontFeatures(vec![("tnum".to_owned(), 1)].into());
        let times = shown.length.map(|length| {
            let left = Duration::from_secs(seconds_left(length, position));
            let row = SMALL.on(style.row(), style).font_features(figures).absolute().size_full().justify_between();
            row.opacity(SECOND).child(clock(position)).child(format!("\u{2212}{}", clock(left)))
        });
        let row = div().relative().flex().flex_none().justify_center().h(paint.em(TIMES));
        let source = (!shown.sources.is_empty()).then(|| self.source(shown, paint, cx));
        row.children(times).children(source)
    }

    /// The button that shows which player it is, and opens the list of them.
    fn source(&self, shown: &Shown, paint: &Paint<'_>, cx: &Context<Self>) -> Stateful<Div> {
        let style = paint.style;
        let name = if shown.name.is_empty() { words::SOURCE.into() } else { shown.name.clone() };
        let (hover, _) = self.touched(Key::Source, paint);
        let radius = paint.em(12.);
        let arrow = match self.is_unfolded {
            true => Glyph::symbolic(Icon::ChevronUp, "pan-up-symbolic"),
            false => Glyph::symbolic(Icon::ChevronDown, "pan-down-symbolic"),
        };
        let icon = self.app(&shown.icon, 16., paint, cx);
        let ring = self.is_focused(Key::Source, paint.window);
        let ring = ring.then(|| paint.ring(paint.side.opacity(0.8), radius, -BORDER, BORDER));
        let line = SMALL
            .on(style.row(), style)
            .h_full()
            .max_w(paint.em(INSIDE - BESIDE * 2.))
            .px(paint.em(6. + BORDER))
            .gap(paint.em(4.))
            .child(icon)
            .child(div().min_w_0().truncate().child(name.clone()))
            .child(div().flex_none().child(glyph(arrow, paint.em(12.), paint.ink, STROKE)));
        let fill = div().absolute().top_0().left_0().size_full().rounded(radius).bg(paint.side.opacity(0.1 * hover));
        self.pressable(Key::Source, words::source(&name), div().h_full().opacity(SECOND), cx)
            .aria_expanded(self.is_unfolded)
            .child(fill)
            .child(line)
            .children(ring)
    }

    /// The icon of a player's app.
    fn app(&self, icon: &Option<SharedString>, side: f32, paint: &Paint<'_>, cx: &App) -> Div {
        let side = paint.em(side);
        let icon = match icon {
            Some(name) => AppIcon::new(name, side, paint.window, cx).draw().into_any_element(),
            None => glyph(NOTE, side, paint.ink, STROKE),
        };
        div().flex_none().size(side).child(icon)
    }

    fn controls(&self, shown: &Shown, paint: &Paint<'_>, cx: &Context<Self>) -> Div {
        let sign = |icon, name| Glyph::symbolic(icon, name);
        let shuffle = shown.shuffle.map(|on| {
            let name = if on { words::SHUFFLE_ON } else { words::SHUFFLE_OFF };
            self.control(Key::Shuffle, name, sign(Icon::Shuffle, "media-playlist-shuffle-symbolic"), on, paint, cx)
        });
        let repeat = shown.repeat.map(|repeat| {
            let all = sign(Icon::Repeat, "media-playlist-repeat-symbolic");
            let (name, icon) = match repeat {
                Repeat::Off => (words::REPEAT_OFF, all),
                Repeat::Playlist => (words::REPEAT_PLAYLIST, all),
                Repeat::Track => (words::REPEAT_TRACK, sign(Icon::Repeat1, "media-playlist-repeat-song-symbolic")),
            };
            self.control(Key::Repeat, name, icon, repeat != Repeat::Off, paint, cx)
        });
        let (play, play_icon) = match shown.is_playing {
            true => (words::PAUSE, sign(Icon::Pause, "media-playback-pause-symbolic")),
            false => (words::PLAY, sign(Icon::Play, "media-playback-start-symbolic")),
        };
        let back = sign(Icon::SkipBack, "media-skip-backward-symbolic");
        let forward = sign(Icon::SkipForward, "media-skip-forward-symbolic");
        // They keep their place when one is absent.
        let kept = |button: Option<Stateful<Div>>| div().flex_none().size(paint.em(CONTROL)).children(button);
        let row = paint.style.row().flex_none().justify_center().mt(paint.em(4.)).h(paint.em(PLAY)).gap(paint.em(12.));
        row.child(kept(shuffle))
            .child(self.control(Key::Previous, words::PREVIOUS, back, false, paint, cx))
            .child(self.control(Key::Play, play, play_icon, false, paint, cx))
            .child(self.control(Key::Next, words::NEXT, forward, false, paint, cx))
            .child(kept(repeat))
    }

    /// The button that has Cider ask the user, which waits while it does.
    fn connect(&self, asks: bool, paint: &Paint<'_>, cx: &Context<Self>) -> Div {
        let (hover, scale) = self.touched(Key::Connect, paint);
        let name = if asks { words::CONNECTING } else { words::CONNECT };
        let (wide, high) = (paint.em(INSIDE), paint.em(CONNECT.0));
        let radius = high * scale / 2.;
        let ring = self.is_focused(Key::Connect, paint.window);
        let ring = ring.then(|| paint.ring(paint.side.opacity(0.8), radius, -BORDER, BORDER));
        let face = Text::new(scale, FontWeight::NORMAL).on(paint.style.row(), paint.style);
        let face = face
            .absolute()
            .left(wide * (1. - scale) / 2.)
            .top(high * (1. - scale) / 2.)
            .w(wide * scale)
            .h(high * scale)
            .justify_center()
            .rounded(radius)
            .bg(paint.side.opacity(0.14 - 0.04 * hover))
            .child(name)
            .children(ring);
        let button = self.pressable(Key::Connect, name.into(), div().relative().size_full(), cx).child(face);
        div().flex_none().mt(paint.em(CONNECT.1)).h(high).child(button)
    }

    /// The list of the players.
    fn sources(&self, shown: &Shown, paint: &Paint<'_>, cx: &Context<Self>) -> Div {
        let all: f32 = ROWS.0 + ROWS.1 * shown.sources.len().saturating_sub(1) as f32;
        let (high, hidden) = (paint.em(list(shown.sources.len())), paint.em(all) - paint.em(list(shown.sources.len())));
        let past = -self.scroll.offset().y;
        let surface = paint.style.shell.surface;
        let shade = |top: bool| {
            let more = if top { past } else { hidden - past };
            let share = (more / paint.em(SHADE)).clamp(0., 1.);
            let (angle, over) = (if top { 180. } else { 0. }, div().absolute().left_0().w_full().h(paint.em(SHADE)));
            let over = if top { over.top_0() } else { over.bottom_0() };
            let ends = [linear_color_stop(surface, 0.), linear_color_stop(surface.opacity(0.), 1.)];
            (share > 0.).then(|| over.opacity(share).bg(linear_gradient(angle, ends[0], ends[1])))
        };
        let rows = shown.sources.iter().enumerate().map(|(row, source)| self.choice(row, source, paint, cx));
        let rows = div()
            .id("sources")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .children(rows);
        div().relative().flex_none().mt(paint.em(4.)).h(high).child(rows).children(shade(true)).children(shade(false))
    }

    fn choice(&self, row: usize, source: &Source, paint: &Paint<'_>, cx: &Context<Self>) -> Stateful<Div> {
        let (style, key) = (paint.style, Key::Row(row));
        let (hover, _) = self.touched(key, paint);
        let radius = paint.em(14.);
        let ring = self.is_focused(key, paint.window);
        let ring = ring.then(|| paint.ring(paint.side.opacity(0.8), radius, -BORDER, BORDER));
        let icon = |icon, name| glyph(Glyph::symbolic(icon, name), paint.em(16.), paint.ink, STROKE);
        let mark = source.is_selected.then(|| icon(Icon::Check, "object-select-symbolic"));
        let plays = source
            .is_playing
            .then(|| div().flex_none().size(paint.em(16.)).child(icon(Icon::Play, "media-playback-start-symbolic")));
        let is_player = source.bus_name.is_some();
        let track = is_player.then(|| TRACK.on(div(), style).opacity(SECOND).truncate().child(source.title.clone()));
        let labels = PLAIN.on(div(), style).flex_1().min_w_0().when(style.is_rtl(), |labels| labels.text_right());
        let labels = labels.child(div().truncate().child(source.name.clone())).children(track);
        let line = style
            .row()
            .size_full()
            .px(paint.em(10. + BORDER))
            .gap(paint.em(8.))
            .child(div().flex_none().size(paint.em(16.)).children(mark))
            .children(is_player.then(|| self.app(&source.icon, 24., paint, cx)))
            .child(labels)
            .children(plays);
        let high = paint.em(if row == 0 { ROWS.0 } else { ROWS.1 });
        let element = div().flex_none().w_full().h(high).rounded(radius).bg(paint.side.opacity(0.1 * hover));
        self.pressable(
            key,
            words::choice(&source.name, &source.title, source.is_playing, source.is_selected),
            element,
            cx,
        )
        .child(line)
        .children(ring)
    }
}

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let wanted = self.size(&style);
        let room = window.viewport_size();
        let visible = size(wanted.width.min(room.width), wanted.height.min(room.height));
        let frame = (visible != room).then_some(visible);
        if let Some(surface) = self.surface.as_ref().filter(|_| frame != self.frame) {
            if let Some(size) = frame {
                let rect = Bounds { origin: point(px(0.), px(0.)), size };
                let part = Part::new(Kind::Frame, Driver::Track, Size::default(), vec![(0, Stop::picture(rect))]);
                parts::set(surface.role(), &[part]);
            } else {
                surface.role().clear_parts();
            }
            self.frame = frame;
        }
        self.places.borrow_mut().clear();
        let ink = style.shell.text;
        let paint = Paint { style: &style, window, ink, side: if is_dark(ink) { black() } else { white() } };
        let all = div()
            .id(NAME)
            .role(Name::Group)
            .aria_label(words::NOW_PLAYING)
            .track_focus(&self.all)
            .capture_key_down(cx.listener(|sheet, _, _, cx| {
                if !std::mem::replace(&mut sheet.by_key, true) {
                    cx.notify();
                }
            }))
            .capture_any_mouse_down(cx.listener(|sheet, _, _, cx| {
                if std::mem::take(&mut sheet.by_key) {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|sheet, event, window, cx| sheet.key(event, window, cx)))
            .relative()
            .w(visible.width)
            .h(visible.height)
            .rounded(paint.em(RADIUS))
            .bg(style.shell.surface)
            .text_color(ink)
            .cursor_default();
        let Some(shown) = self.shown.clone() else { return all };
        self.dots = paint.em(INSIDE - BORDER * 2.).as_f32() * window.scale_factor();
        self.marks = self.marks(cx);
        let (position, share) = self.at(cx);
        let content = div()
            .flex()
            .flex_col()
            .size_full()
            .p(paint.em(PADDING))
            .child(self.header(&shown, &paint, cx))
            .children(shown.length.map(|_| self.slider(&shown, share, &paint, cx)))
            .child(self.times(&shown, position, &paint, cx))
            .child(self.controls(&shown, &paint, cx))
            .children(shown.connects.map(|asks| self.connect(asks, &paint, cx)))
            .children(self.is_unfolded.then(|| self.sources(&shown, &paint, cx)));
        all.child(content).child(paint.ring(style.shell.border, paint.em(RADIUS), -1., 1.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The places of `docs/design/now-playing/geometry.json`.
    #[test]
    fn the_arrows_go_where_the_extension_goes() {
        let at = |x: f32, y: f32, wide: f32, high: f32| Bounds {
            origin: point(px(x), px(y)),
            size: size(px(wide), px(high)),
        };
        let places = [
            (Key::Cover, at(19., 19., 116., 116.)),
            (Key::Like, at(307., 57., 40., 40.)),
            (Key::Seek, at(19., 141., 328., 28.)),
            (Key::Source, at(141., 169., 84., 24.)),
            (Key::Shuffle, at(53., 203., 40., 40.)),
            (Key::Previous, at(105., 203., 40., 40.)),
            (Key::Play, at(157., 197., 52., 52.)),
            (Key::Next, at(221., 203., 40., 40.)),
            (Key::Repeat, at(273., 203., 40., 40.)),
        ];
        let go = |from, way| nearest(&places, from, way);
        let mut down = vec![Key::Cover];
        for _ in 0..4 {
            down.push(go(down[down.len() - 1], Way::Down).unwrap());
        }
        assert_eq!(down, [Key::Cover, Key::Seek, Key::Source, Key::Play, Key::Cover]);
        assert_eq!(go(Key::Cover, Way::Right), Some(Key::Like));
        assert_eq!(go(Key::Like, Way::Down), Some(Key::Seek));
        assert_eq!(go(Key::Repeat, Way::Up), Some(Key::Source));
        assert_eq!(go(Key::Source, Way::Right), None);
        assert_eq!(go(Key::Play, Way::Left), Some(Key::Previous));
        assert_eq!(go(Key::Shuffle, Way::Left), None);
        assert_eq!(go(Key::Cover, Way::Up), None);
    }
}
