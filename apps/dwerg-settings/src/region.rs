//! System choices live on the machine. Only the appearance of the clocks belongs to the settings file.

use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, SystemTime},
};

use chrono::{Datelike, Local, TimeZone, Timelike};
use dwerg_settings::Record;
use dwerg_setup::{LocaleName, LocaleService, LocaleSettings, Place, TimeService, TimeSettings, Zones};
use dwerg_setup_ui::{
    language,
    zone_map::{self, Event, Map},
};
use futures_lite::{StreamExt, future::or};
use nd::{native::Role, prelude::*};
#[path = "region_surface.rs"]
mod surface;
pub(super) use surface::register;
use toml::Value;

use super::{Shown, View, dot, prefs, trouble};

const ZONE: &str = "Time Zone";
const LANGUAGE: &str = "Language";
const FORMATS: &str = "Formats";
const ADD: &str = "Add World Clock";
pub(super) const WORLD: &str = "clock.world-clocks";
static ZONES: LazyLock<Option<Zones>> = LazyLock::new(|| Zones::read().ok());

pub(super) fn form_fields(title: &str) -> &'static [&'static str] {
    match title {
        LANGUAGE | FORMATS => &["locale-search"],
        ZONE | ADD => &["city-search"],
        _ => &[],
    }
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub(super) struct ChangeClock(SharedString, i8);

#[derive(Default)]
pub(super) struct Region {
    time: Option<TimeSettings>,
    locale: Option<LocaleSettings>,
    original: Option<LocaleSettings>,
    locales: Vec<LocaleName>,
    pending: bool,
    time_error: Option<Change>,
    locale_error: Option<Change>,
    loaded: bool,
    watching: Option<async_channel::Sender<()>>,
    visit: u64,
    manual: Option<CivilDateTime>,
    selection: String,
    map: Map,
    map_width: f32,
    hover: Option<String>,
    pointer: Option<Place>,
    locating: bool,
    tick: bool,
}

#[derive(Clone)]
enum Change {
    Zone(String),
    Automatic(bool),
    Time(SystemTime),
    Language(String),
    Formats(String),
    LogOut,
}

impl Change {
    fn locale(&self) -> bool {
        matches!(self, Self::Language(_) | Self::Formats(_) | Self::LogOut)
    }

    async fn save(&self) -> Result<(), dwerg_setup::Error> {
        if matches!(self, Self::LogOut) {
            let bus = zbus::Connection::session().await?;
            dwerg_services::asked::ask_log_out(&bus).await?;
            return Ok(());
        }
        let bus = zbus::Connection::system().await?;
        let clock = TimeService::new(&bus);
        match self {
            Self::Zone(name) => clock.set_zone(name).await,
            Self::Automatic(on) => clock.set_ntp(*on).await,
            Self::Time(when) => clock.set_time(*when).await,
            Self::Language(name) => LocaleService::new(&bus).set_language(name).await,
            Self::Formats(name) => LocaleService::new(&bus).set_formats(name).await,
            Self::LogOut => Ok(()),
        }
    }
}

// A login can outlive the Settings process. Scope the original locale to that login.
fn marker() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    // A service activation may lack XDG_SESSION_ID even on the same display.
    use std::os::unix::fs::MetadataExt;
    let session = std::env::var_os("WAYLAND_DISPLAY")
        .and_then(|display| dir.join(display).metadata().ok())
        .map(|socket| format!("w{}t{}n{}", socket.ino(), socket.ctime(), socket.ctime_nsec()))
        .or_else(|| std::env::var("XDG_SESSION_ID").ok())?;
    if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(dir.join(format!("dwerg-locale-{session}")))
}

fn remembered(path: &Path) -> Option<LocaleSettings> {
    let value = std::fs::read_to_string(path).ok()?;
    let (language, formats) = value.split_once('\n')?;
    Some(LocaleSettings { language: language.into(), formats: formats.into() })
}

fn remember(path: &Path, original: &LocaleSettings) {
    if let Err(error) = std::fs::write(path, format!("{}\n{}", original.language, original.formats)) {
        tracing::warn!(%error, "could not remember the language of this session");
    }
}

async fn watch_clock(clock: TimeService, send: async_channel::Sender<TimeSettings>) {
    let Ok(mut changes) = clock.changes().await else { return };
    loop {
        if let Ok(value) = clock.read().await
            && send.send(value).await.is_err()
        {
            break;
        }
        if changes.next().await.is_none() {
            break;
        }
    }
}

fn receive_clock(view: WeakEntity<View>, visit: u64, values: async_channel::Receiver<TimeSettings>) {
    nd::system::spawn(async move { (values.recv().await, values) }, move |(result, values), cx| {
        if let Ok(time) = result {
            let _ = view.update(cx, |this, cx| {
                if this.region.visit == visit && this.region.watching.is_some() {
                    this.region.time = Some(time);
                    cx.notify();
                    receive_clock(view.clone(), visit, values);
                }
            });
        }
    });
}

fn local_time() -> CivilDateTime {
    let now = Local::now();
    CivilDateTime::date(now.year(), now.month() as u8, now.day() as u8).at(now.hour() as u8, now.minute() as u8, 0)
}

fn instant(date: CivilDateTime) -> Option<SystemTime> {
    Local
        .with_ymd_and_hms(date.year, date.month.into(), date.day.into(), date.hour.into(), date.minute.into(), 0)
        .single()
        .map(SystemTime::from)
        .filter(|time| *time >= SystemTime::UNIX_EPOCH)
}

impl Region {
    fn failed(&mut self, change: Change) {
        if change.locale() {
            self.locale_error = Some(change);
        } else {
            self.time_error = Some(change);
        }
    }
}

impl View {
    pub(super) fn read_region(cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        nd::system::spawn(
            async {
                let _ = LazyLock::force(&ZONES);
                let locales = dwerg_setup::installed_locales();
                let original = marker().as_deref().and_then(remembered);
                let Ok(bus) = zbus::Connection::system().await else { return (locales, None, None, None, original) };
                let time = TimeService::new(&bus).read().await.ok();
                let locale = LocaleService::new(&bus).read().await.ok();
                (locales, time, locale, Some(bus), original)
            },
            move |(locales, time, locale, bus, original), cx| {
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.region;
                    state.locales = locales;
                    state.loaded = true;
                    if !state.pending {
                        state.time = time;
                        if state.original.is_none() {
                            state.original = original.or_else(|| locale.clone());
                        }
                        state.locale = locale;
                    }
                    if let Some(bus) = bus
                        && state.watching.is_none()
                        && this.shown.page() == Some(dwerg_settings::Page::Region.id())
                    {
                        let (stop, closed) = async_channel::bounded(1);
                        let (send, values) = async_channel::bounded(1);
                        state.watching = Some(stop);
                        nd::system::spawn(
                            async move {
                                or(watch_clock(TimeService::new(&bus), send), async {
                                    let _ = closed.recv().await;
                                })
                                .await;
                            },
                            |(), _| {},
                        );
                        receive_clock(cx.weak_entity(), state.visit, values);
                    }
                    this.tick_clocks(cx);
                    cx.notify();
                });
            },
        );
    }

    pub(super) fn leave_region(&mut self) {
        self.region.visit += 1;
        self.region.watching = None;
    }

    fn tick_clocks(&mut self, cx: &mut Context<Self>) {
        if self.region.tick || self.shown.page() != Some(dwerg_settings::Page::Region.id()) {
            return;
        }
        self.region.tick = true;
        let this = cx.weak_entity();
        let seconds = 60 - u64::from(Local::now().second());
        nd::system::after(Duration::from_secs(seconds), move |cx| {
            let _ = this.update(cx, |this, cx| {
                this.region.tick = false;
                if this.shown.page() == Some(dwerg_settings::Page::Region.id()) {
                    this.tick_clocks(cx);
                    cx.notify();
                }
            });
        });
    }

    fn save_region(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.region.pending || self.is_locked(cx) {
            return;
        }
        self.region.pending = true;
        if change.locale() {
            self.region.locale_error = None;
        } else {
            self.region.time_error = None;
        }
        let original = self.region.original.clone();
        cx.notify();
        let this = cx.weak_entity();
        nd::system::spawn(
            async move {
                let result = change.save().await;
                if result.is_ok()
                    && matches!(change, Change::Language(_) | Change::Formats(_))
                    && let (Some(path), Some(original)) = (marker(), original)
                {
                    remember(&path, &original);
                }
                (result, change)
            },
            move |(result, change), cx| {
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.region;
                    state.pending = false;
                    match result {
                        Ok(()) => match change {
                            // Which formats go with a language is for the service to say.
                            Change::Language(_) | Change::Formats(_) => Self::read_region(cx),
                            Change::Zone(zone) => {
                                if let Some(time) = &mut state.time {
                                    time.zone = zone;
                                }
                            }
                            Change::Automatic(ntp) => {
                                if let Some(time) = &mut state.time {
                                    time.ntp = ntp;
                                }
                            }
                            Change::Time(_) => state.manual = None,
                            Change::LogOut => {}
                        },
                        Err(error) => {
                            tracing::warn!(%error, "could not apply the regional setting");
                            state.failed(change);
                        }
                    }
                    cx.notify();
                });
            },
        );
    }

    fn hour_format(&self, cx: &App) -> bool {
        match self.model.read(cx).now("clock.format").and_then(Value::as_str) {
            Some(hours) => hours == "24h",
            None => {
                dwerg_services::clock::ClockFormat::of_region(dwerg_services::clock::locale(|k| std::env::var(k).ok()))
                    .hours_24
            }
        }
    }

    fn choose_city(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(zones) = ZONES.as_ref() else { return };
        let Some(zone) = zones.named(&name) else { return };
        if self.shown == Shown::Region(ZONE) {
            let Ok(offset) = zones.offset(&name, SystemTime::now()) else { return };
            let reduced =
                cx.reduce_motion() || self.model.read(cx).now("motion.reduced").and_then(Value::as_bool) == Some(true);
            self.region.map.select(zone, offset.standard, reduced);
        }
        self.region.selection = name;
        self.region.hover = None;
        self.region.pointer = None;
        cx.notify();
    }

    fn open_region(&mut self, title: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Shown::Region(title), window, cx);
        let state = &mut self.region;
        state.selection.clear();
        state.map = Map::default();
        state.pointer = None;
        state.hover = None;
        if title == ZONE {
            let name = state.time.as_ref().map(|time| time.zone.as_str()).unwrap_or("UTC");
            let zone = ZONES.as_ref().and_then(|zones| zones.named(name));
            if let Some(zone) = zone {
                self.choose_city(zone.name.clone(), cx);
            }
        } else if let Some(locale) = &state.locale {
            if title == LANGUAGE {
                state.selection.clone_from(&locale.language);
            }
            if title == FORMATS {
                state.selection.clone_from(&locale.formats);
            }
        }
        cx.notify();
    }

    fn open_row(
        &self,
        title: &'static str,
        id: &'static str,
        value: Option<String>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        let open = move |window: &mut Window, cx: &mut App| {
            if !disabled {
                let _ = this.update(cx, |this, cx| this.open_region(title, window, cx));
            }
        };
        let click = open.clone();
        let icon = if title == ADD {
            Icon::symbolic("list-add-symbolic", Icon::Plus)
        } else {
            Icon::symbolic("go-next-symbolic", Icon::ChevronRight)
        };
        let button = icon_button(id, icon)
            .tab_stop(!disabled)
            .tooltip(title)
            .disabled(disabled)
            .on_click(move |_, window, cx| click(window, cx));
        let row = prefs::row(format!("{id}-row"), title).note(value).dimmed(disabled).on_press(open).control(button);
        row.build(cx)
    }

    pub(super) fn region_group(
        &self,
        title: &'static str,
        records: &[&'static Record],
        narrow: bool,
        cx: &Context<Self>,
    ) -> prefs::Group {
        let state = &self.region;
        let disabled = self.is_locked(cx) || state.pending;
        let mut group = prefs::group(Some(title.into()));
        let mut rows = Vec::new();
        if title == "Language and Formats" {
            let locale = state.locale.as_ref();
            for (name, id, value) in
                [(LANGUAGE, "language", locale.map(|l| &l.language)), (FORMATS, "formats", locale.map(|l| &l.formats))]
            {
                let value = value.map(|name| LocaleName::of(name).label).filter(|label| !label.is_empty());
                rows.push(self.open_row(name, id, value, disabled || locale.is_none(), cx));
            }
        }
        for &record in records {
            if record.key == WORLD {
                group = group.beside(dot(record, self.model.read(cx), cx));
                rows.extend(self.world_rows(cx));
                rows.push(self.open_row(ADD, WORLD, None, self.is_locked(cx), cx));
                rows.extend(trouble(WORLD, &self.model, cx));
                continue;
            }
            rows.push(self.row(record, &record.key, narrow, cx));
            if record.key == "clock.automatic-zone" {
                let automatic = self.model.read(cx).now(&record.key).and_then(Value::as_bool) == Some(true);
                let name = state.time.as_ref().map(|time| {
                    ZONES
                        .as_ref()
                        .and_then(|z| z.named(&time.zone))
                        .map(zone_map::label)
                        .unwrap_or_else(|| time.zone.clone())
                });
                rows.push(self.open_row(ZONE, "time-zone", name, disabled || automatic || state.time.is_none(), cx));
                let unavailable = disabled || state.time.as_ref().is_none_or(|t| !t.can_ntp);
                let sync = switch("automatic-time")
                    .tab_stop(!unavailable)
                    .label("Automatic Time")
                    .checked(state.time.as_ref().is_some_and(|t| t.ntp))
                    .disabled(unavailable)
                    .on_toggle(cx.listener(|this, toggle: &Toggled, _, cx| {
                        this.save_region(Change::Automatic(toggle.checked), cx)
                    }));
                rows.push(prefs::row("automatic-time-row".into(), "Automatic Time").control(sync).build(cx));
                if state.time.as_ref().is_some_and(|t| !t.ntp) {
                    rows.extend(self.manual_time(disabled, cx));
                }
                if state.time_error.is_some() || state.loaded && state.time.is_none() {
                    rows.push(self.region_error(
                        "time-error",
                        state.time_error.as_ref(),
                        "Date and time settings are unavailable.",
                        cx,
                    ));
                }
            }
        }
        if title == "Language and Formats" && (state.locale_error.is_some() || state.loaded && state.locale.is_none()) {
            rows.push(self.region_error(
                "locale-error",
                state.locale_error.as_ref(),
                "Language and format settings are unavailable.",
                cx,
            ));
        }
        if title == "Language and Formats" && state.locale.is_some() && state.locale != state.original {
            let logout = button("locale-logout", "Log Out…")
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, _, cx| this.save_region(Change::LogOut, cx)));
            rows.push(prefs::row("locale-logout-row".into(), "Log out to apply changes").control(logout).build(cx));
        }
        group.rows(rows)
    }

    fn region_error(
        &self,
        id: &'static str,
        failed: Option<&Change>,
        unavailable: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let message = match failed {
            Some(Change::Language(_)) => "Couldn’t change the language.",
            Some(Change::Formats(_)) => "Couldn’t change the formats.",
            Some(Change::LogOut) => "Couldn’t open Log Out.",
            Some(Change::Time(_)) => "Couldn’t set the date and time.",
            Some(Change::Zone(_)) => "Couldn’t set the time zone.",
            Some(Change::Automatic(_)) => "Couldn’t change Automatic Time.",
            None => unavailable,
        };
        let retry = failed.cloned();
        let disabled = self.region.pending || self.is_locked(cx);
        let button = button(format!("{id}-retry"), "Try Again").tab_stop(!disabled).disabled(disabled).on_click(
            cx.listener(move |this, _, _, cx| {
                if let Some(change) = &retry {
                    this.save_region(change.clone(), cx);
                } else {
                    Self::read_region(cx);
                }
            }),
        );
        prefs::row(id.into(), message).control(button).build(cx)
    }

    fn manual_time(&self, disabled: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let date = self.region.manual.unwrap_or_else(local_time);
        let mut rows = Vec::new();
        for (id, label, mode) in
            [("manual-date", "Date", DatePickerMode::Date), ("manual-time", "Time", DatePickerMode::Time)]
        {
            let field = date_picker(id, date)
                .tab_stop(!disabled)
                .mode(mode)
                .label(label)
                .disabled(disabled)
                .presentation(DatePickerStyle::Stepper)
                .on_change(cx.listener(move |this, event: &DateChanged, _, cx| {
                    if matches!(this.region.time_error, Some(Change::Time(_))) {
                        this.region.time_error = None;
                    }
                    let value = event.value;
                    this.region.manual = Some(if mode == DatePickerMode::Date {
                        value.at(date.hour, date.minute, 0)
                    } else {
                        date.at(value.hour, value.minute, 0)
                    });
                    cx.notify();
                }));
            rows.push(prefs::row(format!("{id}-row"), label).control(field).build(cx));
        }
        if let Some(value) = self.region.manual {
            let time = instant(value);
            let set = button("set-time", "Set")
                .tab_stop(!disabled && time.is_some())
                .disabled(disabled || time.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(time) = time {
                        this.save_region(Change::Time(time), cx);
                    }
                }));
            let label = if time.is_none() { "Choose a valid local date and time" } else { "Set Date and Time" };
            rows.push(prefs::row("set-time-row".into(), label).control(set).build(cx));
        }
        rows
    }

    fn cities(&self, cx: &App) -> Vec<String> {
        self.model
            .read(cx)
            .now(WORLD)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    }

    fn world_rows(&self, cx: &App) -> Vec<AnyElement> {
        let cities = self.cities(cx);
        let now = SystemTime::now();
        let hours = self.hour_format(cx);
        cities
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let city = ZONES
                    .as_ref()
                    .and_then(|zones| zones.named(name))
                    .map(|zone| zone.city.clone())
                    .unwrap_or_else(|| name.clone());
                let time =
                    ZONES.as_ref().and_then(|zones| zones.offset(name, now).ok()).map(|offset| offset.time(now, hours));
                let (id, last) = (SharedString::from(name.clone()), cities.len() - 1);
                let menu = move |menu: ContextMenu| {
                    menu.entry(MenuItem::action("Move Up", ChangeClock(id.clone(), -1)).enabled(index > 0))
                        .entry(MenuItem::action("Move Down", ChangeClock(id.clone(), 1)).enabled(index < last))
                        .separator()
                        .entry(MenuItem::action("Remove", ChangeClock(id.clone(), 0)))
                };
                let options =
                    prefs::menu_button(format!("city-{index}"), format!("{city}, options"), Icon::Ellipsis, menu)
                        .tab_stop(!self.is_locked(cx))
                        .disabled(self.is_locked(cx));
                prefs::row(format!("city-{index}-row"), city).note(time).control(options).build(cx)
            })
            .collect()
    }

    pub(super) fn change_clock(&mut self, ChangeClock(name, step): &ChangeClock, cx: &mut Context<Self>) {
        if self.is_locked(cx) {
            return;
        }
        let mut cities = self.cities(cx);
        let Some(index) = cities.iter().position(|city| city == &**name) else { return };
        if *step == 0 {
            cities.remove(index);
        } else if let Some(next) = index.checked_add_signed(isize::from(*step)).filter(|n| *n < cities.len()) {
            cities.swap(index, next);
        }
        self.model.update(cx, |model, cx| model.set(WORLD, Some(cities.into()), cx));
    }

    fn cannot_apply(&self, title: &str, cx: &App) -> bool {
        let selection = &self.region.selection;
        self.region.pending
            || self.is_locked(cx)
            || selection.is_empty()
            || match title {
                ZONE => {
                    self.region.time.as_ref().is_some_and(|time| time.zone == *selection)
                        || self.model.read(cx).now("clock.automatic-zone").and_then(Value::as_bool) == Some(true)
                }
                ADD => self.cities(cx).contains(selection),
                LANGUAGE => self.region.locale.as_ref().is_none_or(|locale| locale.language == *selection),
                _ => self.region.locale.as_ref().is_none_or(|locale| locale.formats == *selection),
            }
    }

    pub(super) fn region_apply(&self, title: &'static str, cx: &Context<Self>) -> Button {
        let disabled = self.cannot_apply(title, cx);
        button("apply-region", if title == ADD { "Add" } else { "Apply" })
            .variant(ButtonVariant::Accent)
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| {
                if disabled {
                    return;
                }
                let name = this.region.selection.clone();
                match title {
                    ADD => {
                        let mut cities = this.cities(cx);
                        if !cities.contains(&name) {
                            cities.push(name);
                            this.model.update(cx, |model, cx| model.set(WORLD, Some(cities.into()), cx));
                        }
                    }
                    ZONE => this.save_region(Change::Zone(name), cx),
                    LANGUAGE => this.save_region(Change::Language(name), cx),
                    _ => this.save_region(Change::Formats(name), cx),
                }
                this.finish_page(window, cx);
            }))
    }

    fn map_event(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        let Some(zones) = ZONES.as_ref() else { return };
        match *event {
            Event::Pick(place) => {
                if let Some(zone) = zones.at(place) {
                    self.choose_city(zone.name.clone(), cx);
                    window.focus("zone-map");
                }
            }
            Event::Hover(place) => {
                self.region.pointer = place;
                if place.is_none() && self.region.hover.take().is_some() {
                    cx.notify();
                }
                self.locate(zones, cx);
            }
        }
    }

    fn locate(&mut self, zones: &'static Zones, cx: &mut Context<Self>) {
        let Some(place) = self.region.pointer else { return };
        if self.region.locating {
            return;
        }
        self.region.locating = true;
        let this = cx.weak_entity();
        nd::system::spawn(async move { zones.at(place).map(|zone| zone.name.clone()) }, move |name, cx| {
            let _ = this.update(cx, |this, cx| {
                this.region.locating = false;
                if this.region.pointer != Some(place) {
                    this.locate(zones, cx);
                } else if this.region.hover != name {
                    this.region.hover = name;
                    cx.notify();
                }
            });
        });
    }

    fn map(&self, zones: &'static Zones, cx: &Context<Self>) -> AnyElement {
        let map = self.region.map.clone();
        let height = zone_map::height(if self.region.map_width > 0. { self.region.map_width } else { 568. });
        let image = nd_ui::NativeElement::new::<Map>("zone-image", map).size_full().on(cx.listener(Self::map_event));
        let name = self
            .region
            .hover
            .as_deref()
            .or_else(|| (!self.region.selection.is_empty()).then_some(self.region.selection.as_str()))
            .or_else(|| self.region.time.as_ref().map(|time| time.zone.as_str()))
            .unwrap_or("UTC");
        let detail = zone_map::detail(zones, name, SystemTime::now(), self.hour_format(cx), cx);
        let label = zones.named(&self.region.selection).map(zone_map::label).unwrap_or_default();
        let map = div()
            .id("zone-map")
            .role(Role::Group, format!("Time zone map, {label}. Use arrow keys to select a city."))
            .focusable()
            .key_context("ZoneMap")
            .on_action(cx.listener(|this, _: &nd::actions::Confirm, window, cx| {
                if !this.cannot_apply(ZONE, cx) {
                    this.save_region(Change::Zone(this.region.selection.clone()), cx);
                    this.finish_page(window, cx);
                }
            }))
            .relative()
            .on_resize(cx.listener(|this, size: &nd_ui::Resized, _, cx| {
                if size.width > 0. && this.region.map_width != size.width {
                    this.region.map_width = size.width;
                    cx.notify();
                }
            }))
            .w_full()
            .h(px(height))
            .flex_none()
            .on_action(cx.listener(move |this, step: &zone_map::Move, _, cx| {
                let from = zones.named(&this.region.selection).map(|zone| zone.place).unwrap_or_default();
                if let Some(zone) = zone_map::neighbour(zones, from, step) {
                    this.choose_city(zone.name.clone(), cx);
                }
            }))
            .on_action(cx.listener(|this, typed: &zone_map::Type, window, cx| {
                this.names.update(cx, |field, cx| field.set_text(typed.0.to_string(), window, cx));
                window.focus("city-search");
            }))
            .child(image)
            .child(dwerg_setup_ui::navigation::ring("zone-map".into()));
        v_flex().w_full().gap(px(12.)).child(map).child(detail).into_any_element()
    }

    pub(super) fn region_picker(&self, title: &'static str, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let selected = &self.region.selection;
        let mut parts = Vec::new();
        if matches!(title, LANGUAGE | FORMATS) {
            if title == FORMATS && !selected.is_empty() {
                parts.push(language::examples(selected, SystemTime::now(), cx));
            }
            parts.push(language::list(
                &self.region.locales,
                &self.names,
                selected,
                cx.listener(|this, to: &SourceSelected, _, cx| {
                    this.region.selection = to.id.to_string();
                    cx.notify();
                }),
                cx,
            ));
        } else if let Some(zones) = ZONES.as_ref() {
            let query = self.names.read(cx).text().trim();
            let city =
                zone_map::search(&self.names).on_submit(cx.listener(move |this, event: &TextSubmitted, window, cx| {
                    let skip = if title == ADD { this.cities(cx) } else { Vec::new() };
                    if let Some(zone) = zones.search(&event.text).iter().find(|zone| !skip.contains(&zone.name)) {
                        this.choose_city(zone.name.clone(), cx);
                        if title == ZONE {
                            this.names.update(cx, |field, cx| field.set_text("", window, cx));
                            window.focus("zone-map");
                        }
                    }
                }));
            parts.push(city.into_any_element());
            if query.is_empty() && title == ZONE {
                parts.push(self.map(zones, cx));
                return prefs::page(title.into(), narrow, parts);
            }
            let skip = if title == ADD { self.cities(cx) } else { Vec::new() };
            if title == ADD && !selected.is_empty() {
                parts.push(zone_map::detail(zones, selected, SystemTime::now(), self.hour_format(cx), cx));
            }
            let results = zone_map::results(
                zones,
                query,
                &skip,
                selected,
                {
                    let this = cx.weak_entity();
                    move |to, activate, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.choose_city(to.id.to_string(), cx);
                            if activate && title == ZONE {
                                this.names.update(cx, |field, cx| field.set_text("", window, cx));
                                window.focus("zone-map");
                            }
                        });
                    }
                },
                cx,
            );
            parts.push(div().flex_1().min_h_0().w_full().child(results).into_any_element());
        } else {
            parts.push(text("Time zones aren’t available").into_any_element());
        }
        prefs::still_page(title.into(), narrow, parts)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a missing control ends the test")]

    use super::{super::daemon, *};
    use nd::test::{TestApp, click};

    #[nd::test]
    fn returning_to_a_disabled_opener_waits_unless_focus_moves(cx: &mut TestApp) {
        let dir = tempfile::tempdir().unwrap();
        let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, dwerg_settings::Page::Region);
        let root = window.root();
        let id = window.id();
        root.update(cx, |this, cx| {
            this.region.loaded = true;
            this.region.time =
                Some(TimeSettings { zone: "Europe/Madrid".into(), ntp: false, can_ntp: true, is_synchronized: false });
            cx.notify();
        });
        cx.run_until_idle();
        for target in ["time-zone", "clock.format"] {
            assert!(cx.focus_id(id, "time-zone"));
            click(cx, id, "time-zone");
            root.update(cx, |this, _| this.region.pending = true);
            assert!(cx.dispatch_action(id, &super::super::Back));
            cx.run_until_idle();
            let zone = cx.node_with_id(id, "time-zone").unwrap().0;
            assert!(!cx.focus_order(id).contains(&zone));
            assert_ne!(cx.focused(id), Some(zone));
            if target != "time-zone" {
                assert!(cx.focus_id(id, target));
            }
            root.update(cx, |this, cx| {
                this.region.pending = false;
                cx.notify();
            });
            cx.run_until_idle();
            assert_eq!(cx.focused(id), Some(cx.node_with_id(id, target).unwrap().0));
        }
    }

    #[nd::test]
    fn tab_reaches_the_controls_and_typing_on_the_map_searches(cx: &mut TestApp) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        std::fs::write(&file, "clock.world-clocks = ['Asia/Tokyo','Europe/Madrid']").unwrap();
        let (model, _news) = crate::Model::open(&file, None);
        let model = cx.new(|_| model);
        let window = crate::open(cx, model, dwerg_settings::Page::Region);
        let root = window.root();
        root.update(cx, |this, cx| {
            this.region.loaded = true;
            cx.notify();
        });
        cx.run_until_idle();
        let unavailable = nd::test::text(cx, window.id());
        assert!(unavailable.contains("Date and time settings are unavailable."));
        assert!(unavailable.contains("Language and format settings are unavailable."));
        root.update(cx, |this, cx| {
            let time = TimeSettings { zone: "Europe/Madrid".into(), ntp: false, can_ntp: true, is_synchronized: false };
            let locale = LocaleSettings { language: "es_ES.UTF-8".into(), formats: "es_ES.UTF-8".into() };
            this.region.time = Some(time);
            this.region.locale = Some(locale.clone());
            this.region.original = Some(locale);
            this.region.locales = ["es_ES.UTF-8", "en_US.UTF-8"].map(LocaleName::of).to_vec();
            cx.notify();
        });
        cx.run_until_idle();
        let id = window.id();
        let reachable = |cx: &TestApp, names: &[&str]| {
            let order = cx.focus_order(id);
            for name in names {
                let node = cx.node_with_id(id, name).unwrap_or_else(|| panic!("{name} missing")).0;
                assert!(order.contains(&node), "{name} cannot be reached by Tab");
            }
        };
        reachable(
            cx,
            &[
                "clock.automatic-zone",
                "time-zone",
                "automatic-time",
                "manual-date",
                "manual-time",
                "clock.format",
                "clock.date",
                "clock.weekday",
                "clock.seconds",
                "clock.week-numbers",
                "language",
                "formats",
                "clock.first-day",
                WORLD,
                "city-0",
                "city-1",
            ],
        );
        assert!(cx.node_with_id(id, "locale-logout").is_none());
        root.update(cx, |this, cx| {
            this.region.manual = Some(CivilDateTime::date(2026, 12, 5).at(8, 24, 0));
            this.region.locale.as_mut().unwrap().language = "en_US.UTF-8".into();
            cx.notify();
        });
        cx.run_until_idle();
        reachable(cx, &["set-time", "locale-logout"]);
        assert!(cx.dispatch_action(id, &ChangeClock("Asia/Tokyo".into(), 1)));
        cx.run_until_idle();
        assert_eq!(root.read(cx).cities(cx), ["Europe/Madrid", "Asia/Tokyo"]);
        assert!(cx.dispatch_action(id, &ChangeClock("Asia/Tokyo".into(), 0)));
        cx.run_until_idle();
        assert_eq!(root.read(cx).cities(cx), ["Europe/Madrid"]);
        for from in ["language", "formats", WORLD] {
            assert!(cx.focus_id(id, from));
            click(cx, id, from);
            if from == WORLD {
                let tree = cx.semantic_window(id).unwrap();
                let order = cx.focus_order(id);
                let choices = tree.root.iter().filter(|n| n.test_id.as_ref().is_some_and(|s| s.starts_with("cities-")));
                assert_eq!(choices.filter(|n| order.contains(&n.id)).count(), 1);
                assert!(cx.focus_id(id, "cities-results"));
                cx.dispatch_keystroke(id, &gpui::Keystroke::parse("down").unwrap());
                cx.run_until_idle();
                assert!(!root.read(cx).region.selection.is_empty());
                assert!(cx.focus_order(id).contains(&cx.focused(id).unwrap()));
            }
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse("escape").unwrap());
            cx.run_until_idle();
            assert_eq!(cx.focused(id), Some(cx.node_with_id(id, from).unwrap().0), "{from}");
        }
        assert!(cx.focus_id(id, "time-zone"));
        click(cx, id, "time-zone");
        cx.run_until_idle();
        reachable(cx, &["city-search", "zone-map"]);
        let image = cx.node_with_id(id, "zone-image").unwrap().0;
        cx.emit(image, Event::Pick(Place { latitude: 28.1, longitude: -15.4 }));
        cx.run_until_idle();
        assert_eq!(root.read(cx).region.selection, "Atlantic/Canary");
        assert!(cx.focus_id(id, "zone-map"));
        cx.dispatch_keystroke(id, &gpui::Keystroke::parse("right").unwrap());
        cx.run_until_idle();
        assert_ne!(root.read(cx).region.selection, "Atlantic/Canary");
        reachable(cx, &["apply-region"]);
        cx.dispatch_keystroke(id, &gpui::Keystroke::parse("t").unwrap());
        cx.run_until_idle();
        assert_eq!(&**root.read(cx).names.read(cx).text(), "t");
        assert!(cx.focus_id(id, "cities-results"));
        cx.dispatch_keystroke(id, &gpui::Keystroke::parse("down").unwrap());
        cx.run_until_idle();
        cx.dispatch_keystroke(id, &gpui::Keystroke::parse("enter").unwrap());
        cx.run_until_idle();
        reachable(cx, &["zone-map"]);
        assert!(cx.dispatch_action(id, &super::super::Back));
        cx.run_until_idle();
        assert_eq!(cx.focused(id), Some(cx.node_with_id(id, "time-zone").unwrap().0));
        click(cx, id, "formats");
        cx.run_until_idle();
        reachable(cx, &["locale-search"]);
        assert_eq!(cx.focused(id), Some(cx.node_with_id(id, "locale-search").unwrap().0));
        assert!(cx.node_with_id(id, "formats-preview").is_some());
        assert!(cx.focus_id(id, "locales-results"));
        cx.dispatch_keystroke(id, &gpui::Keystroke::parse("down").unwrap());
        cx.run_until_idle();
        assert_eq!(root.read(cx).region.selection, "en_US.UTF-8");
        reachable(cx, &["apply-region"]);
    }

    #[nd::test]
    fn region_follows_the_clock_and_offers_logout_after_reopening(cx: &mut TestApp) {
        use async_io::block_on;
        use dwerg_services::asked::{Asks, Request};
        use std::{process::Command, time::Instant};

        // Settings opens both buses itself. Keep their addresses private to this test process.
        let Ok(guid) = std::env::var("DWERG_TEST_REGION_GUID") else {
            let bus = daemon::Bus::start();
            let server = block_on(bus.connect());
            let runtime = tempfile::tempdir().unwrap();
            let _socket = std::os::unix::net::UnixListener::bind(runtime.path().join("wayland-test")).unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "window::region::tests::region_follows_the_clock_and_offers_logout_after_reopening"])
                .env("DBUS_SYSTEM_BUS_ADDRESS", bus.address())
                .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
                .env("DWERG_TEST_REGION_GUID", server.server_guid().as_str())
                .env("XDG_RUNTIME_DIR", runtime.path())
                .env("WAYLAND_DISPLAY", "wayland-test")
                .env("XDG_SESSION_ID", "test")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        };
        struct Language(Vec<String>);
        #[zbus::interface(name = "org.freedesktop.locale1")]
        impl Language {
            #[zbus(property)]
            fn locale(&self) -> Vec<String> {
                self.0.clone()
            }

            fn set_locale(&mut self, values: Vec<String>, _interactive: bool) {
                self.0 = values;
            }
        }

        struct Clock(String);
        #[zbus::interface(name = "org.freedesktop.timedate1")]
        impl Clock {
            #[zbus(property)]
            fn timezone(&self) -> &str {
                &self.0
            }

            async fn set_timezone(
                &mut self,
                zone: &str,
                _interactive: bool,
                #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
            ) -> zbus::fdo::Result<()> {
                self.0 = zone.into();
                self.timezone_changed(&emitter).await?;
                Ok(())
            }
        }
        let service = block_on(zbus::Connection::system()).unwrap();
        assert_eq!(service.server_guid().as_str(), guid);
        let mut shell = block_on(Asks::start_on(zbus::connection::Builder::session().unwrap())).unwrap();
        block_on(async {
            let server = service.object_server();
            server.at("/org/freedesktop/timedate1", Clock("UTC".into())).await.unwrap();
            server.at("/org/freedesktop/locale1", Language(vec!["LANG=en_GB.UTF-8".into()])).await.unwrap();
            service.request_name("org.freedesktop.timedate1").await.unwrap();
            service.request_name("org.freedesktop.locale1").await.unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let open = |cx: &mut TestApp| {
            let (model, _news) = crate::Model::open(&dir.path().join("settings.toml"), None);
            let model = cx.new(|_| model);
            crate::open(cx, model, dwerg_settings::Page::Region)
        };
        let window = open(cx);
        let root = window.root();
        let until = |cx: &mut TestApp, check: fn(&Region) -> bool| {
            let end = Instant::now() + Duration::from_secs(5);
            while !check(&root.read(cx).region) {
                assert!(Instant::now() < end, "the region page did not update");
                nd::system::run_pending(cx);
                cx.run_until_idle();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        until(cx, |state| state.locale.is_some() && state.time.is_some());
        assert!(cx.node_with_id(window.id(), "locale-logout").is_none());
        block_on(TimeService::new(&service).set_zone("Europe/Madrid")).unwrap();
        until(cx, |state| state.time.as_ref().is_some_and(|time| time.zone == "Europe/Madrid"));
        let id = window.id();
        assert!(cx.focus_id(id, "time-zone"));
        click(cx, id, "time-zone");
        assert!(cx.focus_id(id, "zone-map"));
        for key in ["right", "enter"] {
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
            cx.run_until_idle();
        }
        until(cx, |state| !state.pending);
        assert!(cx.node_with_id(id, "zone-map").is_none());
        assert_eq!(cx.focused(id), Some(cx.node_with_id(id, "time-zone").unwrap().0));
        root.update(cx, |view, cx| {
            view.region.failed(Change::Language("es_ES.UTF-8".into()));
            cx.notify();
        });
        cx.run_until_idle();
        click(cx, window.id(), "locale-error-retry");
        until(cx, |state| state.locale.as_ref().is_some_and(|locale| locale.language == "es_ES.UTF-8"));
        let file = marker().unwrap();
        assert_ne!(file.file_name().unwrap(), "dwerg-locale-test");
        assert_eq!(remembered(&file).unwrap().language, "en_GB.UTF-8");
        cx.close_window(window.id());
        let again = open(cx);
        let end = Instant::now() + Duration::from_secs(5);
        while cx.node_with_id(again.id(), "locale-logout").is_none() {
            assert!(Instant::now() < end, "missing Log Out after reopening");
            nd::system::run_pending(cx);
            cx.run_until_idle();
            std::thread::sleep(Duration::from_millis(5));
        }
        click(cx, again.id(), "locale-logout");
        cx.run_until_idle();
        block_on(async {
            let timeout = async {
                async_io::Timer::after(Duration::from_secs(5)).await;
                Ok(None)
            };
            let Some(Request::AskLogOut(answer)) = or(shell.next(), timeout).await.unwrap() else {
                panic!("Log Out did not ask the shell");
            };
            answer.give(Ok(())).await;
        });
    }

    #[test]
    fn failures_stay_with_their_group_and_keep_the_typed_date() {
        let date = CivilDateTime::date(2026, 12, 5).at(8, 24, 0);
        let mut region = Region { manual: Some(date), ..Region::default() };
        region.failed(Change::Language(String::new()));
        assert!(region.locale_error.is_some() && region.time_error.is_none());
        region.failed(Change::Time(SystemTime::UNIX_EPOCH));
        assert!(region.locale_error.is_some() && region.time_error.is_some());
        assert_eq!(region.manual, Some(date));
    }

    #[test]
    fn invalid_day_is_not_rolled_into_the_next_month() {
        assert!(instant(CivilDateTime::date(2026, 2, 29)).is_none());
    }
}
