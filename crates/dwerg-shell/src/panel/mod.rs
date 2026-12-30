//! The top bar.

mod drives;
mod items;
mod notch;
mod pieces;
mod plugins;
mod seat;
mod time;
mod tray;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_services::audio::{Level, Way};
use dwerg_settings::{Bar, BarDisplays, BarHide, BarLockKeys, Either, Settings};
use dwerg_ui::{
    bar::{MARGIN, OPEN},
    dots::Dots,
    gpui::{
        AnyElement, App, AppContext, Bounds, ClickEvent, Context, DisplayId, Div, Entity, EventEmitter, FocusHandle,
        Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseMoveEvent, ParentElement, Pixels, Render,
        Role as Name, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, StyledImage, Window,
        canvas, div, fill, point, prelude::FluentBuilder, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Fades, Glyph, ease::OUT_QUAD, fade::Held, glyph, selection::Slide};
use nd_icons::Icon;
use notch::{INSET, Notch};
use pieces::{Is, Pieces};

pub use drives::Drives;
pub use items::{Item, Items};
pub(crate) use seat::Seats;
pub use time::Clock;
use time::Time;
pub use tray::Tray;
use tray::{Face, Seat as TraySeat, split};

use crate::{
    background::Background,
    chimes::Chimes,
    focus,
    held::{follow, held},
    light::Light,
    look::Look,
    machine::Machine,
    model::{Desktop, LockKeys, Overview, Seen},
    notifications::{LIST, Notifications},
    now_playing::{self, Ground, NowPlaying, Seat},
    osd,
    parts::{self, Part},
    picture,
    privacy::{InUse, Privacy},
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
    plugins: SharedString,
    broker: plugins::Broker,
    pub(crate) seats: Seats,
    pub(crate) request_headphones: Option<bool>,
    pub(crate) showing_headphones: Option<String>,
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
    /// The desktop's own sounds.
    pub chimes: Entity<Chimes>,
    /// The light of the built-in display.
    pub light: Entity<Light>,
    /// What apps use of the camera, the microphone and the location.
    pub privacy: Entity<Privacy>,
    /// The notifications.
    pub notices: Entity<Notifications>,
    /// What plays.
    pub playing: Entity<NowPlaying>,
    /// The icons of apps.
    pub tray: Entity<Tray>,
    /// The drives that can be taken out.
    pub drives: Entity<Drives>,
    /// The apps without a window.
    pub background: Entity<Background>,
}

#[derive(PartialEq)]
struct HeadphoneButton {
    name: String,
    low: Option<u8>,
    model: String,
}

impl HeadphoneButton {
    fn draw(&self, style: &Style, ink: Hsla) -> Div {
        let source = (self.model.clone(), ink.l >= 0.5);
        let side = style.em(16.);
        let icon = dwerg_ui::gpui::img(move |window: &mut Window, cx: &mut App| {
            window.use_asset::<quick::Silhouette>(&source, cx)
        })
        .size(side)
        .with_fallback(move || {
            glyph(Glyph::symbolic(Icon::Volume2, "audio-headphones-symbolic"), side, ink, nd_adwaita::button::STROKE)
        });
        style.bar_icons([], ink).child(div().px(style.em(4.)).child(icon))
    }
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

    fn headset(&self, cx: &App) -> Option<HeadphoneButton> {
        let known = self.machine.read(cx).known();
        let set = quick::connected(known, self.status.read(cx).showing_headphones.as_deref())?;
        let device = known.bluetooth.devices.iter().find(|it| it.path == set.path)?;
        let low = [set.left, set.right, set.single, set.case]
            .into_iter()
            .flatten()
            .map(|level| level.percent)
            .min()
            .or_else(|| device.battery.map(|b| b.as_percent().round() as u8))
            .filter(|n| *n <= 20);
        Some(HeadphoneButton { name: device.alias.to_string(), low, model: set.model.clone() })
    }

    /// How full the battery is, if the user wants that in the bar.
    fn charge(&self, bar: &Bar, cx: &App) -> Option<u8> {
        let battery = self.machine.read(cx).known().battery.filter(|_| bar.battery_percentage)?;
        Some(battery.charge)
    }

    /// Until when the user keeps the machine awake, in words.
    pub(crate) fn awake_until(&self, cx: &App) -> Option<SharedString> {
        let until = self.desktop.read(cx).awake?;
        Some(until.map_or(words::UNTIL_TURNED_OFF.into(), |until| {
            words::until(&self.clock.read(cx).after(until.saturating_duration_since(Instant::now())))
        }))
    }
}

/// A secondary click on the workspace indicator opens its names in Settings.
pub(crate) struct EditWorkspaceNames;
impl EventEmitter<EditWorkspaceNames> for Panel {}

/// The bar of one display.
pub struct Panel {
    shown: Shown,
    display: DisplayId,
    seen: Seen,
    /// Whether the overview is on its way.
    moving: bool,
    news: News,
    live: crate::live::Compact,
    live_room: Pixels,
    live_level: u8,
    live_growth: Option<Instant>,
    live_hover: Option<dwerg_ui::gpui::Task<()>>,
    live_retry: Option<dwerg_ui::gpui::Task<()>>,
    live_title: Option<Surface>,
    live_motion: crate::live::RingMotion,
    /// Of the machine, and whether what opens from them is open here.
    icons: (Vec<Glyph>, bool),
    headset: Option<HeadphoneButton>,
    headset_open: bool,
    /// How full the battery is, when the bar is to say so.
    charge: Option<u8>,
    plugins: SharedString,
    /// What the user has set.
    bar: Bar,
    /// What the workspaces are called, from the first one on.
    names: Vec<String>,
    together: bool,
    notch: Option<Notch>,
    playing: Option<Playing>,
    /// The time and the state of the system. GPUI draws a window for each change of an entity that it was drawn from, so
    /// these are kept here for a bar that rests.
    time: Time,
    in_use: InUse,
    /// Whether the screen is shared.
    is_shared: bool,
    /// What the stop of that says.
    stops: &'static str,
    recording: bool,
    /// The icons of apps, as [`Tray::faces`] has them, and the button here whose menu is open.
    faces: Vec<Face>,
    hangs: Option<Item>,
    /// Whether there is a drive that can be taken out, and whether their menu is open here.
    drives: (bool, bool),
    /// How many of them there is room for, once the bar was laid out.
    room: Option<usize>,
    /// Whether the compositor says that it can be seen, or soon can.
    is_seen: bool,
    /// Whether its display is to have no bar. Nothing is drawn for a change then, and a screen reader hears nothing of it.
    rests: bool,
    /// The signs that are all that is seen of it, whether the screen is shared and what is used.
    signs: Option<(bool, bool, InUse)>,
    items: Items,
    /// Of each item in each ink.
    fades: Fades<(Item, Ink)>,
    /// Separate groups keep the highlight from crossing empty space or the notch.
    highlights: [[Rc<RefCell<Highlight>>; 4]; 2],
    focus: HashMap<Item, FocusHandle>,
    /// Whether it has the keyboard.
    keyboard: bool,
    surface: Option<Surface>,
    stepped: Option<Instant>,
    noise_step: Option<Instant>,
    wheel_lines: f32,
    /// A motion can deliver many events before the compositor acknowledges a popup.
    entered: Option<Item>,
    pending_menu: Option<Item>,
    /// The workspaces in view with the overview closed and with it open, see [`Pieces::views`].
    views: [usize; 2],
    places: Places,
    /// What it is cut into since its last commit.
    parts: Vec<Part>,
}

/// The same spring as the dash, sampled after layout so the buttons themselves stay put.
#[derive(Default)]
struct Highlight {
    under: Option<(Item, Bounds<Pixels>, Hsla)>,
    slide: Slide,
    fade: Fades<()>,
}

impl Highlight {
    fn draw(&mut self, target: Option<(Item, Bounds<Pixels>, Hsla)>, time: Option<f64>, window: &mut Window) {
        let before = self.under;
        self.under = target.or(before);
        let Some((item, bounds, ink)) = self.under else { return };
        let now = time.unwrap_or_default();
        let hidden = Hsla { a: 0., ..ink };
        if before.is_none() {
            self.fade.sample((), hidden, now, 0., OUT_QUAD);
        }
        let to = if target.is_some() { ink } else { hidden };
        let (color, fades) = self.fade.sample((), to, now, time.map_or(0., |_| FADE), OUT_QUAD);
        let travels = before.is_some_and(|(previous, ..)| previous != item);
        let bounds = self.slide.sample(bounds, now, time.is_none(), travels);
        if fades || self.slide.moving(now) {
            window.request_animation_frame();
        } else if target.is_none() {
            *self = Self::default();
            return;
        }
        window.paint_quad(fill(bounds, color).corner_radii(bounds.size.height / 2.));
    }
}

/// Where the compositor draws something, once that is laid out.
#[derive(Clone, Default)]
struct Places {
    live_ring: crate::live::RingPosition,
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
    /// The buttons of the icons of apps.
    tray: Rc<RefCell<HashMap<Item, Bounds<Pixels>>>>,
    /// That the screen is shared, and what else apps use.
    signs: [Rc<Cell<Option<Bounds<Pixels>>>>; 3],
    /// How wide what is in each of the bar's lists is.
    wide: Rc<Cell<[Pixels; 4]>>,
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
    let panel = cx.new(|cx| Panel::new(shown, display, settings, cx));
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
    fn new(shown: Shown, display: DisplayId, settings: &Settings, cx: &mut Context<Self>) -> Self {
        cx.observe(&shown.desktop, |panel, desktop, cx| {
            panel.look_at_machine(cx);
            let desktop = desktop.read(cx);
            let (seen, moving) = (desktop.seen(panel.display, cx), desktop.moving);
            let look = Look::of(cx);
            // Only what is cut in other pieces for a motion is drawn again when that ends.
            let cuts = moving != panel.moving && panel.has_two_inks(look);
            let before = (panel.seen.clone(), panel.views, panel.is_shared, panel.recording, panel.stops);
            panel.is_shared = !desktop.shares.is_empty();
            panel.stops = desktop.stop_label();
            panel.recording = desktop.recording.is_some();
            panel.see(seen, moving);
            let same = before == (panel.seen.clone(), panel.views, panel.is_shared, panel.recording, panel.stops)
                && panel.rests == panel.is_to_rest(cx);
            if !cuts && same {
                return;
            }
            // In the overview the search entry goes before it.
            if panel.keyboard && panel.seen.overview != Overview::Closed {
                panel.set_keyboard(false, cx);
            }
            panel.keep_focus(panel.all(), cx);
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
        cx.observe(&shown.privacy, |panel, privacy, cx| {
            panel.in_use = privacy.read(cx).said();
            panel.draw(cx);
        })
        .detach();
        cx.observe(&shown.notices, |panel, notices, cx| {
            let news = News::new(notices.read(cx), |on| panel.is_here(on, cx));
            if panel.news != news {
                panel.news = news;
                panel.draw(cx);
            }
        })
        .detach();
        let activities = shown.notices.read(cx).live.clone();
        let closed = activities.downgrade();
        cx.on_release(move |panel, cx| {
            panel.hide_live_title(cx);
            closed.update(cx, |live, cx| live.bar_seen(panel.display, false, cx)).ok();
        })
        .detach();
        cx.observe(&activities, |panel, live, cx| {
            let compact = &live.read(cx).compact;
            if panel.live != *compact && panel.items.all().any(|item| item == Item::Live) {
                let dismiss = compact.title != panel.live.title || compact.open.is_some();
                panel.live = compact.clone();
                if dismiss {
                    panel.hide_live_title(cx);
                }
                panel.update_live_level(&panel.style(Look::of(cx)), cx);
                panel.keep_focus(panel.all(), cx);
                panel.draw(cx);
            }
        })
        .detach();
        cx.observe(&shown.playing, |panel, playing, cx| {
            let playing = Playing::new(playing.read(cx), |on| panel.is_here(on, cx));
            if panel.playing != playing {
                panel.playing = playing;
                panel.keep_focus(panel.all(), cx);
                panel.draw(cx);
            }
        })
        .detach();
        cx.observe(&shown.tray, |panel, tray, cx| {
            let tray = tray.read(cx);
            let hangs = tray.open_on(panel.display).filter(|_| tray.popup.read(cx).opened);
            if panel.hangs == hangs && panel.faces == tray.faces() {
                return;
            }
            let faces = tray.faces().to_vec();
            panel.change(cx, |panel| (panel.faces, panel.hangs) = (faces, hangs));
        })
        .detach();
        let bar = settings.bar.clone();
        cx.observe(&shown.drives, |panel, drives, cx| {
            let drives = drives.read(cx);
            let now = (drives.are_there(), drives.is_open_on(panel.display) && drives.popup.read(cx).opened);
            if panel.drives != now {
                panel.change(cx, |panel| panel.drives = now);
            }
        })
        .detach();
        let items = Items::new(&bar, false);
        let desktop = shown.desktop.read(cx);
        let (seen, moving) = (desktop.seen(display, cx), desktop.moving);
        let (is_shared, stops) = (!desktop.shares.is_empty(), desktop.stop_label());
        let recording = desktop.recording.is_some();
        let news = News::new(shown.notices.read(cx), |on| on == display);
        let playing = Playing::new(shown.playing.read(cx), |on| on == display);
        let (time, icons) = (shown.clock.read(cx).time.clone(), (shown.icons(cx), false));
        let charge = shown.charge(&bar, cx);
        let faces = shown.tray.read(cx).faces().to_vec();
        let in_use = shown.privacy.read(cx).said();
        let shown_drives = shown.drives.read(cx).are_there();
        let mut panel = Self {
            headset: shown.headset(cx),
            headset_open: false,
            plugins: shown.status.read(cx).plugins.clone(),
            shown,
            display,
            seen: Seen::default(),
            moving: false,
            news,
            live: activities.read(cx).compact.clone(),
            live_room: px(0.),
            live_level: 0,
            live_growth: None,
            live_hover: None,
            live_retry: None,
            live_title: None,
            live_motion: Default::default(),
            icons,
            charge,
            bar,
            names: settings.workspaces.names.clone(),
            together: settings.workspaces.displays == dwerg_settings::Workspread::Together,
            notch: None,
            playing,
            time,
            in_use,
            is_shared,
            stops,
            recording,
            faces,
            hangs: None,
            drives: (shown_drives, false),
            room: None,
            is_seen: false,
            rests: false,
            signs: None,
            items,
            fades: Fades::default(),
            highlights: Default::default(),
            focus: HashMap::new(),
            keyboard: false,
            surface: None,
            stepped: None,
            noise_step: None,
            wheel_lines: 0.,
            entered: None,
            pending_menu: None,
            views: [0; 2],
            places: Places::default(),
            parts: Vec::new(),
        };
        panel.see(seen, moving);
        panel.make_focus(&[], cx);
        panel
    }

    fn look_at_machine(&mut self, cx: &mut Context<Self>) {
        let is_open = self.shown.status.read(cx).seats.open_on().is_some_and(|on| self.is_here(on, cx));
        let headset = self.shown.headset(cx);
        let headset_open = is_open && headset.is_some() && self.shown.status.read(cx).showing_headphones.is_some();
        let icons = (self.shown.icons(cx), is_open && !headset_open);
        if self.headset != headset || self.headset_open != headset_open {
            self.change(cx, |panel| {
                panel.headset = headset;
                panel.headset_open = headset_open;
            });
        }
        let charge = self.shown.charge(&self.bar, cx);
        let plugins = &self.shown.status.read(cx).plugins;
        if self.icons != icons || self.charge != charge || &self.plugins != plugins {
            self.plugins = plugins.clone();
            (self.icons, self.charge) = (icons, charge);
            self.draw(cx);
        }
    }

    /// Whether what opens from a bar on that display opens from this one. Where only the primary display has a bar, it is
    /// this one for all of them.
    fn is_here(&self, on: DisplayId, cx: &App) -> bool {
        let is_primary = || self.shown.desktop.read(cx).primary(cx) == Some(self.display);
        on == self.display || self.bar.displays == BarDisplays::Primary && is_primary()
    }

    /// The items that a list has now, with those of the apps.
    fn list(&self, items: &[Item]) -> Vec<Item> {
        let (count, more) = split(self.faces.len(), &self.bar, self.room);
        let apps = self.faces.iter().take(count).map(|face| Item::App(face.id));
        let tray: Vec<_> = more.then_some(Item::Others).into_iter().chain(apps).collect();
        let of = |item: &Item| match item {
            Item::Tray => tray.clone(),
            Item::Status if self.headset.is_some() => vec![Item::Headphones, Item::Status],
            _ => vec![*item],
        };
        items.iter().flat_map(of).collect()
    }

    /// All that the keyboard goes through.
    fn all(&self) -> Vec<Item> {
        let is_button = |item: &Item| !matches!(item, Item::Plugins | Item::LockKeys | Item::Privacy);
        self.list(&self.items.all().filter(is_button).collect::<Vec<_>>())
    }

    /// Changes which items there are.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let before = self.all();
        change(self);
        self.make_focus(&before, cx);
        self.keep_focus(before, cx);
        self.draw(cx);
    }

    /// Has every item able to have the keyboard, and those that were there `before` until it has gone on from them.
    fn make_focus(&mut self, before: &[Item], cx: &App) {
        let all = self.all();
        self.focus.retain(|item, _| all.contains(item) || before.contains(item));
        for item in all {
            self.focus.entry(item).or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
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
                let live = self.shown.notices.read(cx).live.clone();
                live.update(cx, |live, cx| live.bar_seen(self.display, seen, cx));
                self.draw(cx);
            }
            SurfaceEvent::Update(serial) => {
                self.surface.iter().for_each(|surface| surface.ready(serial));
                cx.notify();
            }
            _ => {}
        }
    }

    /// Draws a change, unless it rests. Behind the lock it goes on, but for a bar that hides, which is drawn when it comes, or for its
    /// signs.
    fn draw(&mut self, cx: &mut Context<Self>) {
        let rests = self.is_to_rest(cx);
        if self.pending_menu.is_some_and(|item| self.open_here(item)) {
            self.pending_menu = None;
            if !rests
                && !self.keyboard
                && let Some(item) = self.entered
            {
                self.browse(item, cx);
            }
        }
        let signs = !rests && !self.is_seen && self.bar.hide != BarHide::Never;
        let signs = signs.then_some((self.is_shared, self.recording, self.in_use));
        let rested = std::mem::replace(&mut self.rests, rests);
        let before = std::mem::replace(&mut self.signs, signs);
        if rested && rests || signs.is_some() && signs == before {
            return;
        }
        if rests {
            self.hide_live_title(cx);
        }
        if rests && self.keyboard {
            self.set_keyboard(false, cx);
        }
        if rested != rests {
            self.keep_buffers(!rests, cx);
        }
        cx.notify();
    }

    fn is_to_rest(&self, cx: &App) -> bool {
        let belongs = || {
            let primary = self.shown.desktop.read(cx).primary(cx);
            self.bar.displays == BarDisplays::All || primary.is_none_or(|primary| primary == self.display)
        };
        !self.is_seen && (self.bar.hide != BarHide::Never && !self.has_sign() || !belongs())
    }

    /// Whether it says that somebody sees, hears or finds the user, which is seen without the bar as well.
    fn has_sign(&self) -> bool {
        self.is_shared || self.recording || self.in_use != InUse::default()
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
        let mut style = look.bar(self.notch.is_some()).clone();
        if self.notch.is_some() {
            style.bar.fill = dwerg_ui::gpui::black();
        }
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
    pub fn set(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        self.bar.clone_from(&settings.bar);
        self.names.clone_from(&settings.workspaces.names);
        self.together = settings.workspaces.displays == dwerg_settings::Workspread::Together;
        self.charge = self.shown.charge(&self.bar, cx);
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
        if self.keyboard && items != self.items {
            self.set_keyboard(false, cx);
        }
        (self.items, self.room) = (items, None);
        self.live = self.shown.notices.read(cx).live.read(cx).compact.clone();
        self.make_focus(&[], cx);
        self.signs = None;
        self.draw(cx);
        let Some(surface) = self.surface.clone() else { return };
        let panel = cx.entity();
        cx.defer(move |cx| {
            let height = panel.read(cx).height(cx);
            let done = surface.window().update(cx, |_, window, cx| {
                let wanted = crate::surface::viewport(size(window.viewport_size().width, height));
                if surface.asked().height == wanted.height {
                    return;
                }
                // How wide the display is comes with the first size.
                if by_notch || wanted.width <= px(1.) {
                    surface.ask_height(height, by_notch, cx);
                } else {
                    surface.fit(window, wanted);
                }
            });
            if let Err(error) = done {
                tracing::debug!("the bar went with its display: {error}");
            }
        });
    }

    /// Takes the keyboard and begins at the first item. Escape and a click let go of it.
    pub fn take_keyboard(&mut self, cx: &mut Context<Self>) {
        let first =
            self.all().into_iter().find(|item| self.shows(*item)).and_then(|item| self.focus.get(&item)).cloned();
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
            Item::Live => self.live_level > 0,
            Item::Drives => self.drives.0,
            Item::Headphones => self.headset.is_some(),
            Item::Sharing => self.is_shared,
            Item::Recording => self.recording,
            Item::App(_) | Item::Others => self.all().contains(&item),
            _ => true,
        }
    }

    /// Has the keyboard go on to a neighbour of an item that has nothing to show any more, of these.
    fn keep_focus(&self, all: Vec<Item>, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.clone().filter(|_| self.keyboard) else { return };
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

    fn open_here(&self, item: Item) -> bool {
        match item {
            Item::Clock | Item::Date | Item::Time => self.news.is_open,
            Item::NowPlaying => self.playing.as_ref().is_some_and(|playing| playing.is_open),
            Item::Status => self.icons.1,
            Item::Headphones => self.headset_open,
            Item::Live => self.live.open == Some(self.display),
            Item::Drives => self.drives.1,
            _ => self.hangs == Some(item),
        }
    }

    /// Follow the pointer only between menus on this bar. An app icon can launch an app, and
    /// pressing the sharing indicator would stop a share. Those always take a real press.
    fn enter(&mut self, item: Item, event: &MouseMoveEvent, cx: &mut App) {
        if event.pressed_button.is_some() || self.keyboard || self.rests {
            self.entered = None;
            return;
        }
        if self.entered.replace(item) != Some(item) && self.pending_menu.is_none() {
            self.browse(item, cx);
        }
    }

    fn browse(&mut self, item: Item, cx: &mut App) {
        if item == Item::Live || !self.all().contains(&item) {
            return;
        }
        const MENUS: [Item; 7] =
            [Item::Clock, Item::Live, Item::Headphones, Item::Status, Item::NowPlaying, Item::Drives, Item::Others];
        let menu = if matches!(item, Item::Date | Item::Time) { Item::Clock } else { item };
        let browsing = self.hangs.is_some() || MENUS.into_iter().any(|button| self.open_here(button));
        if MENUS.contains(&menu) && !self.open_here(menu) && browsing {
            self.pending_menu = Some(menu);
            self.press(item, false, cx);
        }
    }

    fn hide_live_title(&mut self, cx: &mut App) {
        self.live_hover = None;
        if let Some(title) = self.live_title.take() {
            title.window().update(cx, |_, window, _| window.remove_window()).ok();
        }
    }

    pub(crate) fn show_live(&self, cx: &mut App) {
        let Some(seat) = self.seat_of(Item::Live, true) else { return };
        let under = crate::popup::Under { bar: seat.bar, display: seat.display, rect: seat.rect };
        let live = self.shown.notices.read(cx).live.clone();
        live.update(cx, |live, cx| live.toggle(under, cx));
    }

    /// Does what a click on the item does.
    fn press(&self, item: Item, by_key: bool, cx: &mut App) {
        if matches!(item, Item::Clock | Item::Date | Item::Time) {
            self.shown.notices.update(cx, |notices, _| notices.seats.press(self.display));
        }
        if item == Item::NowPlaying {
            self.shown.playing.update(cx, |playing, _| playing.pressed(self.display, by_key));
        }
        if matches!(item, Item::Status | Item::Headphones) {
            let switch = (self.icons.1 || self.headset_open) && !self.open_here(item);
            self.shown.status.update(cx, |status, cx| {
                if !switch {
                    status.seats.press(self.display);
                }
                status.request_headphones = Some(item == Item::Headphones);
                cx.notify();
            });
            if switch {
                return;
            }
        }
        if item == Item::Live {
            return self.show_live(cx);
        }
        if item == Item::Input && self.shown.desktop.read(cx).sources.available() {
            if let Some(seat) = self.seat_of(item, by_key) {
                let under = crate::popup::Under { bar: seat.bar, display: seat.display, rect: seat.rect };
                crate::a11y::menu(seat.desktop, under, by_key, cx);
            }
            return;
        }
        if item == Item::Drives {
            if let Some(seat) = self.seat_of(item, by_key) {
                self.shown.drives.update(cx, |drives, cx| drives.press(seat, cx));
            }
            return;
        }
        if let Some(seat) = self.seat_of(item, by_key) {
            return self.shown.tray.update(cx, |tray, cx| match item {
                Item::App(id) => tray.press(id, seat, cx),
                _ => {
                    let (count, _) = split(self.faces.len(), &self.bar, self.room);
                    tray.open_others(self.faces[count..].iter().map(|face| face.id).collect(), seat, cx);
                }
            });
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
            Item::Status | Item::Headphones => desktop.toggle(quick::NAME),
            Item::Sharing => desktop.end_shares(),
            Item::Recording => {
                if let Some(stop) = &desktop.recording {
                    stop.store(true, std::sync::atomic::Ordering::Release);
                }
            }
            Item::Live
            | Item::Drives
            | Item::Plugins
            | Item::LockKeys
            | Item::Privacy
            | Item::Tray
            | Item::App(_)
            | Item::Others => {}
        }
    }

    /// Where the menu of an item of the tray hangs.
    fn seat_of(&self, item: Item, by_key: bool) -> Option<TraySeat> {
        let rect = *self.places.tray.borrow().get(&item)?;
        let (bar, desktop) = (self.surface.clone()?, self.shown.desktop.clone());
        Some(TraySeat { bar, display: self.display, item, rect, by_key, desktop })
    }

    /// Opens the menu of an app's icon. False for an item that has none.
    fn open_menu(&self, item: Item, by_key: bool, cx: &mut App) -> bool {
        let (Item::App(id), Some(seat)) = (item, self.seat_of(item, by_key)) else { return false };
        self.shown.tray.update(cx, |tray, cx| tray.open_menu(id, seat, cx));
        true
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &Context<Self>) {
        let by = match event.delta {
            ScrollDelta::Lines(lines) => lines.y + lines.x,
            ScrollDelta::Pixels(pixels) => (pixels.y + pixels.x).as_f32(),
        };
        let waits = self.stepped.is_some_and(|last| last.elapsed() < STEP);
        let Some(output) = self.seen.output.filter(|_| by != 0. && !waits) else { return };
        self.stepped = Some(Instant::now());
        self.shown.desktop.read(cx).step(output, if by < 0. { 1 } else { -1 }, self.together);
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let key = &*event.keystroke.key;
        let at = self.focus.iter().find(|(_, handle)| handle.is_focused(window)).map(|(item, _)| *item);
        let opens_menu = matches!(key, "down" | "menu") || key == "f10" && event.keystroke.modifiers.shift;
        if key == "escape" {
            self.set_keyboard(false, cx);
        } else if key == "down" && matches!(at, Some(Item::Live | Item::NowPlaying | Item::Others | Item::Drives)) {
            at.into_iter().for_each(|item| self.press(item, true, cx));
        } else if opens_menu && at.is_some_and(|item| self.open_menu(item, true, cx)) {
        } else if !focus::step(event, rtl, window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    /// An item with its name, or nothing while it has nothing to show.
    fn item(
        &self,
        item: Item,
        drawn: Ink,
        style: &Style,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, Option<Hsla>)> {
        let ink = match drawn {
            Ink::Desktop => style.bar.ink,
            Ink::Overview => Look::of(cx).overview.bar.ink,
        };
        let news = self.news.has_some.then_some(ink);
        let spoken = |clock: SharedString| if news.is_some() { words::with_news(&clock) } else { clock };
        let (name, content): (SharedString, AnyElement) = match item {
            Item::Live => {
                let position = (drawn == Ink::Desktop && !self.moving).then(|| self.places.live_ring.clone());
                let content = self.live.draw(self.live_level, style, ink, position)?;
                (self.live.title.clone(), content.into_any_element())
            }
            Item::Plugins => {
                if self.plugins.is_empty() {
                    return None;
                }
                let text = style.bar_text(self.plugins.clone()).max_w(style.em(200.)).truncate();
                let text = style.text(text, Type::Title).text_color(ink);
                return Some((self.sign(item, drawn, self.plugins.clone(), text), None));
            }
            Item::LockKeys => {
                if let Some((short, name)) = &self.seen.sticky {
                    let keys = style.text(style.bar_text(short.clone()), Type::Title).text_color(ink);
                    return Some((self.sign(item, drawn, name.clone(), keys), None));
                }
                let LockKeys { caps, num } = self.seen.lock_keys;
                let num = num && self.bar.lock_keys == BarLockKeys::Both;
                let keys = [caps.then_some("A"), num.then_some("1")].into_iter().flatten();
                let keys = style.text(style.bar_keys(keys, ink), Type::Title).text_color(ink);
                return (caps || num).then(|| (self.sign(item, drawn, words::lock_keys(caps, num), keys), None));
            }
            Item::Privacy => {
                let InUse { camera, microphone, location } = self.in_use;
                let icons = [
                    camera.then(|| Glyph::symbolic(Icon::Video, "camera-web-symbolic")),
                    microphone.then(|| Glyph::symbolic(Icon::MicVocal, "audio-input-microphone-symbolic")),
                    location.then(|| Glyph::symbolic(Icon::LocateFixed, "location-services-active-symbolic")),
                ];
                let icons = style.bar_icons(icons.into_iter().flatten(), dwerg_ui::bar::in_use(ink));
                let icons =
                    icons.when(drawn == Ink::Desktop, |icons| icons.relative().child(place(&self.places.signs[1])));
                let is_used = camera || microphone || location;
                return is_used
                    .then(|| (self.sign(item, drawn, words::in_use(camera, microphone, location), icons), None));
            }
            Item::Workspaces => {
                let Seen { workspaces: count, at, number, .. } = self.seen;
                if count == 0 {
                    return None;
                }
                let row = style.bar_dots(&Dots::new(style, count));
                let pill = style.row().relative().h_full();
                let pill = match drawn {
                    Ink::Desktop => pill.child(row.child(place(&self.places.dots))).child(place(&self.places.lit)),
                    Ink::Overview => pill.child(row),
                };
                let name = number.and_then(|n| self.names.get(n as usize - 1)).filter(|name| !name.trim().is_empty());
                let pill =
                    pill.children(name.map(|name| style.bar_name(name.clone()).max_w(style.em(200.)).truncate()));
                (words::activities(at + 1, count, name.map(String::as_str)), pill.into_any_element())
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
            Item::Headphones => {
                let button = self.headset.as_ref()?;
                let face =
                    button.draw(style, ink).children(button.low.map(|n| style.bar_text_of_icon(words::percent(n))));
                let label = button
                    .low
                    .map_or_else(|| button.name.clone().into(), |n| words::with(&button.name, &words::percent(n)));
                (label, face.into_any_element())
            }
            Item::Status => {
                let time = style.time().filter(|_| self.is_seen && !self.rests);
                let icons = style.bar_status(self.icons.0.iter().copied(), ink, time).relative().h_full();
                let icons = icons.children(self.charge.map(|charge| style.bar_text_of_icon(words::percent(charge))));
                let icons = if drawn == Ink::Desktop { icons.child(place(&self.places.status)) } else { icons };
                (words::system(self.charge), icons.into_any_element())
            }
            Item::App(id) => {
                let face = self.faces.iter().find(|face| face.id == id)?;
                let side = style.bar_app_side();
                // A bar that rests does not hear when an app changes its picture.
                let picture = match self.rests {
                    true => div().size(side).into_any_element(),
                    false => picture::draw(&face.picture, side, ink, window, cx),
                };
                (face.name.clone(), style.bar_app(picture).into_any_element())
            }
            Item::Others => {
                let arrow = Glyph::symbolic(Icon::ChevronDown, "pan-down-symbolic");
                let arrow = glyph(arrow, style.bar_app_side(), ink, nd_adwaita::button::STROKE);
                (words::MORE_ICONS.into(), style.bar_app(arrow).into_any_element())
            }
            Item::Drives => {
                if !self.drives.0 {
                    return None;
                }
                let icon = Glyph::symbolic(Icon::Archive, "media-removable-symbolic");
                (words::DRIVES.into(), style.bar_icons([icon], ink).into_any_element())
            }
            Item::Sharing | Item::Recording => {
                let recording = item == Item::Recording;
                if !(if recording { self.recording } else { self.is_shared }) {
                    return None;
                }

                let icon = if recording {
                    Glyph::of(Icon::Square)
                } else {
                    Glyph::symbolic(Icon::Share, "screen-shared-symbolic")
                };
                let icon = style.bar_icons([icon], dwerg_ui::bar::in_use(ink));
                let icon = icon.when(drawn == Ink::Desktop, |icon| {
                    icon.relative().child(place(&self.places.signs[if recording { 2 } else { 0 }]))
                });
                let label = if recording { "Stop Recording" } else { self.stops };
                (label.into(), icon.into_any_element())
            }
            Item::Tray => return None,
        };
        let lit = item == Item::Workspaces && self.seen.overview != Overview::Closed;
        let opens = self.open_here(item);
        let open = lit || opens;
        let is_tray = matches!(item, Item::App(_) | Item::Others);
        let sources = item == Item::Input && self.shown.desktop.read(cx).sources.available();
        let anchored = is_tray || sources || matches!(item, Item::Drives | Item::Live);
        let [a, b] = [Ink::Desktop, Ink::Overview].map(|ink| held(&self.fades, (item, ink), window));
        let held = Held { hovered: a.hovered || b.hovered, pressed: a.pressed || b.pressed };
        if item == Item::NowPlaying && drawn == Ink::Desktop {
            self.places.pointed.set(held.hovered);
        }
        let time = style.time();
        // Keep the slide at the open button even after its own fill has taken over. The next
        // motion then starts here, with just one layer of ink at rest.
        let wrapped = item == Item::NowPlaying && self.wrapped().is_some();
        let fixed = open || wrapped;
        let hover = (held.hovered && !lit && !wrapped)
            .then(|| if opens { Hsla { a: 0., ..ink } } else { style.bar_fill(ink, false, held) });
        let held = if fixed { held } else { Held::default() };
        let to = if lit { style.bar_fill_over(ink, true, held) } else { style.bar_fill(ink, opens, held) };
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
                button.when(!matches!(item, Item::Input | Item::Sharing | Item::Recording), |button| {
                    button.aria_expanded(open)
                })
            })
            .on_mouse_move(cx.listener(move |panel, event: &MouseMoveEvent, _, cx| {
                if item != Item::Live || event.pressed_button.is_some() {
                    panel.hide_live_title(cx);
                } else if panel.entered != Some(item) && panel.live.open.is_none() {
                    panel.live_hover = Some(cx.spawn(async move |panel, cx| {
                        cx.background_executor().timer(Duration::from_millis(650)).await;
                        panel
                            .update(cx, |panel, cx| {
                                if panel.entered == Some(Item::Live)
                                    && !panel.rests
                                    && !panel.keyboard
                                    && let Some(seat) = panel.seat_of(Item::Live, false)
                                {
                                    let under =
                                        crate::popup::Under { bar: seat.bar, display: seat.display, rect: seat.rect };
                                    let height = panel.style(Look::of(cx)).bar_height();
                                    let bottom = panel.bar.edge == dwerg_settings::BarEdge::Bottom;
                                    panel.live_title = panel.live.tooltip(under, height, bottom, cx);
                                }
                            })
                            .ok();
                    }));
                }
                panel.enter(item, event, cx);
            }))
            .on_click(cx.listener(move |panel, event: &ClickEvent, _, cx| {
                panel.hide_live_title(cx);
                panel.pending_menu = None;
                let by_key = matches!(event, ClickEvent::Keyboard(_));
                if panel.keyboard && !by_key {
                    panel.set_keyboard(false, cx);
                }
                panel.press(item, by_key, cx);
            }))
            .when(is_tray, |button| {
                let press = cx.listener(move |panel, event: &ClickEvent, _, cx| {
                    panel.set_keyboard(false, cx);
                    if event.is_right_click() {
                        panel.open_menu(item, false, cx);
                    } else if let (true, Item::App(id)) = (event.is_middle_click(), item)
                        && let Some(seat) = panel.seat_of(item, false)
                    {
                        panel.shown.tray.update(cx, |tray, cx| tray.press_middle(id, &seat, cx));
                    }
                });
                button.on_aux_click(press)
            })
            .when(anchored && drawn == Ink::Desktop, |button| {
                let places = self.places.tray.clone();
                let tell = move |bounds, _: &mut Window, _: &mut App| {
                    places.borrow_mut().insert(item, bounds);
                };
                button.relative().child(canvas(tell, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            })
            .when(item == Item::Headphones, |button| {
                button.on_scroll(cx.listener(|panel, event: &ScrollEvent, _, cx| {
                    let steps = match event.delta {
                        ScrollDelta::Lines(lines) => {
                            // GPUI sends three lines per Wayland v120 notch, including partial notches.
                            panel.wheel_lines += lines.y + lines.x;
                            let steps = (panel.wheel_lines / 3.).trunc() as i32;
                            panel.wheel_lines -= steps as f32 * 3.;
                            steps
                        }
                        ScrollDelta::Pixels(pixels) => {
                            let delta = (pixels.y + pixels.x).as_f32();
                            if delta == 0. || panel.noise_step.is_some_and(|last| last.elapsed() < STEP) {
                                return;
                            }
                            panel.noise_step = Some(Instant::now());
                            delta.signum() as i32
                        }
                    };
                    let selected = panel.shown.status.read(cx).showing_headphones.clone();
                    quick::step_noise(&panel.shown.machine, selected.as_deref(), steps, cx);
                }))
            })
            .when(item == Item::Workspaces, |button| {
                button
                    .on_aux_click(cx.listener(|_, event: &ClickEvent, _, cx| {
                        if event.is_right_click() {
                            cx.emit(EditWorkspaceNames);
                        }
                    }))
                    .on_scroll(cx.listener(|panel, event: &ScrollEvent, _, cx| panel.scroll(event, cx)))
            });
        let button = follow(button, (item, drawn), |panel: &mut Self| &mut panel.fades, cx);
        Some((style.bar_button(button, ink, fill, ring, content).into_any_element(), hover))
    }

    /// An item that only says something.
    fn sign(&self, item: Item, drawn: Ink, name: SharedString, content: Div) -> AnyElement {
        let sign = content.id(SharedString::from(format!("{item:?} {drawn:?}")));
        let is_told = drawn == Ink::Desktop && !self.rests;
        sign.when(is_told, |sign| sign.role(Name::Status).aria_label(name)).into_any_element()
    }

    /// The bar in one of its inks.
    fn row(&self, ink: Ink, style: &Style, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let wrapped = self.wrapped();
        let mut list = |index: usize, items: &[Item], container: Div| {
            let items = self.list(items).into_iter().filter(|item| wrapped.is_none() || *item != Item::NowPlaying);
            let mut buttons = Vec::new();
            let mut hovered = None;
            for item in items {
                if let Some((button, color)) = self.item(item, ink, style, window, cx) {
                    if let Some(color) = color {
                        hovered = Some((buttons.len(), item, color));
                    }
                    buttons.push(button);
                }
            }
            let all = self.places.wide.clone();
            let highlight = self.highlights[ink as usize][index].clone();
            let target = Rc::new(Cell::new(None));
            let paint = target.clone();
            let time = style.time();
            let behind = canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    highlight.borrow_mut().draw(paint.get(), time, window);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full();
            container.relative().child(behind).children(buttons).on_children_prepainted(move |children, _, _| {
                let buttons = &children[1..];
                let mut now = all.get();
                now[index] = buttons.iter().fold(px(0.), |sum, child| sum + child.size.width);
                all.set(now);
                target.set(hovered.map(|(i, item, color)| (item, buttons[i].inset(MARGIN), color)));
            })
        };
        let Items { start, middle, after, end } = &self.items;
        // Both sides take the same share, so the middle is in the middle until one of them needs more.
        let side = || style.row().flex_1().min_w_0();
        let start = list(0, start, style.at_start(side()));
        let middle = list(1, middle, style.row().flex_none());
        let after = list(2, after, style.row().flex_none());
        let end = list(3, end, style.at_end(side()));
        let row = style.row().w_full().h(style.bar_height());
        let Some(notch) = self.notch else { return row.child(start).child(middle).child(end) };
        // What has no room ends at the notch and never goes on behind it.
        let (from, to) = self.gap(notch, style);
        let around =
            wrapped.and_then(|_| self.item(Item::NowPlaying, ink, style, window, cx)).map(|(button, _)| button);
        let left = |side: Div| side.flex_none().w(from - INSET).overflow_hidden();
        let right = |side: Div| side.flex_1().min_w_0().overflow_hidden();
        let start = style.row().child(start.overflow_hidden()).child(middle);
        let end = style.row().child(after).child(end.overflow_hidden());
        let (start, end) = if style.is_rtl() { (right(start), left(end)) } else { (left(start), right(end)) };
        row.px(INSET).child(start).child(div().flex_none().w(to - from).children(around)).child(end)
    }

    /// From where to where the notch takes the bar, with what plays when that lies around it.
    fn gap(&self, notch: Notch, style: &Style) -> (Pixels, Pixels) {
        let (from, to) = notch.gap();
        if self.wrapped().is_none() {
            return (from, to);
        }
        let [mut left, mut right] = now_playing::beside(style).map(|side| side + style.em(BESIDE) + MARGIN);
        if style.is_rtl() {
            std::mem::swap(&mut left, &mut right);
        }
        (from - left, to + right)
    }

    /// How many icons of apps have room beside what else is on their side, in a bar of this width. In the middle they take
    /// what they need.
    fn room(&self, width: Pixels, style: &Style) -> Option<usize> {
        let Items { start, middle, after, end } = &self.items;
        let list = [start, middle, after, end].into_iter().position(|items| items.contains(&Item::Tray))?;
        let wide = self.without_live();
        let (whole, taken) = match self.notch.map(|notch| self.gap(notch, style)) {
            Some((from, to)) => {
                let is_left = (list < 2) != style.is_rtl();
                let whole = if is_left { from } else { width - to } - INSET;
                (whole, if list < 2 { wide[0] + wide[1] } else { wide[2] + wide[3] })
            }
            None if list == 1 => return None,
            None => ((width - wide[1]) / 2., wide[list]),
        };
        let one = style.bar_app_width();
        let (count, more) = split(self.faces.len(), &self.bar, self.room);
        let free = whole - taken + one * (count + usize::from(more)) as f32;
        Some((free / one + 0.01).max(0.) as usize)
    }

    fn without_live(&self) -> [Pixels; 4] {
        let mut wide = self.places.wide.get();
        let Items { start, middle, after, end } = &self.items;
        if let Some(at) = [start, middle, after, end].iter().position(|list| list.contains(&Item::Live))
            && let Some(rect) = self.places.tray.borrow().get(&Item::Live)
        {
            wide[at] -= rect.size.width;
        }
        wide
    }

    fn update_live_level(&mut self, style: &Style, cx: &mut Context<Self>) -> bool {
        let level = self.live.fit(self.live_room, style);
        let wait = self.live_growth.and_then(|at| Duration::from_secs(2).checked_sub(at.elapsed()));
        if level > self.live_level
            && let Some(delay) = wait
        {
            if self.live_retry.is_none() {
                self.live_retry = Some(cx.spawn(async move |panel, cx| {
                    cx.background_executor().timer(delay).await;
                    panel
                        .update(cx, |panel, cx| {
                            panel.live_retry = None;
                            if panel.update_live_level(&panel.style(Look::of(cx)), cx) {
                                panel.keep_focus(panel.all(), cx);
                                panel.draw(cx);
                            }
                        })
                        .ok();
                }));
            }
            return false;
        }
        self.live_retry = None;
        if level == self.live_level {
            return false;
        }
        self.live_level = level;
        self.live_growth = (!self.live.empty()).then(Instant::now);
        true
    }

    fn fit_live(&mut self, width: Pixels, style: &Style, cx: &mut Context<Self>) {
        let Items { start, middle, after, end } = &self.items;
        let Some(at) = [start, middle, after, end].iter().position(|list| list.contains(&Item::Live)) else { return };
        let wide = self.without_live();
        self.live_room = if let Some(notch) = self.notch {
            let (from, to) = self.gap(notch, style);
            let side = if (at < 2) != style.is_rtl() { from } else { width - to };
            side - INSET - if at < 2 { wide[0] + wide[1] } else { wide[2] + wide[3] }
        } else if at == 1 {
            width - wide[1] - wide[0].max(wide[3]) * 2.
        } else {
            (width - wide[1]) / 2. - wide[at]
        };
        if !self.update_live_level(style, cx) {
            return;
        }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            this.update(cx, |panel, cx| panel.draw(cx)).ok();
        });
    }

    /// Has the icons that have no room go into the menu, and come back from there.
    fn make_room(&mut self, width: Pixels, style: &Style, cx: &mut Context<Self>) {
        self.fit_live(width, style, cx);
        let room = self.room(width, style);
        let split = |room| split(self.faces.len(), &self.bar, room);
        if split(self.room) == split(room) {
            self.room = room;
            return;
        }
        let panel = cx.weak_entity();
        // Nobody hears of a change that is made while GPUI draws.
        cx.defer(move |cx| {
            panel.update(cx, |panel, cx| panel.change(cx, |panel| (panel.room, panel.signs) = (room, None))).ok();
        });
    }

    /// What the compositor draws of it, now that everything has its place.
    fn pieces(&self, style: &Style, cx: &App) -> Pieces {
        let signs = self.places.signs.iter().filter_map(|sign| sign.get());
        let signs = signs.reduce(|all, sign| all.union(&sign));
        // One that rests hears no more of what it says, and is not to say it when its display has the bar again.
        let signs = signs.filter(|_| self.bar.hide != BarHide::Never && !self.rests);
        let gap = style.em(4.);
        Pieces {
            notched: self.notch.is_some(),
            desktop: style.bar,
            overview: Look::of(cx).overview.bar.ink,
            // Half a pixel, as far as the display has one.
            hairline: px(1. / style.shell.look.grid.scale().round().max(1.)),
            lit: self.places.lit.get().map(|pill| (pill, OPEN)),
            signs: signs.map(|Bounds { origin, size: signs }| Bounds {
                origin: point(origin.x, gap),
                size: size(signs.width, style.bar_height() - gap * 2.),
            }),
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
            .on_mouse_exit(cx.listener(|panel, _, _, cx| {
                panel.entered = None;
                panel.hide_live_title(cx);
            }))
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
                        let pieces = panel.read(cx).pieces(&style, cx);
                        let mut parts = pieces.parts(size);
                        panel.update(cx, |panel, cx| {
                            if let Some(surface) = &panel.surface {
                                let ink = if pieces.overview_is == Is::Open { pieces.overview } else { style.bar.ink };
                                panel.live_motion.place(&panel.live, &panel.places.live_ring, surface, ink, &mut parts);
                            }
                            panel.cut(parts);
                            panel.make_room(size.width, &style, cx);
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
