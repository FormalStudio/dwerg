//! What opens from the icons at the end of the bar: the machine's switches and sliders, and what ends its day.
//!
//! [`tiles`] says what there is and [`menu`] what each of them offers, [`layout`] where all of it is, and [`draw`] draws
//! it. A menu pushes the rows under it down, so while it opens the shell says with every frame how much of its picture is
//! the popup.

mod draw;
pub(crate) use draw::Silhouette;
mod facts;
mod headphones;
mod layout;
mod menu;
pub(crate) use menu::device_icon;
#[path = "../headphones/mod.rs"]
mod moment;
pub(crate) mod tiles;

use std::{cell::RefCell, collections::HashMap, path::PathBuf, sync::OnceLock, time::Duration};

use dwerg_protocol::client::dwerg_desktop_v1::NightLight;
use dwerg_services::{
    audio::{Level as Loudness, Way as Sounds, Wish},
    machine::{
        Ask,
        network::{ConnectionState, Failure, Security, WifiNetwork},
        power::Profile,
    },
    nearby::Order,
};
use dwerg_settings::Value;
use dwerg_ui::{
    glide::Glide,
    gpui::{
        App, AppContext, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        MouseButton, MouseDownEvent, ParentElement, Pixels, Render, Role as Name, ScrollHandle, SharedString, Size,
        StatefulInteractiveElement, Styled, Task, Window, canvas, div, point, px, size,
    },
    style::Style,
};
use nd_adwaita::Glyph;

use self::{
    draw::Draw,
    facts::Facts,
    layout::{Band, Layout, Level, Way},
    menu::{Does, Line, Mark, Menu, Row},
    tiles::{Around, Tile, What},
};
use crate::{
    apps::Apps,
    chimes,
    dialogs::end as ends,
    face, focus,
    lock::{Private, Secret},
    look::Look,
    model::Wanted,
    notifications::card::Hands,
    panel::Shown,
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    upkeep, words,
};

/// What the compositor and the keys in the settings call it.
pub(crate) const NAME: &str = "quick-settings";

/// The id of the Settings app.
const SETTINGS: &str = "org.dwerg.Settings";

async fn switch_user() -> zbus::Result<()> {
    use dwerg_services::{asked, bus};
    use zbus::zvariant::Value;

    let args = (asked::SWITCH_USER, Vec::<Value<'_>>::new(), HashMap::<&str, Value<'_>>::new());
    let application = Some("org.freedesktop.Application");
    bus::session().await?.call_method(Some(asked::NAME), asked::PATH, application, "ActivateAction", &args).await?;
    Ok(())
}

const RADIUS: f32 = 36.;
/// Networks are looked for this often while they are shown, and it takes this many seconds until they are found.
static SCANS: OnceLock<Duration> = OnceLock::new();
const SCAN: f64 = 4.;

static PRODUCTS: OnceLock<PathBuf> = OnceLock::new();

/// Use the package's product pictures before installation, on the test stage.
pub fn headphone_pictures(directory: PathBuf) {
    PRODUCTS.get_or_init(|| directory);
}

/// Sets the time between Wi-Fi scans before the first scan, for the stage.
pub fn scan_every(interval: Duration) {
    assert!(!interval.is_zero());
    SCANS.get_or_init(|| interval);
}

/// How much one press of a key moves a slider, and a page key.
const STEP: f64 = 0.02;
const PAGE: f64 = 0.1;
/// So close to full a slider that goes further stays there.
const SNAP: f64 = 0.04;

/// A part that the pointer or the keyboard can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    /// Opens the Settings app.
    Settings,
    HeadphonesBack,
    HeadphonesSettings,
    Disconnect,
    Battery,
    Screenshot,
    /// Locks the session.
    Lock,
    /// Opens the menu of the power button.
    Power,
    /// Mutes a device or an app.
    Mute(Level),
    /// A slider.
    Level(Level),
    /// Opens the menu of a slider.
    More(Level),
    /// A tile, and what opens its menu.
    Tile(What),
    Arrow(What),
    /// Opens the menu of the apps without a window.
    Away,
    /// A row of a menu, by its number.
    Row(u64),
    /// Where the password of a network is written.
    Password,
}

impl Key {
    /// The button that a menu is opened with.
    fn opens(menu: Menu) -> Self {
        match menu {
            Menu::Power => Self::Power,
            Menu::Out => Self::More(Level::Out),
            Menu::In => Self::More(Level::In),
            Menu::Of(what) => Self::Arrow(what),
            Menu::Away => Self::Away,
        }
    }
}

/// A length that goes to where it belongs.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Whole {
    /// How far a menu is open, in percent.
    Open(Menu),
    /// How high it is.
    High(Menu),
    /// How far the rest is dimmed, in percent.
    Dim,
}

/// A menu of which something is seen.
struct Unfolded {
    /// How high it will be, and is now.
    wanted: Pixels,
    high: Pixels,
    /// How far it is open, from 0 to 1.
    share: f32,
    lines: Vec<Line>,
}

/// The wireless network that the user wants to join.
struct Joins {
    name: String,
    security: Security,
    /// There while its password is asked for.
    asks: Option<Private>,
}

/// The popup.
pub(crate) struct Quick {
    shown: Shown,
    facts: Facts,
    apps: Entity<Apps>,
    /// The user's settings, for the switches that are in them.
    file: Option<PathBuf>,
    order: Vec<What>,
    /// How loud the sound may get.
    most: f64,
    surface: Option<Surface>,
    is_open: bool,
    /// It still can be while it closes.
    is_seen: bool,
    /// How much of the display it can have.
    room: Size<Pixels>,
    /// The size that the picture is to have. The compositor gives another one in whole pixels, or for less room.
    asked: Option<Size<Pixels>>,
    menu: Option<Menu>,
    headphones: headphones::Panel,
    pub(crate) moments: moment::Moments,
    whole: Glide<Whole>,
    hands: Hands<Key>,
    all: FocusHandle,
    scrolls: RefCell<HashMap<Menu, ScrollHandle>>,
    places: RefCell<Vec<(Key, Bounds<Pixels>)>>,
    /// The slider that the pointer has, and where.
    drag: Option<(Level, f64)>,
    /// How loud it was before that.
    held_at: Option<Loudness>,
    joins: Option<Joins>,
    password: Secret,
    /// Whether all networks are shown.
    every: bool,
    /// Looks for networks for as long as it is there, and since when it last does.
    scans: Option<Task<()>>,
    scanned: Option<f64>,
    parts: Vec<Part>,
    /// The picture and the name of the user, who has the menu that ends the session when there is one.
    user: Option<face::Profile>,
    can_switch: bool,
    reading_users: Option<Task<()>>,
    /// The row for the apps without a window stays until its menu has closed.
    is_away: bool,
    /// Whether the Settings app is there to be opened.
    has_settings: bool,
    capture: Entity<crate::capture::Tool>,
    after_close: Option<(crate::capture::Mode, Option<dwerg_ui::gpui::DisplayId>)>,
}

/// Makes it, closed.
pub(crate) fn open(
    shown: Shown,
    apps: Entity<Apps>,
    file: Option<PathBuf>,
    tiles: &[String],
    most: u32,
    auto: bool,
    cx: &mut App,
) -> anyhow::Result<Entity<Quick>> {
    let quick = cx.new(|cx| {
        cx.observe(&shown.machine, |quick: &mut Quick, _, cx| {
            quick.follow_join(cx);
            quick.look(cx);
            quick.follow_headphones(cx);
        })
        .detach();
        cx.observe(&shown.sound, |quick, _, cx| quick.look(cx)).detach();
        cx.observe(&shown.light, |quick, _, cx| quick.look(cx)).detach();
        cx.observe(&shown.desktop, |quick, desktop, cx| {
            if desktop.read(cx).locked {
                quick.after_close = None;
                quick.hide_moment(cx);
            }
            quick.look(cx);
        })
        .detach();
        cx.observe(&shown.notices, |quick, _, cx| {
            quick.look(cx);
            quick.check_moment(cx);
        })
        .detach();
        cx.observe(&shown.clock, |quick, _, cx| quick.look(cx)).detach();
        cx.observe(&shown.background, |quick, _, cx| quick.look(cx)).detach();
        cx.observe(&shown.nearby, |quick, _, cx| quick.look(cx)).detach();
        cx.observe(&shown.status, |quick, _, cx| {
            quick.hang(cx);
            quick.bar_request(cx);
        })
        .detach();
        cx.observe(&apps, |quick, apps, cx| {
            let has_settings = has_settings(apps.read(cx));
            if quick.has_settings != has_settings {
                quick.has_settings = has_settings;
                cx.notify();
            }
            quick.look(cx);
        })
        .detach();
        Quick {
            facts: Facts::of(&shown, apps.read(cx), cx),
            is_away: false,
            capture: crate::capture::new(shown.desktop.clone(), shown.notices.clone(), cx),
            after_close: None,
            has_settings: has_settings(apps.read(cx)),
            shown,
            apps,
            file,
            order: What::of(tiles),
            most: f64::from(most) / 100.,
            surface: None,
            is_open: false,
            is_seen: false,
            room: size(Pixels::MAX, Pixels::MAX),
            asked: None,
            menu: None,
            headphones: headphones::Panel::default(),
            moments: moment::Moments::new(auto),
            whole: Glide::default(),
            hands: Hands::default(),
            all: cx.focus_handle(),
            scrolls: RefCell::default(),
            places: RefCell::default(),
            drag: None,
            held_at: None,
            joins: None,
            password: Secret::default(),
            every: false,
            scans: None,
            scanned: None,
            parts: Vec::new(),
            user: None,
            can_switch: false,
            reading_users: None,
        }
    });
    let style = &Look::of(cx).desktop;
    let first = quick.read(cx).size(style, cx);
    let options = SurfaceOptions { role: Role::Popup, name: NAME.into(), display: None, size: first };
    let (view, heard) = (quick.clone(), quick.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |quick, cx| quick.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    quick.update(cx, |quick, cx| {
        quick.surface = Some(surface);
        quick.hang(cx);
        quick.follow_headphones(cx);
    });
    Ok(quick)
}

fn has_settings(apps: &Apps) -> bool {
    apps.find(Some(SETTINGS), "").is_some()
}

pub(crate) fn connected<'a>(
    known: &'a dwerg_services::machine::Known,
    selected: Option<&str>,
) -> Option<&'a dwerg_services::headphones::Headset> {
    known
        .headphones
        .iter()
        .filter(|set| {
            known.bluetooth.devices.iter().any(|device| {
                device.path == set.path && device.state == dwerg_services::machine::bluetooth::DeviceState::Connected
            })
        })
        .max_by_key(|set| (Some(set.path.as_str()) == selected, set.worn == Some(true)))
}

pub(crate) fn step_noise(machine: &Entity<crate::machine::Machine>, selected: Option<&str>, steps: i32, cx: &mut App) {
    let Some(set) = connected(machine.read(cx).known(), selected).filter(|set| headphones::available(set)) else {
        return;
    };
    let from = machine.read(cx).destination(&set.path).or(set.pending).or(set.mode);
    let Some(index) = set.modes.iter().position(|mode| Some(*mode) == from) else { return };
    let next = (index as i64 - i64::from(steps)).rem_euclid(set.modes.len() as i64) as usize;
    if index == next {
        return;
    }
    let ask = Ask::Noise(set.path.clone(), set.modes[next]);
    machine.update(cx, |machine, cx| machine.ask(ask, cx));
}

impl Quick {
    fn mark_headphones(&self, shown: bool, cx: &mut App) {
        let shown = self.headphones.open.clone().filter(|_| shown);
        self.shown.status.update(cx, |status, cx| {
            if status.showing_headphones != shown {
                status.showing_headphones = shown;
                cx.notify();
            }
        });
    }

    fn bar_request(&mut self, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        let Some(wants) = self.shown.status.update(cx, |status, _| status.request_headphones.take()) else { return };
        let path = self
            .moments
            .request
            .take()
            .filter(|_| wants)
            .or_else(|| connected(&self.facts.machine, None).filter(|_| wants).map(|set| set.path.clone()));
        self.open_menu(path.as_ref().map(|_| Menu::Of(What::Bluetooth)), cx);
        self.headphones.open = path;
        self.check_moment(cx);
        let shown = self.headphones.open.is_some();
        self.mark_headphones(shown, cx);
        let handle = if shown {
            let mode = self.headset().and_then(|(_, set)| {
                let mode = set.pending.or(set.mode)?;
                headphones::available(set).then(|| Key::Row(Does::Noise(set.path.clone(), mode).number()))
            });
            self.hands.focus(mode.unwrap_or(Key::HeadphonesBack), cx)
        } else {
            self.all.clone()
        };
        self.focus_on(handle, cx);
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Bounds(room) => {
                self.room = room;
                cx.notify();
            }
            SurfaceEvent::Opened(_) => {
                self.after_close = None;
                (self.is_open, self.is_seen) = (true, true);
                let in_use = self.shown.desktop.read(cx).popup_display(cx);
                self.shown.status.update(cx, |status, cx| {
                    status.seats.opened(in_use);
                    cx.notify();
                });
                self.shown.light.update(cx, |light, cx| light.look(cx));
                self.shown.nearby.read(cx).order(Order::Open);
                // The menu of the power button has all of its rows when it opens, of which the keyboard gets the first.
                self.ask(Ask::Able, cx);
                self.read_users(cx);
                self.look(cx);
                self.focus_on(self.all.clone(), cx);
                self.bar_request(cx);
                cx.notify();
            }
            SurfaceEvent::Closed(_) => {
                self.is_open = false;
                self.stop(cx);
                self.shown.status.update(cx, |status, cx| {
                    status.seats.closed();
                    status.request_headphones = None;
                    status.showing_headphones = None;
                    cx.notify();
                });
            }
            // Until then it can be seen, and it opens with what it was drawn with last.
            SurfaceEvent::Settled(State::Closed) if !self.is_open => {
                self.is_seen = false;
                if let Some((mode, display)) = self.after_close.take() {
                    self.capture.update(cx, |tool, cx| tool.begin(mode, display, cx));
                }
                (self.menu, self.every) = (None, false);
                self.headphones = headphones::Panel::default();
                self.moments.selected = None;
                self.moments.request = None;
                self.scrolls.borrow_mut().clear();
                self.hands
                    .keep(|key| !matches!(key, Key::Row(_) | Key::Level(Level::App(_)) | Key::Mute(Level::App(_))));
                cx.notify();
            }
            _ => {}
        }
    }

    /// Takes in what it shows. It opens with the picture that it has, which is without a menu: only what changes that is
    /// drawn while nobody sees it.
    fn look(&mut self, cx: &mut Context<Self>) {
        let facts = Facts::of(&self.shown, self.apps.read(cx), cx);
        if self.facts == facts {
            return;
        }
        let front = |quick: &Self| (!quick.is_seen).then(|| (quick.tiles(cx), quick.facts.front()));
        let before = front(self);
        self.facts = facts;
        if before.is_none() || before != front(self) {
            cx.notify();
        }
    }

    /// Opens from the icons of every bar.
    fn hang(&self, cx: &mut Context<Self>) {
        let Some(surface) = &self.surface else { return };
        self.shown.status.update(cx, |status, _| status.seats.hang(surface));
    }

    /// Shows these tiles, and lets the sound get this loud.
    pub fn set(&mut self, tiles: &[String], most: u32, cx: &mut Context<Self>) {
        let set = (What::of(tiles), f64::from(most) / 100.);
        if (&self.order, self.most) != (&set.0, set.1) {
            (self.order, self.most) = set;
            cx.notify();
        }
    }

    pub(crate) fn screenshot(&mut self, mode: crate::capture::Mode, cx: &mut Context<Self>) {
        if self.is_seen {
            self.after_close = Some((mode, self.shown.status.read(cx).seats.open_on()));
            self.close();
        } else {
            self.capture.update(cx, |tool, cx| tool.begin(mode, None, cx));
        }
    }

    fn close(&self) {
        self.surface.iter().for_each(Surface::close);
    }

    /// Ends what is only done while somebody looks.
    fn stop(&mut self, cx: &mut Context<Self>) {
        (self.scans, self.scanned, self.drag) = (None, None, None);
        self.headphones.drag = None;
        self.forget_join(cx);
    }

    fn forget_join(&mut self, cx: &mut Context<Self>) {
        self.password.clear();
        self.joins = None;
        self.shown.machine.update(cx, |machine, _| machine.forget_refused());
    }

    /// Gives the keyboard to something once the view is no longer in use.
    fn focus_on(&self, handle: FocusHandle, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            if let Err(error) = surface.window().update(cx, |_, window, cx| window.focus(&handle, cx)) {
                tracing::debug!("the quick settings went before they had the keyboard: {error}");
            }
        });
    }

    /// Takes the keyboard from the entry of a password that is not there any more.
    fn leave_password(&self, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        let (password, all) = (self.hands.focus(Key::Password, cx), self.all.clone());
        cx.defer(move |cx| {
            let leaves = |window: &mut Window, cx: &mut App| {
                if password.is_focused(window) {
                    window.focus(&all, cx);
                }
            };
            surface.window().update(cx, |_, window, cx| leaves(window, cx)).ok();
        });
    }

    fn read_users(&mut self, cx: &mut Context<Self>) {
        let reading = cx.background_spawn(async {
            let accounts = face::accounts().await;
            let several = accounts.iter().filter(|a| !a.is_locked || a.chooses_password).nth(1).is_some();
            let can_switch = if several && let Ok(bus) = dwerg_services::bus::system().await {
                dwerg_services::machine::session::can_switch_user(&bus).await.unwrap_or(false)
            } else {
                false
            };
            (face::Profile::own(&accounts), can_switch)
        });
        self.reading_users = Some(cx.spawn(async move |quick, cx| {
            let (user, can_switch) = reading.await;
            quick
                .update(cx, |quick, cx| {
                    quick.user = user;
                    quick.can_switch = can_switch;
                    cx.notify();
                })
                .ok();
        }));
    }

    fn open_menu(&mut self, menu: Option<Menu>, cx: &mut Context<Self>) {
        self.stop(cx);
        self.menu = menu;
        self.headphones = headphones::Panel::default();
        match menu {
            Some(Menu::Power) => {
                self.ask(Ask::Able, cx);
                self.read_users(cx);
            }
            Some(Menu::Of(What::Wifi)) => self.scan(cx),
            Some(Menu::Of(What::Bluetooth)) => self.ask(Ask::RetryHeadphones, cx),
            _ => {}
        }
        cx.notify();
    }

    /// Looks for networks now and again and again.
    fn scan(&mut self, cx: &mut Context<Self>) {
        self.scans = Some(cx.spawn(async move |quick, cx| {
            loop {
                let asked = quick.update(cx, |quick, cx| {
                    if quick.shown.machine.read(cx).known().network.as_ref().is_some_and(|it| it.wifi_enabled) {
                        quick.scanned = Look::of(cx).desktop.time();
                        quick.ask(Ask::Scan, cx);
                        cx.notify();
                    }
                });
                if asked.is_err() {
                    return;
                }
                cx.background_executor().timer(*SCANS.get_or_init(|| Duration::from_secs(15))).await;
            }
        }));
    }

    fn ask(&self, ask: Ask, cx: &mut Context<Self>) {
        self.shown.machine.update(cx, |machine, cx| machine.ask(ask, cx));
    }

    /// The network that is being joined, for as long as it is the one that was chosen: another one can have its name.
    fn wanted(&self, cx: &App) -> Option<WifiNetwork> {
        let joins = self.joins.as_ref()?;
        let network = self.shown.machine.read(cx).known().network.as_ref().filter(|network| network.wifi_enabled)?;
        let is_it = |one: &&WifiNetwork| one.visible && one.ssid == joins.name && one.security == joins.security;
        network.networks.iter().find(is_it).cloned()
    }

    /// Asks for the password of a network that has refused what was known of it, and is done with one that was joined or is
    /// not there any more.
    fn follow_join(&mut self, cx: &mut Context<Self>) {
        let wanted = self.wanted(cx);
        let Some(joins) = &mut self.joins else { return };
        if wanted.is_none_or(|network| network.connected()) {
            self.forget_join(cx);
            self.leave_password(cx);
            return cx.notify();
        }
        let machine = self.shown.machine.read(cx);
        let refused = machine.refused().filter(|(name, _)| *name == joins.name).map(|(_, why)| *why);
        if matches!(refused, Some(Failure::Password | Failure::WrongPassword)) && joins.asks.is_none() {
            joins.asks = Some(Private::begin());
            self.focus_on(self.hands.focus(Key::Password, cx), cx);
        }
    }

    /// Writes one of the user's settings, which come back from the file.
    fn write(&self, key: &'static str, value: Value, cx: &App) {
        let Some(file) = self.file.clone() else { return };
        cx.background_spawn(async move {
            if let Err(error) = dwerg_settings::write(&file, key, |_| Some(value.clone())) {
                tracing::error!("{key} stays as it is: {error}");
            }
        })
        .detach();
    }

    fn press(&mut self, key: Key, by_key: bool, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            Key::Lock => {
                self.close();
                self.shown.desktop.read(cx).lock();
            }
            Key::HeadphonesBack => self.back_to_devices(window, cx),
            Key::HeadphonesSettings => {
                self.close();
                self.apps.update(cx, |apps, cx| apps.setting("headphones", false, cx));
            }
            Key::Disconnect => {
                if let Some((device, set)) = self.headset() {
                    if device.connected {
                        self.ask(Ask::Device(device.clone(), false), cx);
                    } else {
                        self.connect_buds(device.clone(), set.clone(), cx);
                    }
                    self.back_to_devices(window, cx);
                }
            }
            Key::Screenshot => self.screenshot(crate::capture::Mode::Select, cx),
            Key::Battery => {
                self.close();
                self.apps.update(cx, |apps, cx| apps.setting("power", false, cx));
            }
            Key::Settings => {
                self.close();
                self.apps.update(cx, |apps, cx| apps.open(SETTINGS, cx));
            }
            Key::Power => self.turn_menu(Menu::Power, by_key, window, cx),
            Key::More(Level::In) => self.turn_menu(Menu::In, by_key, window, cx),
            Key::More(_) => self.turn_menu(Menu::Out, by_key, window, cx),
            Key::Arrow(what) => self.turn_menu(Menu::Of(what), by_key, window, cx),
            Key::Away => self.turn_menu(Menu::Away, by_key, window, cx),
            Key::Mute(level) => self.change(level, Wish::Mute, cx),
            Key::Tile(what) => self.turn(what, cx),
            Key::Row(number) => {
                let rows = self.rows();
                let Some(at) = rows.iter().position(|row| row.does.number() == number) else { return };
                if let Does::Headphones(path) = &rows[at].does {
                    self.headphones.open = Some(path.clone());
                    self.check_moment(cx);
                    self.mark_headphones(true, cx);
                    self.headphones.drag = None;
                    window.focus(&self.hands.focus(Key::HeadphonesBack, cx), cx);
                    cx.notify();
                    return;
                }
                // Pointer selection is committed once, on release, even after leaving the starting segment.
                if matches!(rows[at].does, Does::Noise(..)) && !by_key {
                    return;
                }
                let is_more = rows[at].does == Does::More;
                self.choose(rows[at].clone(), cx);
                // It gives its place to the first of those that it shows.
                if let Some(row) = self.rows().get(at).filter(|_| is_more && by_key) {
                    window.focus(&self.hands.focus(Key::Row(row.does.number()), cx), cx);
                    self.reveal(window, cx);
                }
            }
            Key::Level(_) | Key::Password => {}
        }
        cx.notify();
    }

    fn turn_menu(&mut self, menu: Menu, by_key: bool, window: &mut Window, cx: &mut Context<Self>) {
        let is_open = self.menu == Some(menu);
        self.open_menu((!is_open).then_some(menu), cx);
        if by_key && !is_open {
            let first = self.lines(menu).into_iter().find_map(|line| match line.level() {
                Some(level) => Some(Key::Level(level)),
                None => line.rows().first().map(|row| Key::Row(row.does.number())),
            });
            first.into_iter().for_each(|first| window.focus(&self.hands.focus(first, cx), cx));
        }
    }

    /// What a press on a tile does.
    fn turn(&mut self, what: What, cx: &mut Context<Self>) {
        let machine = self.shown.machine.read(cx);
        let known = machine.known();
        let ask = match what {
            What::Wired => known
                .network
                .as_ref()
                .and_then(tiles::wired)
                .map(|device| Ask::Wired(device.interface.clone(), device.state == ConnectionState::Disconnected)),
            What::Wifi => known.network.as_ref().map(|network| Ask::Wifi(!network.wifi_enabled)),
            What::Tunnel => {
                let active = known.tunnels.iter().find(|tunnel| tunnel.state != ConnectionState::Disconnected);
                let tunnel = active.or(known.tunnels.first());
                tunnel.map(|tunnel| Ask::Tunnel(tunnel.clone(), active.is_none()))
            }
            What::Bluetooth => Some(Ask::Bluetooth(!known.bluetooth.is_on)),
            What::Profile => machine.turned_profile().map(Ask::Profile),
            What::Keys => {
                self.shown.machine.update(cx, |machine, cx| machine.step_keys(None, cx));
                return;
            }
            // Nothing here can undo a switch at the machine.
            What::Airplane => (!known.radios.are_held_off()).then(|| Ask::Airplane(!known.radios.are_off())),
            What::Extra => {
                if let Some(on) = self.shown.light.read(cx).extra() {
                    self.shown.desktop.read(cx).set_extra_brightness(!on);
                }
                return;
            }
            What::Dark => {
                let to = if Look::of(cx).desktop.is_dark() { "light" } else { "dark" };
                return self.write("appearance.style", to.into(), cx);
            }
            What::Night => {
                let desktop = self.shown.desktop.read(cx);
                return match desktop.night {
                    None | Some(NightLight::Off) => self.write("night-light.when", "sun".into(), cx),
                    now => desktop.skip_night_light(now != Some(NightLight::Skipped)),
                };
            }
            What::Quiet => {
                let to = !self.shown.notices.read(cx).is_quiet();
                return self.write("notifications.do-not-disturb", to.into(), cx);
            }
            What::Awake => {
                let desktop = self.shown.desktop.read(cx);
                return desktop.keep_awake(desktop.awake.is_none().then_some(None));
            }
            What::Nearby => {
                let nearby = self.shown.nearby.read(cx);
                match nearby.sides().map(|sides| sides.turned()) {
                    Some(Some(order)) => nearby.order(order),
                    // Its menu says why, and where that can be changed.
                    Some(None) => self.open_menu(Some(Menu::Of(What::Nearby)), cx),
                    None => {}
                }
                return;
            }
        };
        if let Some(ask) = ask {
            self.ask(ask, cx);
        }
        // What is found now is there at once.
        if self.menu == Some(Menu::Of(What::Wifi)) && what == What::Wifi {
            self.scan(cx);
        }
    }

    /// What a press on a row of a menu does.
    fn choose(&mut self, row: Row, cx: &mut Context<Self>) {
        let is_free = row.mark == Mark::None;
        let machine = self.shown.machine.read(cx);
        let known = machine.known();
        let ask = match row.does {
            Does::Network(name, security) => {
                let Some(network) = menu::network_of(known, &name, security).cloned() else { return };
                return self.choose_network(network, is_free, cx);
            }
            Does::More => {
                self.every = true;
                return;
            }
            Does::Tunnel(path) => {
                let tunnel = known.tunnels.iter().find(|one| one.path.as_str() == path);
                tunnel.map(|tunnel| Ask::Tunnel(tunnel.clone(), is_free))
            }
            Does::Headphones(_) => return,
            Does::Noise(path, mode) => known
                .headphones
                .iter()
                .find(|it| it.path == path)
                .filter(|it| {
                    headphones::available(it)
                        && it.modes.contains(&mode)
                        && machine.destination(&path).or(it.pending).or(it.mode) != Some(mode)
                })
                .map(|_| Ask::Noise(path, mode)),
            Does::Device(path) => {
                let device = known.bluetooth.devices.iter().find(|one| one.path == path);
                device.map(|device| Ask::Device(device.clone(), is_free))
            }
            Does::Profile(name) => Profile::from_wire(name).map(Ask::Profile),
            Does::Awake(minutes) => {
                let time = minutes.map(|minutes| Duration::from_secs(u64::from(minutes) * 60));
                return self.shown.desktop.read(cx).keep_awake(Some(time));
            }
            Does::Keys(to) => return self.shown.machine.update(cx, |machine, cx| machine.set_keys(to, cx)),
            Does::Use(out, device) => {
                let way = if out { Sounds::Out } else { Sounds::In };
                return self.shown.sound.update(cx, |sound, cx| sound.use_device(way, device, cx));
            }
            Does::Open(app) => {
                self.close();
                return self.apps.update(cx, |apps, cx| apps.open(&app, cx));
            }
            Does::Quit { id, instances, force } => {
                let current = Facts::of(&self.shown, self.apps.read(cx), cx);
                if current.away.iter().any(|app| app.id == id && app.instances == instances && !app.leaves) {
                    self.shown.background.update(cx, |apps, cx| apps.end(&id, &instances, force, cx));
                }
                return;
            }
            Does::Nearby(protocol) => {
                let nearby = self.shown.nearby.read(cx);
                match nearby.sides().and_then(|sides| sides.turned_one(protocol)) {
                    Some(order) => nearby.order(order),
                    None => self.open_sharing(cx),
                }
                return;
            }
            Does::Sharing => return self.open_sharing(cx),
            Does::Suspend => {
                self.close();
                Some(Ask::Suspend(upkeep::usual_sleep(cx)))
            }
            Does::SwitchUser => {
                self.close();
                let notices = self.shown.notices.clone();
                cx.spawn(async move |_, cx| {
                    if let Err(error) = cx.background_spawn(switch_user()).await {
                        tracing::warn!(%error, "could not switch users");
                        notices.update(cx, |notices, cx| notices.switch_failed(cx));
                    }
                })
                .detach();
                None
            }
            Does::End(end) => {
                self.close();
                return self.shown.desktop.update(cx, |_, cx| cx.emit(Wanted(ends::name(end).into())));
            }
        };
        if let Some(ask) = ask {
            self.ask(ask, cx);
        }
    }

    fn open_sharing(&self, cx: &mut Context<Self>) {
        self.close();
        self.apps.update(cx, |apps, cx| apps.setting("nearby-sharing", false, cx));
    }

    fn choose_network(&mut self, network: WifiNetwork, joins: bool, cx: &mut Context<Self>) {
        let is_it = |before: &Joins| before.name == network.ssid && before.security == network.security;
        let was = self.joins.as_ref().is_some_and(|before| is_it(before) && before.asks.is_some());
        self.forget_join(cx);
        if !joins {
            return self.ask(Ask::Leave(network), cx);
        }
        if was {
            return;
        }
        let asks = network.security.is_secured() && !network.known && !network.security.is_enterprise();
        let (name, security) = (network.ssid.clone(), network.security);
        self.joins = Some(Joins { name, security, asks: asks.then(Private::begin) });
        if asks {
            self.focus_on(self.hands.focus(Key::Password, cx), cx);
        } else {
            self.ask(Ask::Join(network, None), cx);
        }
    }

    /// Joins the network with what is written.
    fn enter(&mut self, cx: &mut Context<Self>) {
        let Some(network) = self.wanted(cx) else { return };
        if dwerg_services::machine::network::can_be_password(network.security, self.password.text()) {
            let password = self.password.take();
            self.ask(Ask::Join(network, Some(password)), cx);
        }
    }

    /// Changes what a slider is for.
    fn change(&mut self, level: Level, wish: Wish, cx: &mut Context<Self>) {
        let most = self.most;
        match level {
            Level::Out => {
                let before = chimes::loudness(&self.shown, cx);
                self.shown.sound.update(cx, |sound, cx| sound.change(Sounds::Out, wish, most, cx));
                // One that is held is heard when it is let go.
                if self.drag.is_none() {
                    chimes::hear_volume(before, &self.shown, cx);
                }
            }
            Level::In => drop(self.shown.sound.update(cx, |sound, cx| sound.change(Sounds::In, wish, 1., cx))),
            Level::App(app) => self.shown.sound.update(cx, |sound, cx| sound.change_app(app, wish, cx)),
            Level::Keys => self.shown.machine.update(cx, |machine, cx| {
                let Some(keys) = machine.known().keys else { return };
                let to = match wish {
                    Wish::To(to) => (to * f64::from(keys.most)).round() as u32,
                    // A step of the slider can be less than one of theirs.
                    Wish::Step(by) if by.abs() < PAGE => keys.step(by > 0.),
                    Wish::Step(by) => ((keys.share() + by).clamp(0., 1.) * f64::from(keys.most)).round() as u32,
                    Wish::Mute => return,
                };
                machine.set_keys(to, cx);
            }),
            Level::Light => {
                let to = match wish {
                    Wish::To(to) => Some(to),
                    Wish::Step(by) => self.shown.light.read(cx).level().map(|now| now + by),
                    Wish::Mute => None,
                };
                if let Some(to) = to {
                    self.shown.light.update(cx, |light, cx| light.set(to.clamp(0., 1.), cx));
                }
            }
        }
    }

    /// How far a slider goes.
    fn most(&self, level: Level) -> f64 {
        if level == Level::Out { self.most } else { 1. }
    }

    /// The pointer has a slider at this share of it.
    fn drag_to(&mut self, level: Level, share: f64, cx: &mut Context<Self>) {
        let most = self.most(level);
        let to = share * most;
        let to = if most > 1. && (to - 1.).abs() < SNAP { 1. } else { (to * 100.).round() / 100. };
        if self.drag.is_none() {
            self.held_at = chimes::loudness(&self.shown, cx);
        }
        let before = self.drag.replace((level, to / most));
        if before != self.drag {
            self.change(level, Wish::To(to), cx);
            cx.notify();
        }
    }

    fn drop_slider(&mut self, cx: &mut Context<Self>) {
        if let Some((level, _)) = self.drag.take() {
            if level == Level::Out {
                chimes::hear_volume(self.held_at, &self.shown, cx);
            }
            cx.notify();
        }
    }

    /// Whether a key is for the slider that has the keyboard.
    fn slide(&mut self, level: Level, key: &str, rtl: bool, cx: &mut Context<Self>) -> bool {
        let wish = match key {
            "left" | "right" => Wish::Step(if (key == "right") != rtl { STEP } else { -STEP }),
            "pageup" => Wish::Step(PAGE),
            "pagedown" => Wish::Step(-PAGE),
            "home" => Wish::To(0.),
            "end" => Wish::To(self.most(level)),
            _ => return false,
        };
        self.change(level, wish, cx);
        true
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.hands.focused(window);
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let way = match key {
            "up" => Some(Way::Up),
            "down" => Some(Way::Down),
            "left" => Some(if rtl { Way::Right } else { Way::Left }),
            "right" => Some(if rtl { Way::Left } else { Way::Right }),
            _ => None,
        };
        match (focused, key) {
            (Some(Key::Password), "escape") => {
                self.forget_join(cx);
                window.focus(&self.all, cx);
            }
            (_, "escape") if self.headphones.open.is_some() => self.back_to_devices(window, cx),
            (_, "escape") => match self.menu {
                Some(menu) => {
                    self.open_menu(None, cx);
                    window.focus(&self.hands.focus(Key::opens(menu), cx), cx);
                }
                None => self.close(),
            },
            (Some(Key::Password), "enter") if !event.is_held => self.enter(cx),
            (Some(Key::Password), "backspace") if modifiers.control => self.password.clear(),
            (Some(Key::Password), "backspace") => self.password.erase(),
            (Some(Key::Password), "u") if modifiers.control => self.password.clear(),
            (Some(Key::Password), _) if way.is_none() && key != "tab" => {
                if let Some(text) = event.keystroke.key_char.as_ref().filter(|_| !modifiers.control && !modifiers.alt) {
                    self.password.write(text);
                }
            }
            (Some(Key::Level(level)), _) if self.slide(level, key, rtl, cx) => {}
            (Some(from), _) if let Some(way) = way => {
                let places = self.places.borrow();
                // A row can go while it has the keyboard, like that of an app that ends.
                let is_there = places.iter().any(|(key, _)| *key == from);
                match if is_there { Some(from) } else { self.menu.map(Key::opens) } {
                    Some(from) => layout::next(from, way, &places)
                        .into_iter()
                        .for_each(|next| window.focus(&self.hands.focus(next, cx), cx)),
                    None => window.focus_next(cx),
                }
            }
            (None, "up") => window.focus_prev(cx),
            (None, "down") => window.focus_next(cx),
            _ if focus::step(event, rtl, window, cx) => {}
            _ => return,
        }
        self.reveal(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    /// Scrolls the menu to the row that has the keyboard.
    fn reveal(&self, window: &Window, cx: &App) {
        if self.headphones.open.is_some() {
            return;
        }
        let (Some(menu), Some(key)) = (self.menu, self.hands.focused(window)) else { return };
        let style = self.style(window, cx);
        let mut top = px(0.);
        for line in self.lines(menu) {
            let high = style.em(line.high());
            let is_it = match (&line, key) {
                (line, Key::Row(number)) => line.clone().rows().iter().any(|row| row.does.number() == number),
                (line, Key::Level(level) | Key::Mute(level)) => line.level() == Some(level),
                (Line::Password, Key::Password) => true,
                _ => false,
            };
            if is_it {
                let scroll = self.scroll(menu);
                let seen = scroll.bounds().size.height;
                let to = (-scroll.offset().y).min(top).max(top + high - seen).max(px(0.));
                scroll.set_offset(point(px(0.), -to));
            }
            top += high;
        }
    }

    fn scroll(&self, menu: Menu) -> ScrollHandle {
        self.scrolls.borrow_mut().entry(menu).or_default().clone()
    }

    /// A press that nothing takes closes the menu.
    fn press_beside(&mut self, event: &MouseDownEvent, rtl: bool, window: &Window, cx: &mut Context<Self>) {
        let whole = self.style(window, cx).em(layout::WIDE);
        let at = if rtl { point(whole - event.position.x, event.position.y) } else { event.position };
        let is_on = |(_, place): &(Key, Bounds<Pixels>)| place.contains(&at);
        if self.headphones.open.is_none() && self.menu.is_some() && !self.places.borrow().iter().any(is_on) {
            self.open_menu(None, cx);
        }
    }

    /// The rows of the menu that is open.
    fn rows(&self) -> Vec<Row> {
        if let Some((_, set)) = self.headset() {
            return headphones::modes(set);
        }
        let lines = self.menu.map(|menu| self.lines(menu)).unwrap_or_default();
        lines.into_iter().flat_map(Line::rows).collect()
    }

    /// What is in a menu now.
    fn lines(&self, menu: Menu) -> Vec<Line> {
        let facts = &self.facts;
        let joins = self.joins.as_ref().map(|joins| (&*joins.name, joins.asks.is_some(), facts.refused(&joins.name)));
        menu.lines(&menu::From {
            known: &facts.machine,
            can_switch: self.can_switch,
            joins,
            all: self.every,
            is_awake: facts.awake == Some(None),
            outputs: &facts.outputs,
            inputs: &facts.inputs,
            apps: &facts.apps,
            away: &facts.away,
            nearby: facts.nearby.as_ref(),
        })
    }

    fn tiles(&self, cx: &App) -> Vec<Tile> {
        let facts = &self.facts;
        Tile::all(
            &self.order,
            Around {
                known: &facts.machine,
                is_dark: Look::of(cx).desktop.is_dark(),
                is_quiet: facts.is_quiet,
                night: facts.night,
                extra: facts.extra,
                awake: facts.awake_until.as_ref(),
                nearby: facts.nearby.as_ref(),
            },
        )
    }

    fn bands(&self, tiles: &[Tile]) -> Vec<Band> {
        let facts = &self.facts;
        let levels = [
            facts.speakers.as_ref().map(|_| Level::Out),
            facts.microphone.as_ref().filter(|_| facts.is_recording).map(|_| Level::In),
            facts.light.map(|_| Level::Light),
        ];
        let tiles: Vec<_> = tiles.iter().map(|tile| tile.what).collect();
        Band::all(levels.into_iter().flatten(), &tiles, self.is_away || !facts.away.is_empty())
    }

    /// Its lengths, which are smaller on a display that has no room for the rows and the least of a menu under them.
    fn style(&self, window: &Window, cx: &App) -> Style {
        let style = Look::of(cx).desktop.on(window);
        let wide = style.em(layout::WIDE);
        let rows = Layout::least(&self.bands(&self.tiles(cx)), |length| style.em(length));
        let high = rows + style.em(layout::GAP) + style.em(draw::LEAST);
        let high = self.headset_height().map_or(high, |height| high.max(style.em(height)));
        style.fitted(wide, self.room.width.min(wide * (self.room.height / high)))
    }

    /// As large as it is without a menu.
    fn size(&self, style: &Style, cx: &App) -> Size<Pixels> {
        let bands = self.bands(&self.tiles(cx));
        size(style.em(layout::WIDE), Layout::least(&bands, |length| style.em(length)))
    }

    /// Has the compositor show this much of the picture, from the commit on that this frame ends with.
    fn cut(&mut self, size: Size<Pixels>, high: Pixels, radius: Pixels) {
        let Some(surface) = &self.surface else { return };
        let all = Bounds { origin: point(px(0.), px(0.)), size };
        let frame = Bounds { size: dwerg_ui::gpui::size(size.width, high), ..all };
        let part =
            |kind, rect: Bounds<Pixels>| Part::new(kind, Driver::Track, rect.size, vec![(0, Stop::picture(rect))]);
        let parts = vec![part(Kind::Frame, frame), part(Kind::Picture, all)];
        if self.parts != parts {
            surface.role().set_radius(radius.into());
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }

    /// How loud or bright what a slider is for is, from 0 to 1 of the slider, with its icon and what it is called.
    fn level(&self, level: Level, is_rtl: bool) -> Option<(f64, Glyph, SharedString)> {
        let at = self.facts.level(level)?;
        let heard = if at.muted { 0. } else { at.volume };
        let (icon, name) = match level {
            Level::Out => (crate::osd::speaker(heard, is_rtl), words::VOLUME.into()),
            Level::In => {
                let name = if at.muted { "microphone-disabled-symbolic" } else { "audio-input-microphone-symbolic" };
                (Glyph::symbolic(nd_icons::Icon::MicVocal, name), words::MICROPHONE.into())
            }
            Level::Light => (crate::osd::BRIGHTNESS, words::BRIGHTNESS.into()),
            Level::Keys => (crate::osd::KEYS, words::KEYBOARD_LIGHT.into()),
            Level::App(id) => (crate::osd::speaker(heard, is_rtl), self.facts.app(id)?.name.clone().into()),
        };
        let share = match self.drag {
            Some((of, share)) if of == level => share,
            _ => at.volume / self.most(level),
        };
        Some((share.clamp(0., 1.), icon, name))
    }
}

impl Render for Quick {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = self.style(window, cx);
        // What nobody sees is where it belongs, for the next time.
        let time = style.time().filter(|_| self.is_seen);
        let em = |length| style.em(length);
        let tiles = self.tiles(cx);
        let bands = self.bands(&tiles);
        // A removed row no longer receives keys. Restore focus while its handle is still known.
        if self.menu == Some(Menu::Away)
            && let Some(Key::Row(number)) = self.hands.focused(window)
            && !self.rows().iter().any(|row| row.does.number() == number)
        {
            let target = if self.facts.away.is_empty() { self.all.clone() } else { self.hands.focus(Key::Away, cx) };
            window.focus(&target, cx);
        }
        if self.headset().is_none() && self.menu.is_some_and(|menu| !self.offers(menu, &bands, &tiles)) {
            self.stop(cx);
            self.menu = None;
            if self.headphones.open.is_some() {
                self.headphones = headphones::Panel::default();
                self.mark_headphones(false, cx);
                window.focus(&self.all, cx);
            }
        }
        self.places.borrow_mut().clear();
        if self.headphones.open.is_some() && self.headset().is_none() {
            self.back_to_devices(window, cx);
        }
        let panel = self.headset_height().map(em);
        let bluetooth = self.menu == Some(Menu::Of(What::Bluetooth));
        if bluetooth {
            // Wearing detection can disable the selected mode while the keyboard is on it.
            if let Some(Key::Row(number)) = self.hands.focused(window)
                && !self.rows().iter().any(|row| row.does.number() == number)
            {
                let key =
                    if self.headphones.open.is_some() { Key::HeadphonesBack } else { Key::Arrow(What::Bluetooth) };
                window.focus(&self.hands.focus(key, cx), cx);
            }
            let sets = &self.facts.machine.headphones;
            self.headphones.follow(sets, time, window);
            let models =
                || sets.iter().chain(self.facts.machine.nearby.iter().map(|it| &it.set)).chain(&self.moments.selected);
            self.headphones.art.retain(|name, _| models().any(|set| &set.model == name));
            for set in models() {
                if let Some(art) = window.use_asset::<draw::Art>(&set.model, cx) {
                    self.headphones.art.insert(set.model.clone(), art);
                }
            }
        }

        // What there is room for under the other rows.
        let room = self.room.height - Layout::least(&bands, em) - em(layout::GAP);
        let menus = bands.iter().flat_map(Band::menus).collect::<Vec<_>>();
        let mut cards = HashMap::new();
        for menu in menus {
            let is_open = self.menu == Some(menu);
            let share = self.whole.sample(Whole::Open(menu), px(if is_open { 100. } else { 0. }), time);
            if share <= px(0.) {
                self.whole.keep(|thing| *thing != Whole::High(menu));
                continue;
            }
            let lines = self.lines(menu);
            let wanted = draw::card_height(&lines, room, &style);
            let high = self.whole.sample(Whole::High(menu), wanted, time);
            cards.insert(menu, Unfolded { wanted, high, share: share.as_f32() / 100., lines });
        }
        let to = if self.menu.is_some() { 100. } else { 0. };
        let dim = self.whole.sample(Whole::Dim, px(to), time).as_f32() / 100.;
        if std::mem::replace(&mut self.is_away, cards.contains_key(&Menu::Away)) && !self.is_away {
            window.request_animation_frame();
        }
        let is_scanned = self.scanned.zip(time).is_none_or(|(at, now)| now - at > SCAN);
        if time.is_some_and(|now| self.whole.moving(now)) || !is_scanned && self.is_open {
            window.request_animation_frame();
        }
        let least = Layout::least(&bands, em);
        let of = |menu| cards.get(&menu).map_or((px(0.), 0.), |card: &Unfolded| (card.high, card.share));
        let layout = Layout::new(bands, of, em);

        let now = window.viewport_size();
        let most = self.room.height.max(px(1.));
        // While a menu moves the picture is as high as the popup gets, and it is cut.
        let open = self.menu.and_then(|menu| cards.get(&menu));
        let wanted =
            panel.unwrap_or_else(|| open.map_or(least, |card| least + em(layout::GAP) + card.wanted)).min(most);
        let high = panel.unwrap_or(layout.high).min(most);
        let picture =
            size(em(layout::WIDE), if high == wanted { wanted } else { wanted.max(high).max(now.height.min(most)) });
        if self.asked.replace(picture) != Some(picture) {
            window.defer(cx, move |window, _| window.resize(picture));
        }
        let high = high.min(now.height);

        let radius = em(RADIUS);
        let quick = cx.entity();
        let cut = canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let size = window.viewport_size();
                quick.update(cx, |quick, _| quick.cut(size, high, radius));
            },
        );
        let edge = div().absolute().top_0().left_0().w_full().h(high).rounded(radius);
        let edge = edge.border(style.shell.look.grid.hair()).border_color(style.shell.border);
        let draw = Draw { quick: self, style: &style, paint: style.quick(), time, window, cx };
        let content = if let Some((device, set)) = self.headset() {
            draw.headphones(device, set)
        } else {
            let mut rows = draw.rows(&layout, &tiles);
            if dim > 0. {
                rows.push(div().absolute().inset_0().bg(draw.paint.dim(dim)).into_any_element());
            }
            rows.extend(layout.cards.iter().filter_map(|(menu, row, place)| {
                let looks = *menu == Menu::Of(What::Wifi) && !is_scanned;
                Some(draw.card(*menu, *row, *place, cards.get(menu)?, looks))
            }));
            rows
        };
        let rtl = style.is_rtl();
        div()
            .id("quick-settings")
            .role(Name::Dialog)
            .aria_label(words::SYSTEM)
            .track_focus(&self.all)
            .on_key_down(cx.listener(move |quick, event, window, cx| quick.key(event, rtl, window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |quick, event, window, cx| quick.press_beside(event, rtl, window, cx)),
            )
            .relative()
            .size_full()
            .bg(style.shell.surface)
            .child(edge)
            .children(content)
            .children(bluetooth.then(|| draw.noise_events()))
            .child(cut.absolute().size_0())
    }
}

impl Quick {
    /// Whether what a menu opens from is still there.
    fn offers(&self, menu: Menu, bands: &[Band], tiles: &[Tile]) -> bool {
        match menu {
            Menu::Power => true,
            Menu::Out => bands.contains(&Band::Level(Level::Out)) && self.facts.has_more(Level::Out),
            Menu::In => bands.contains(&Band::Level(Level::In)) && self.facts.has_more(Level::In),
            Menu::Away => !self.facts.away.is_empty(),
            Menu::Of(what) => tiles.iter().any(|tile| tile.what == what && tile.has_menu),
        }
    }
}
