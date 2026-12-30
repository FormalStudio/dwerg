//! What the shell does for plugins that have permissions: it fetches, keeps, waits and reminds. The script is only asked what
//! to fetch and what to show, each time in a process of its own.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use dwerg_plugin_api::{self as api, Kind, MOST_REMINDERS, Plugin, Reminder as At, Section, View};
use dwerg_services::{
    bus,
    calendar::Month,
    calendars::{self, Event, Login, Sources, Store},
    clock::{self, ClockFormat, NaiveDate},
    feeds::{self, Feed, Reply},
    location,
    online::{self, Way},
    reminders::{self, Clock as _, Coming, Reminder, Wall},
};
use dwerg_settings::{Clock, Hours};
use dwerg_setup::Zones;
use dwerg_ui::gpui::{App, AppContext, BackgroundExecutor, Context, Entity, Global, Task};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Host, call, watch};

const DAY: i64 = 86_400;
/// How far ahead reminders are looked for. An event can ask for one weeks before.
const AHEAD: i64 = 36 * DAY;
/// As many events as fit in what a script is given.
const MOST_EVENTS: usize = 2000;
/// How long after somebody was not there they are asked again.
const AGAIN: Duration = Duration::from_secs(300);

/// The user's events of the months that are looked at.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Agenda {
    pub events: Vec<Event>,
    /// The days that have any.
    pub days: HashSet<NaiveDate>,
}

impl Agenda {
    fn new(events: Vec<Event>) -> Self {
        let mut days = HashSet::new();
        for (first, last) in events.iter().filter_map(|event| event.span(&clock::now().timezone())) {
            // Something of years has no more dots than anybody looks at.
            days.extend(first.iter_days().take_while(|day| *day <= last).take(400));
        }
        Self { events, days }
    }

    /// What is on a day, with that of the whole day first.
    pub fn of(&self, day: NaiveDate) -> Vec<&Event> {
        let zone = clock::now().timezone();
        let is_on = |event: &&Event| event.span(&zone).is_some_and(|(first, last)| first <= day && day <= last);
        let mut events: Vec<_> = self.events.iter().filter(is_on).collect();
        events.sort_by_key(|event| (event.days.is_none(), event.starts));
        events
    }
}

/// What the plugins have to show.
#[derive(Default)]
pub(crate) struct Board {
    pub(super) views: BTreeMap<String, View>,
    pub agenda: Option<Rc<Agenda>>,
    enabled: Vec<Plugin>,
    clock: Clock,
    month: Option<NaiveDate>,
    works: Option<(Sender<Ask>, Task<()>)>,
}

struct There(Entity<Board>);

impl Global for There {}

/// The one of this shell.
pub(crate) fn board(cx: &mut App) -> Entity<Board> {
    if let Some(There(board)) = cx.try_global() {
        return board.clone();
    }
    let board = cx.new(|_| Board::default());
    cx.set_global(There(board.clone()));
    board
}

/// The clock of the user is this now, with the cities of the world.
pub(crate) fn set(clock: &Clock, cx: &mut App) {
    board(cx).update(cx, |board, _| {
        if board.clock != *clock {
            board.clock = clock.clone();
            board.ask(Ask::Clock(clock.clone()));
        }
    });
}

/// What makes the worker look again.
enum Ask {
    Plugins(Vec<Plugin>),
    Clock(Clock),
    Month(NaiveDate),
    /// The settings of a plugin, the time, the keyring or the network.
    Look,
    Place(location::Place),
}

/// What it has found.
enum Found {
    View(String, View),
    Agenda(String, Option<Agenda>),
}

impl Board {
    /// The sections for the calendar menu, plugin by plugin.
    pub fn sections(&self) -> impl Iterator<Item = (&String, &Section)> {
        self.views.iter().filter_map(|(id, view)| Some((id, view.section.as_ref()?)))
    }

    /// The calendar shows another month.
    pub fn look_at(&mut self, month: Month) {
        let day = month.first();
        if self.month != Some(day) {
            self.month = Some(day);
            self.ask(Ask::Month(day));
        }
    }

    fn ask(&self, what: Ask) {
        if let Some((asks, _)) = &self.works {
            asks.try_send(what).ok();
        }
    }

    /// These are turned on now. What another one showed goes at once.
    pub(super) fn enable(&mut self, plugins: Vec<Plugin>, host: Host, cx: &mut Context<Self>) {
        if self.enabled == plugins {
            return;
        }
        self.enabled = plugins.clone();
        self.views.retain(|id, _| plugins.iter().any(|plugin| plugin.manifest.id == *id));
        if !plugins.iter().any(|plugin| plugin.manifest.permissions.events) {
            self.agenda = None;
        }
        cx.notify();
        if plugins.is_empty() {
            self.works = None;
            return;
        }
        if self.works.is_some() {
            return self.ask(Ask::Plugins(plugins));
        }
        let (asks, asked) = async_channel::unbounded();
        let (tells, told) = async_channel::unbounded();
        let worker = cx.background_executor().clone();
        let mut works = Worker {
            host,
            executor: worker.clone(),
            asks: asks.clone(),
            tells,
            plugins: Vec::new(),
            clock: self.clock.clone(),
            month: self.month,
            online: Online::default(),
            place: None,
            zones: Zones::read().ok(),
            tasks: Tasks::default(),
            reminds: None,
            next: None,
        };
        asks.try_send(Ask::Plugins(plugins)).ok();
        let task = cx.spawn(async move |board, cx| {
            let _work = worker.spawn(async move { works.run(asked).await });
            while let Ok(found) = told.recv().await {
                if board.update(cx, |board, cx| board.show(found, cx)).is_err() {
                    return;
                }
            }
        });
        self.works = Some((asks, task));
    }

    fn show(&mut self, found: Found, cx: &mut Context<Self>) {
        let is_on = |id: &String| self.enabled.iter().any(|plugin| plugin.manifest.id == *id);
        match found {
            Found::View(id, view) if is_on(&id) && self.views.get(&id) != Some(&view) => {
                self.views.insert(id, view);
            }
            Found::Agenda(id, agenda) if is_on(&id) && self.agenda.as_deref() != agenda.as_ref() => {
                self.agenda = agenda.map(Rc::new);
            }
            _ => return,
        }
        cx.notify();
    }
}

/// The way to the internet, followed for as long as a plugin asks a server.
#[derive(Default)]
struct Online {
    way: Way,
    task: Option<Task<()>>,
}

impl Online {
    /// What was known goes with who told it: the way can be another one by the time that somebody asks again.
    fn follow(&mut self, is_wanted: bool, start: impl FnOnce(Way) -> Task<()>) {
        if !is_wanted {
            *self = Self::default();
        } else if self.task.is_none() {
            self.task = Some(start(self.way.clone()));
        }
    }
}

#[derive(Default)]
struct Tasks {
    place: Option<Task<()>>,
    settings: Option<Task<()>>,
    unlocks: Option<Task<()>>,
    time: Option<Task<()>>,
}

struct Worker {
    host: Host,
    executor: BackgroundExecutor,
    asks: Sender<Ask>,
    tells: Sender<Found>,
    plugins: Vec<Plugin>,
    clock: Clock,
    month: Option<NaiveDate>,
    online: Online,
    place: Option<location::Place>,
    zones: Option<Zones>,
    tasks: Tasks,
    reminds: Option<(Sender<Coming>, Task<()>)>,
    /// When something is due, in seconds of the Unix time.
    next: Option<i64>,
}

/// A place as a script has it.
#[derive(Serialize)]
struct Place {
    name: String,
    latitude: f64,
    longitude: f64,
}

/// A city is enough, and where the user is exactly is nobody's business.
fn about(degrees: f64) -> f64 {
    (degrees * 10.).round() / 10.
}

impl Worker {
    async fn run(&mut self, asked: Receiver<Ask>) {
        while let Ok(first) = asked.recv().await {
            // Several come at once at the start, and while a file is written.
            Timer::after(Duration::from_millis(40)).await;
            for ask in std::iter::once(first).chain(std::iter::from_fn(|| asked.try_recv().ok())) {
                match ask {
                    Ask::Plugins(plugins) => self.plugins = plugins,
                    Ask::Clock(clock) => self.clock = clock,
                    Ask::Month(month) => self.month = Some(month),
                    Ask::Place(place) => self.place = Some(place),
                    Ask::Look => {}
                }
            }
            self.follow();
            let retries = self.online.way.is_back();
            self.next = None;
            for plugin in self.plugins.clone() {
                let id = &plugin.manifest.id;
                if let Err(error) = self.look(&plugin, retries).await {
                    tracing::warn!("plugin {id} shows nothing: {error}");
                    self.tell(Found::View(id.clone(), View::default()));
                }
            }
            self.wait();
        }
    }

    fn tell(&self, found: Found) {
        self.tells.try_send(found).ok();
    }

    fn due(&mut self, at: i64) {
        self.next = Some(self.next.map_or(at, |next| next.min(at)));
    }

    /// Hears of what the plugins need, and of nothing else.
    fn follow(&mut self) {
        let needs = |is: fn(&api::Permissions) -> bool| self.plugins.iter().any(|one| is(&one.manifest.permissions));
        let asks_web = needs(|may| may.events || !may.network.is_empty());
        let has_events = needs(|may| may.events);
        let settings = api::settings_root();
        let wants_place = self
            .plugins
            .iter()
            .any(|one| settings.as_ref().is_ok_and(|root| self.values(root, one).is_some_and(|of| of.1)));

        let asks = self.asks.clone();
        self.tasks.settings.get_or_insert_with(|| {
            self.executor.spawn(async move {
                if let Err(error) = follow_settings(&asks).await {
                    tracing::warn!("changes to the settings of plugins are not heard of: {error}");
                }
            })
        });
        let asks = self.asks.clone();
        self.online.follow(asks_web, |way| {
            self.executor.spawn(async move {
                let hear = |link| {
                    // Now, since the worker can be waiting for a server and have another one to ask after it.
                    way.hear(link);
                    asks.try_send(Ask::Look).ok();
                };
                loop {
                    match bus::system().await {
                        Ok(system) => online::follow(&system, hear).await,
                        Err(error) => tracing::info!("plugins ask no server: {}", bus::name_of(&error)),
                    }
                    Timer::after(AGAIN).await;
                }
            })
        });
        if !wants_place {
            (self.tasks.place, self.place) = (None, None);
        } else if self.tasks.place.is_none() {
            let asks = self.asks.clone();
            self.tasks.place = Some(self.executor.spawn(async move {
                loop {
                    let hear = |place| drop(asks.try_send(Ask::Place(place)));
                    let ended = async { location::follow(&bus::system().await?, hear).await };
                    if let Err(error) = ended.await {
                        tracing::debug!("plugins have no location: {}", bus::name_of(&error));
                    }
                    Timer::after(AGAIN).await;
                }
            }));
        }
        if !has_events {
            (self.reminds, self.tasks.unlocks) = (None, None);
        }
    }

    /// What was chosen for a plugin, and whether it may know the location.
    fn values(&self, root: &Path, plugin: &Plugin) -> Option<(Value, bool)> {
        let manifest = &plugin.manifest;
        let values = api::values(root, manifest)
            .inspect_err(|error| tracing::warn!("the settings of plugin {} are not read: {error}", manifest.id))
            .ok()?;
        Some((serde_json::to_value(&values).ok()?, manifest.may_locate(&values)))
    }

    async fn look(&mut self, plugin: &Plugin, retries: bool) -> io::Result<()> {
        let (manifest, may) = (&plugin.manifest, &plugin.manifest.permissions);
        let host = (self.host)()?;
        let root = api::settings_root()?;
        let Some((settings, may_locate)) = self.values(&root, plugin) else {
            return Err(io::Error::other("its settings cannot be read"));
        };
        let place = self
            .place
            .filter(|_| may_locate)
            .map(|place| json!({ "latitude": about(place.latitude), "longitude": about(place.longitude) }));
        let variable = |name: &str| std::env::var(name).ok();
        let mut input = json!({
            "now": Wall::time(),
            "locale": { "measurement": clock::measurement(variable) },
            "settings": settings,
            "places": if may.places { self.places() } else { Vec::new() },
            "location": place,
        });
        let show = |worker: &Self, input: &Value| -> io::Result<View> {
            let view: View = answer(&host, &plugin.script, "view", input)?;
            if !view.is_drawable() {
                return Err(io::Error::other("its answer cannot be drawn"));
            }
            worker.tell(Found::View(manifest.id.clone(), view.clone()));
            Ok(view)
        };
        if !may.network.is_empty() {
            let addresses: Vec<String> = answer(&host, &plugin.script, "requests", &input)?;
            let mut feed = Feed::open(cache(&manifest.id)?, may.network.clone());
            if retries {
                feed.retry();
            }
            // What is known is shown before anybody waits for a server.
            let known = feed.refresh(&addresses, Wall::time(), &Way::default(), feeds::fetch);
            input["answers"] = replies(&known);
            show(self, &input)?;
            let new = feed.refresh(&addresses, Wall::time(), &self.online.way, feeds::fetch);
            if new != known {
                input["answers"] = replies(&new);
                show(self, &input)?;
            }
            if let Some(next) = feed.next() {
                self.due(next);
            }
        }
        if may.events {
            let view = show(self, &input)?;
            self.calendars(plugin, &host, &mut input, view.agenda, retries).await?;
        } else if may.network.is_empty() {
            show(self, &input)?;
        }
        Ok(())
    }

    async fn calendars(
        &mut self,
        plugin: &Plugin,
        host: &Path,
        input: &mut Value,
        shows: bool,
        retries: bool,
    ) -> io::Result<()> {
        let id = &plugin.manifest.id;
        let sources = sources(plugin)?;
        let mut store = Store::open(cache(id)?);
        if retries {
            store.retry();
        }
        let zone = calendars::zone();
        let now = Wall::time();
        let spans = self.spans(now);
        let mut before = None;
        for way in [Way::default(), self.online.way.clone()] {
            let passwords = if way.is_free() { self.passwords(&store, &sources).await } else { HashMap::new() };
            store.refresh(&sources, now, &way, |login| passwords.get(login).cloned());
            let events = store.events(&sources, zone, &spans);
            if before.as_ref() == Some(&events) {
                break;
            }
            self.tell(Found::Agenda(id.clone(), shows.then(|| Agenda::new(events.clone()))));
            self.remind(plugin, host, input, &events, now).await?;
            before = Some(events);
        }
        // The months go on also when there is no server to ask.
        self.due(store.next().unwrap_or(i64::MAX).min(now + DAY / 4));
        Ok(())
    }

    fn spans(&self, now: i64) -> [Range<i64>; 2] {
        let shown = self.month.unwrap_or_else(|| clock::now().date_naive());
        let month = |by| {
            let day = Month::of(shown).step(by).first();
            day.and_hms_opt(0, 0, 0).map_or(now, |at| at.and_utc().timestamp())
        };
        [month(-1)..month(3), now - DAY..now + AHEAD]
    }

    async fn passwords(&mut self, store: &Store, sources: &Sources) -> HashMap<Login, calendars::Password> {
        let due: Vec<_> = store.due(sources, Wall::time()).cloned().collect();
        let mut passwords = HashMap::new();
        if due.is_empty() {
            return passwords;
        }
        let Ok(bus) = bus::session().await else { return passwords };
        for login in due {
            match login.password(&bus).await {
                Ok((Some(password), _)) => drop(passwords.insert(login, password)),
                Ok((None, true)) => self.wait_for_keyring(),
                Ok((None, false)) => tracing::info!("the keyring has no password for a calendar account"),
                Err(error) => tracing::info!("no password for a calendar account: {}", bus::name_of(&error)),
            }
        }
        passwords
    }

    fn wait_for_keyring(&mut self) {
        let asks = self.asks.clone();
        self.tasks.unlocks.get_or_insert_with(|| {
            self.executor.spawn(async move {
                let ended =
                    async { calendars::when_unlocked(&bus::session().await?, || drop(asks.try_send(Ask::Look))).await };
                if let Err(error) = ended.await {
                    tracing::debug!("nobody says when the keyring opens: {}", bus::name_of(&error));
                }
            })
        });
    }

    async fn remind(
        &mut self,
        plugin: &Plugin,
        host: &Path,
        input: &mut Value,
        events: &[Event],
        now: i64,
    ) -> io::Result<()> {
        let is_near = |event: &&Event| event.starts < now + AHEAD && event.ends >= now - DAY;
        let near: Vec<_> = events.iter().filter(is_near).take(MOST_EVENTS).collect();
        input["events"] = near
            .iter()
            .map(|event| json!({ "starts": event.starts, "allDay": event.days.is_some(), "alarms": event.alarms }))
            .collect();
        let mut times: Vec<At> = answer(host, &plugin.script, "reminders", input)?;
        times.retain(|time| time.at > now - DAY);
        times.sort_by_key(|time| time.at);
        times.truncate(MOST_REMINDERS);
        let all = times.into_iter().filter_map(|time| {
            let event = near.get(time.event)?;
            Some(Reminder {
                at: time.at,
                title: event.title.clone(),
                place: event.place.clone(),
                starts: event.starts,
                ends: event.ends,
                all_day: event.days.is_some(),
            })
        });
        let format = ClockFormat::of_region(clock::locale(|name| std::env::var(name).ok()));
        let hours_24 = self.clock.format.map_or(format.hours_24, |hours| hours == Hours::Day);
        let coming = Coming { all: all.collect(), format: ClockFormat { hours_24, ..format } };
        if self.reminds.is_none() {
            let file = feeds::state_root().map(|root| root.join(format!("{}-reminders.json", plugin.manifest.id)));
            let file = file.ok_or_else(|| io::Error::other("set HOME or XDG_STATE_HOME"))?;
            let (sends, changes) = async_channel::unbounded();
            let task = self.executor.spawn(async move {
                loop {
                    let ended = async {
                        let clock = Wall::new().map_err(|error| zbus::Error::InputOutput(error.into()))?;
                        reminders::tell(&bus::session().await?, &clock, file.clone(), changes.clone()).await
                    };
                    match ended.await {
                        Ok(()) if changes.is_closed() => return,
                        Ok(()) => tracing::warn!("reminders have lost the bus"),
                        Err(error) => tracing::warn!("no reminders: {}", bus::name_of(&error)),
                    }
                    Timer::after(AGAIN).await;
                }
            });
            self.reminds = Some((sends, task));
        }
        if let Some((sends, _)) = &self.reminds {
            sends.try_send(coming).ok();
        }
        Ok(())
    }

    /// The cities of the world's clocks.
    fn places(&self) -> Vec<Place> {
        let Some(zones) = &self.zones else { return Vec::new() };
        let place = |name: &String| {
            let zone = zones.named(name)?;
            let (latitude, longitude) = (zone.place.latitude.into(), zone.place.longitude.into());
            Some(Place { name: zone.city.clone(), latitude: about(latitude), longitude: about(longitude) })
        };
        self.clock.world_clocks.iter().filter_map(place).collect()
    }

    fn wait(&mut self) {
        self.tasks.time = self.next.map(|next| {
            let asks = self.asks.clone();
            // One that cannot be fetched now is due already, and the network says when it can.
            let next = next.max(Wall::time() + 60);
            let next = if self.online.way.is_free() { next } else { next.max(Wall::time() + feeds::PERIOD) };
            self.executor.spawn(async move {
                match Wall::new() {
                    Ok(wall) => wall.until(next).await,
                    Err(error) => return tracing::warn!("plugins have no timer: {error}"),
                }
                asks.try_send(Ask::Look).ok();
            })
        });
    }
}

async fn follow_settings(asks: &Sender<Ask>) -> io::Result<()> {
    let root = api::settings_root()?;
    fs::create_dir_all(&root)?;
    loop {
        let (watch, _) = watch(&root)?;
        let watch = async_io::Async::new(watch)?;
        // Something can have changed before the watch was there.
        if asks.try_send(Ask::Look).is_err() {
            return Ok(());
        }
        watch.readable().await?;
        Timer::after(Duration::from_millis(40)).await;
    }
}

fn replies(replies: &[Option<Reply>]) -> Value {
    serde_json::to_value(replies).unwrap_or_default()
}

fn cache(id: &str) -> io::Result<PathBuf> {
    let root = feeds::cache_root().ok_or_else(|| io::Error::other("set HOME or XDG_CACHE_HOME"))?;
    Ok(root.join(format!("{id}.json")))
}

fn answer<T: serde::de::DeserializeOwned>(host: &Path, script: &str, name: &str, input: &Value) -> io::Result<T> {
    let reply = call(host, script, name, &input.to_string())?;
    serde_json::from_str(&reply).map_err(|_| io::Error::other(format!("the answer of {name} is not what it is to be")))
}

fn sources(plugin: &Plugin) -> io::Result<Sources> {
    let values = api::values(&api::settings_root()?, &plugin.manifest)?;
    let of = |kind: Kind| {
        let settings = plugin.manifest.settings.iter().filter(move |setting| setting.kind == kind);
        settings.map(|setting| values.get(&setting.id))
    };
    let texts = |kind| {
        let all = of(kind).flatten().filter_map(|value| value.as_array()).flatten();
        all.filter_map(|value| value.as_str()).map(str::to_owned)
    };
    let accounts = of(Kind::Accounts).flat_map(api::Account::all);
    Ok(Sources {
        files: texts(Kind::Files).map(PathBuf::from).collect(),
        links: texts(Kind::Links).collect(),
        accounts: accounts.map(|account| Login { url: account.url, user: account.user }).collect(),
    })
}

#[cfg(test)]
mod tests {
    use dwerg_services::online::Link;

    use super::*;

    #[test]
    fn a_day_has_what_goes_over_it_with_whole_days_first() {
        let day = |day| NaiveDate::from_ymd_opt(2027, 3, day).unwrap();
        let noon = |of| {
            let at = day(of).and_hms_opt(12, 0, 0).unwrap();
            at.and_local_timezone(clock::now().timezone()).earliest().unwrap().timestamp()
        };
        let event = |title: &str, starts, ends, days| Event {
            uid: title.into(),
            title: title.into(),
            place: String::new(),
            starts,
            ends,
            days,
            alarms: Vec::new(),
        };
        let agenda = Agenda::new(vec![
            event("Trip", noon(10), noon(12), None),
            event("Lunch", noon(11), noon(11) + 3600, None),
            event("Holiday", noon(11), noon(11), Some((day(11), day(11)))),
        ]);
        let titles = |of| agenda.of(day(of)).into_iter().map(|event| event.title.as_str()).collect::<Vec<_>>();
        assert_eq!(titles(11), ["Holiday", "Trip", "Lunch"]);
        assert_eq!(titles(12), ["Trip"]);
        assert!(titles(13).is_empty());
        assert_eq!(agenda.days, HashSet::from([day(10), day(11), day(12)]));
    }

    #[test]
    fn what_was_known_of_the_network_ends_with_the_last_plugin_that_asks_a_server() {
        const FREE: Link = Link { online: true, metered: false };
        let mut online = Online::default();
        let mut told = None;
        online.follow(true, |way| {
            told = Some(way);
            Task::ready(())
        });
        let told = told.unwrap();
        told.hear(FREE);
        online.follow(true, |_| panic!("it is followed already"));
        assert!(online.way.is_free());
        // Weather is turned off. What was still on its way of the old watch comes too late.
        online.follow(false, |_| panic!("nobody asks"));
        told.hear(FREE);
        assert!(!online.way.is_free());
        // It is turned on again, where there may be no NetworkManager any more.
        online.follow(true, |way| {
            told.hear(FREE);
            assert!(!way.is_free());
            Task::ready(())
        });
        assert!(!online.way.is_free(), "nothing is fetched before the new watch has said something");
        online.way.hear(FREE);
        assert!(online.way.is_free() && !online.way.is_back(), "the first that is heard is no return");
    }

    #[test]
    fn a_place_is_only_told_about() {
        assert_eq!([about(28.1235), about(-15.4363)], [28.1, -15.4]);
    }
}
