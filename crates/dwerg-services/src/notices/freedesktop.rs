//! The numbered endpoint keeps the vendor hints beside the ordinary notification until promotion.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::{Act, BUTTONS, Button, End, Event, Id, NAMED, Notice, Picture, Urgency, get, text};
use crate::{
    bus::{Heard, Inbox, hear, owner},
    live::{self, Change, Fields, Hints, Jobs, LauncherKey, Launchers, Screen, Source},
};
use async_channel::{Receiver, Sender};
use fs_notifd::{BUS_NAME, CloseReason, OBJECT_PATH};
use futures_lite::future::or;
use zbus::{
    Connection, MatchRule,
    connection::Builder,
    fdo::DBusProxy,
    interface,
    message::{Header, Message, Type},
    zvariant::Value,
};

const LAUNCHER: &str = "com.canonical.Unity.LauncherEntry";
const MAX_REPLAYS: usize = 256;
// The bar and its overflow. Leave space for the message list and deliveries still in flight.
const MAX_RUNNING: usize = 32 + 256;
const MAX_RECORDS: usize = 1024;
const REPLAYS_PER_SENDER: usize = 64;
const RUNNING_PER_SENDER: usize = 64;
const RECORDS_PER_SENDER: usize = 512;
/// Departures that wait. A session that ends its apps at once has fewer.
const MAX_LEFT: usize = 512;
/// Apps of connections that are known. Beyond it they are asked for once more.
const MAX_APPS: usize = 1024;
/// Deliveries that go before a signal, or an app that sends without end would keep every departure waiting.
const DELIVERIES: usize = 64;

struct Script {
    name: Arc<str>,
    grace: Duration,
    left: bool,
}

struct Record {
    sent: Instant,
    owner: String,
    tag: Option<(String, String)>,
    keys: Vec<String>,
    resident: bool,
    live: bool,
    activity: bool,
    script: Option<Script>,
    _expiry: Option<zbus::Task<()>>,
}

#[derive(Default)]
struct Registry {
    next: u32,
    replayed: BTreeMap<u32, String>,
    records: BTreeMap<u32, Record>,
    hints: Hints,
}

type Shared = Arc<Mutex<Registry>>;

impl Registry {
    fn number(&mut self, owner: &str, replaces: u32, name: &str, tag: &Option<(String, String)>, daemon: bool) -> u32 {
        let allowed =
            |r: &Record| daemon || r.owner == owner || r.script.as_ref().is_some_and(|s| s.left && &*s.name == name);
        // A sender may outlive the shell or wait longer than a one-shot activity stays visible.
        if replaces != 0 && self.records.get(&replaces).is_none_or(allowed) {
            // Never drop a reservation. When full, issue a fresh number for an unknown replay.
            if replaces <= self.next || self.replayed.contains_key(&replaces) {
                return replaces;
            }
            if self.replayed.len() < MAX_REPLAYS
                && self.replayed.values().filter(|who| *who == owner).count() < REPLAYS_PER_SENDER
            {
                self.replayed.insert(replaces, owner.to_owned());
                return replaces;
            }
        }
        if tag.is_some()
            && let Some((&id, _)) = self.records.iter().find(|(_, r)| &r.tag == tag && !r.live && allowed(r))
        {
            return id;
        }
        loop {
            self.next = self.next.wrapping_add(1).max(1);
            if self.replayed.remove(&self.next).is_none() && !self.records.contains_key(&self.next) {
                return self.next;
            }
        }
    }

    fn can_run(&self, id: u32, owner: &str) -> bool {
        if self.records.len() < RUNNING_PER_SENDER {
            return true;
        }
        let running = self.records.iter().filter(|(key, r)| **key != id && r.live);
        running.clone().filter(|(_, r)| r.owner == owner).count() < RUNNING_PER_SENDER && running.count() < MAX_RUNNING
    }

    fn make_room(&mut self, id: u32, owner: &str) -> Option<(u32, Record)> {
        if self.records.len() < RECORDS_PER_SENDER || self.records.get(&id).is_some_and(|r| r.owner == owner) {
            return None;
        }
        let own = self.records.values().filter(|r| r.owner == owner).count() >= RECORDS_PER_SENDER;
        if !own && (self.records.len() < MAX_RECORDS || self.records.contains_key(&id)) {
            return None;
        }
        // Both running limits are smaller than their record limits. There is always a finished
        // or ordinary message to expire, even when the shell has yet to report a dismissal.
        let (&oldest, _) =
            self.records.iter().filter(|(_, r)| !r.live && (!own || r.owner == owner)).min_by_key(|(_, r)| r.sent)?;
        self.remove(oldest).map(|record| (oldest, record))
    }

    fn remove(&mut self, id: u32) -> Option<Record> {
        self.hints.forget(id);
        self.records.remove(&id)
    }
}

struct Endpoint {
    records: Shared,
    out: Sender<Delivery>,
}

pub(super) enum Delivery {
    Notice(Event),
    Live(Change, Option<Box<Notice>>),
}

#[interface(name = "org.freedesktop.Notifications")]
impl Endpoint {
    fn get_capabilities(&self) -> Vec<&str> {
        vec!["persistence", "body", "actions", "icon-static", "x-dwerg-live-1"]
    }

    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("Dwerg", "Dwerg", env!("CARGO_PKG_VERSION"), "1.2")
    }

    #[allow(clippy::too_many_arguments, reason = "the arguments of org.freedesktop.Notifications.Notify")]
    async fn notify(
        &mut self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<String>,
        mut hints: Fields,
        expire_timeout: i32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<u32> {
        let sender = header.sender().ok_or_else(|| zbus::fdo::Error::AccessDenied("Missing sender".into()))?;
        let owner = sender.to_string();
        let image = ["image-data", "image_data", "icon_data"].into_iter().find_map(|k| pixels(hints.remove(k)?));
        let string = |key| get::<&str>(&hints, key);
        let tag = string("x-canonical-private-synchronous")
            .filter(|s| s.len() + app_name.len() <= NAMED)
            .map(|s| (app_name.to_owned(), s.to_owned()));
        let flag = |key| get::<bool>(&hints, key).unwrap_or_else(|| number(&hints, key).is_some_and(|n| n != 0));
        let app = string("desktop-entry").unwrap_or_default().trim_end_matches(".desktop");
        let explicit = string("x-dwerg-live").is_some();
        let mut keys = Vec::new();
        let mut buttons = Vec::new();
        let mut opens = None;
        if actions.len().is_multiple_of(2)
            && actions.iter().map(|s| s.len() + size_of::<String>()).sum::<usize>() <= 65536
        {
            for [key, label] in actions.as_chunks::<2>().0 {
                let act = Act::Key(key.as_str().into());
                if key == "default" {
                    opens = Some(act);
                } else if buttons.len() < BUTTONS {
                    buttons.push(Button { label: text::line(label, text::TITLE).into(), act });
                }
                keys.push(key.clone());
            }
        }
        let mut notice = Box::new(Notice {
            id: Id::Number(0),
            app: (!app.is_empty() && app.len() <= NAMED).then(|| app.into()),
            app_name: text::line(app_name, text::TITLE).into(),
            app_icon: picture(app_icon),
            title: text::line(summary, if explicit { 200 } else { text::TITLE }).into(),
            body: text::marked(body, text::BODY).into(),
            picture: image.or_else(|| string("image-path").or_else(|| string("image_path")).and_then(picture)),
            buttons,
            opens,
            urgency: match number(&hints, "urgency") {
                Some(0) => Urgency::Low,
                Some(2) => Urgency::Critical,
                _ => Urgency::Normal,
            },
            is_call: string("category").is_some_and(|s| s == "call" || s.starts_with("call.")),
            is_passing: flag("transient"),
            stays: flag("resident"),
            progress: number(&hints, "value").map(|n| n.clamp(0, 100) as f64 / 100.),
            chime: if flag("suppress-sound") {
                None
            } else {
                crate::chimes::Chime::wanted(string("sound-file"), string("sound-name"))
            },
            at: crate::clock::now(),
        });
        let daemon = bus.unique_name().is_some_and(|name| name.as_str() == sender.as_str());
        if !daemon && (replaces_id != 0 || tag.is_some()) {
            self.check_script(bus, &owner, replaces_id, &notice.app_name, &tag).await;
        }
        let (id, live, was, evicted) = {
            let mut registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
            let id = registry.number(&owner, replaces_id, &notice.app_name, &tag, daemon);
            let same = registry.records.get(&id).is_some_and(|r| r.owner == owner);
            notice.id = Id::Number(id);
            let now = Instant::now();
            let mut live = registry.hints.read(id, &owner, &notice, &hints, expire_timeout, now);
            if same && let Some(item) = &mut live {
                item.grace = None;
            }
            let mut running = live.as_ref().is_some_and(|item| !item.state.ended());
            if running && !registry.can_run(id, &owner) {
                registry.hints.forget(id);
                live = None;
                running = false;
            }
            // The first value of a script is still an ordinary notification.
            let script = (!same && keys.is_empty()).then(|| Script {
                name: notice.app_name.clone(),
                grace: live.as_ref().and_then(|item| item.grace).unwrap_or_default(),
                left: false,
            });
            let cancelled = live.as_ref().is_some_and(|item| item.state == live::State::Cancelled);
            let evicted = if cancelled { None } else { registry.make_room(id, &owner) };
            let record = Record {
                sent: now,
                owner,
                tag,
                keys,
                resident: notice.stays || running,
                live: running,
                activity: live.is_some(),
                script,
                _expiry: None,
            };
            let was = if cancelled { registry.remove(id) } else { registry.records.insert(id, record) };
            (id, live, was.is_some_and(|r| r.live), evicted)
        };
        if let Some((old, record)) = evicted {
            self.withdraw(bus, old, record, CloseReason::Expired).await;
        }
        if !was && live.is_some() && replaces_id != 0 {
            let _ = self.out.send(Delivery::Notice(Event::Gone(Id::Number(id)))).await;
        }
        // The bus may have delivered the departure before the object server ran this call.
        // Check after registration, while a one-shot caller is still waiting for its reply.
        if live.as_ref().is_some_and(|item| !item.state.ended())
            && !live::connected(bus, sender.as_str()).await.unwrap_or(false)
        {
            self.records.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
            let _ = self.out.send(Delivery::Live(Change::Close(Source::Notice(id)), None)).await;
            return Ok(id);
        }
        if was && live.is_none() {
            let _ = self.out.send(Delivery::Live(Change::Close(Source::Notice(id)), None)).await;
        }
        let event = match live {
            Some(item) => Delivery::Live(Change::Set(Box::new(item)), Some(notice)),
            None => Delivery::Notice(Event::Shown(notice)),
        };
        let _ = self.out.send(event).await;
        Ok(id)
    }

    async fn close_notification(
        &mut self,
        id: u32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] h: Header<'_>,
    ) {
        let removed = {
            let mut registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
            let Some(sender) = h.sender() else { return };
            let daemon = bus.unique_name().is_some_and(|name| name.as_str() == sender.as_str());
            if !daemon && registry.records.get(&id).is_some_and(|r| r.live && r.owner != sender.as_str()) {
                return;
            }
            registry.remove(id)
        };
        if let Some(record) = removed {
            self.withdraw(bus, id, record, CloseReason::CloseRequested).await;
        }
    }
}

impl Endpoint {
    async fn withdraw(&self, bus: &Connection, id: u32, record: Record, reason: CloseReason) {
        if record.activity {
            let _ = self.out.send(Delivery::Live(Change::Close(Source::Notice(id)), None)).await;
        }
        let _ = self.out.send(Delivery::Notice(Event::Gone(Id::Number(id)))).await;
        closed(bus, id, reason).await;
    }

    // NameOwnerChanged can still be queued when the next invocation of a script arrives.
    async fn check_script(&self, bus: &Connection, owner: &str, id: u32, name: &str, tag: &Option<(String, String)>) {
        let candidate = {
            let registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
            registry
                .records
                .iter()
                .find(|(key, r)| {
                    (**key == id || tag.is_some() && &r.tag == tag && !r.live)
                        && r.owner != owner
                        && r.sent.elapsed() < Duration::from_secs(1)
                        && r.script.as_ref().is_some_and(|s| !s.left && &*s.name == name)
                })
                .map(|(_, r)| r.owner.clone())
        };
        if let Some(who) = candidate
            && live::connected(bus, &who).await == Some(false)
        {
            let mut registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
            for record in registry.records.values_mut().filter(|r| r.owner == who) {
                if let Some(script) = &mut record.script
                    && record.sent.elapsed() < Duration::from_secs(1)
                {
                    script.left = true;
                }
            }
        }
    }
}

fn number(fields: &Fields, key: &str) -> Option<i64> {
    Some(match &**fields.get(key)? {
        Value::U8(n) => i64::from(*n),
        Value::I16(n) => i64::from(*n),
        Value::U16(n) => i64::from(*n),
        Value::I32(n) => i64::from(*n),
        Value::U32(n) => i64::from(*n),
        Value::I64(n) => *n,
        Value::U64(n) => i64::try_from(*n).ok()?,
        _ => return None,
    })
}

fn pixels(value: zbus::zvariant::OwnedValue) -> Option<Picture> {
    let (width, height, stride, alpha, bits, channels, bytes) =
        <(i32, i32, i32, bool, i32, i32, Vec<u8>)>::try_from(value).ok()?;
    if bits != 8
        || channels != if alpha { 4 } else { 3 }
        || width <= 0
        || height <= 0
        || stride < width.checked_mul(channels)?
    {
        return None;
    }
    let (row, stride) = ((width * channels) as usize, stride as usize);
    let len = stride.checked_mul(height as usize - 1)?.checked_add(row)?;
    let mut rgba = Vec::new();
    for line in bytes.get(..len)?.chunks(stride) {
        if alpha {
            rgba.extend_from_slice(&line[..row]);
        } else {
            for &[red, green, blue] in line[..row].as_chunks::<3>().0 {
                rgba.extend_from_slice(&[red, green, blue, 255]);
            }
        }
    }
    Some(Picture::Pixels { width: width as u32, height: height as u32, rgba: rgba.into() })
}

async fn closed(bus: &Connection, id: u32, reason: CloseReason) {
    let _ = bus.emit_signal(None::<()>, OBJECT_PATH, BUS_NAME, "NotificationClosed", &(id, reason as u32)).await;
}

pub struct Server {
    bus: Connection,
    records: Shared,
    jobs: Jobs,
    screen: Screen,
}

enum Signal {
    Launcher(LauncherKey),
    Left(String),
    /// More have left than there was room for.
    ManyLeft,
}

/// What launchers say and who leaves, in one order: an update that comes after the departure of its sender would stay.
#[derive(Default)]
struct Signals {
    launchers: Launchers,
    waiting: VecDeque<Signal>,
    left: usize,
}

impl Inbox for Signals {
    fn put(&mut self, message: &Message) {
        if let Some((name, new)) = owner(message) {
            if !name.starts_with(':') || !new.is_empty() {
                return;
            }
            if self.left < MAX_LEFT {
                self.left += 1;
                return self.waiting.push_back(Signal::Left(name));
            }
            self.waiting.retain(|signal| matches!(signal, Signal::Launcher(_)));
            self.left = 0;
            return self.waiting.push_back(Signal::ManyLeft);
        }
        let header = message.header();
        if header.interface().is_none_or(|interface| interface.as_str() != LAUNCHER) {
            return;
        }
        let (Some(sender), Ok((uri, fields))) = (header.sender(), message.body().deserialize::<(String, Fields)>())
        else {
            return;
        };
        self.waiting.extend(self.launchers.hear(sender.as_str(), &uri, &fields).map(Signal::Launcher));
    }
}

impl Signals {
    fn take(&mut self) -> Option<Signal> {
        let signal = self.waiting.pop_front()?;
        self.left -= usize::from(matches!(signal, Signal::Left(_)));
        Some(signal)
    }
}

pub(super) struct Streams {
    notices: Receiver<Delivery>,
    jobs: Receiver<Change>,
    signals: Heard<Signals>,
}

impl Server {
    pub async fn start(builder: Builder<'_>) -> zbus::Result<(Self, Streams)> {
        let records = Shared::default();
        let (out, notices) = async_channel::bounded(64);
        let bus = builder.serve_at(OBJECT_PATH, Endpoint { records: records.clone(), out })?.build().await?;
        Self::on(bus, records, notices).await
    }

    async fn on(bus: Connection, records: Shared, notices: Receiver<Delivery>) -> zbus::Result<(Self, Streams)> {
        let left = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(2, "")?
            .build();
        let updates = MatchRule::builder().msg_type(Type::Signal).interface(LAUNCHER)?.member("Update")?.build();
        let signals = hear(&bus, [left, updates], Signals::default()).await?;
        let screen = Screen::default();
        screen.install(&bus).await?;
        let (send, changes) = async_channel::bounded(64);
        let jobs = Jobs::install(&bus, send).await?;
        crate::bus::wait_for(&bus, BUS_NAME).await?;
        Ok((Self { bus, records, jobs, screen }, Streams { notices, jobs: changes, signals }))
    }

    pub fn connection(&self) -> &Connection {
        &self.bus
    }
    pub fn publish(&self, rows: live::Rows) {
        self.screen.publish(&self.bus, rows);
    }
    pub async fn press(&self, source: &Source, key: &str, token: Option<&str>) {
        match source {
            Source::Notice(id) => self.act(*id, key, token).await,
            Source::Job(path, modern) => self.jobs.press(&self.bus, path, *modern, key).await,
            _ => {}
        }
    }

    pub async fn follow(
        &self,
        mut streams: Streams,
        hear: &impl Fn(Event),
        live: &impl Fn(Change, Option<Box<Notice>>),
    ) -> zbus::Result<()> {
        enum Next {
            Delivery(Delivery),
            Signal(Signal),
        }
        let mut apps = HashMap::new();
        let mut delivered = 0;
        loop {
            let notices = async { streams.notices.recv().await.ok().map(Next::Delivery) };
            let jobs = async { streams.jobs.recv().await.ok().map(|job| Next::Delivery(Delivery::Live(job, None))) };
            let signal = async { streams.signals.next_of(Signals::take).await.map(Next::Signal) };
            let deliveries = or(notices, jobs);
            let next = if delivered < DELIVERIES { or(deliveries, signal).await } else { or(signal, deliveries).await };
            let is_delivery = matches!(next, Some(Next::Delivery(_)));
            delivered = if is_delivery && delivered < DELIVERIES { delivered + 1 } else { 0 };
            match next {
                Some(Next::Delivery(Delivery::Notice(event))) => hear(event),
                Some(Next::Delivery(Delivery::Live(mut change, mut notice))) => {
                    let mut departed = None;
                    // The departure of its sender can have been handled while this waited.
                    if let Change::Set(item) = &change
                        && let Source::Job(path, _) = &item.source
                        && !item.state.ended()
                        && !self.jobs.has(path)
                        && live::connected(&self.bus, &item.owner).await == Some(false)
                    {
                        continue;
                    }
                    if let Change::Set(item) = &mut change
                        && let Source::Notice(id) = item.source
                    {
                        // A departure can also win while the delivery waits for channel space.
                        if !item.state.ended() {
                            let registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
                            let Some(record) = registry.records.get(&id) else { continue };
                            if record.owner != item.owner {
                                continue;
                            }
                            if record.script.as_ref().is_some_and(|s| s.left) {
                                departed = Some(item.owner.clone());
                            }
                        }
                        if let Some(id) = self.app(&mut apps, &item.owner).await {
                            item.app.clone_from(id);
                            item.name = id.rsplit('.').next().unwrap_or(id).to_owned();
                        }
                        if let Some(notice) = &mut notice {
                            notice.app = Some(item.app.as_str().into());
                            notice.app_name = item.name.as_str().into();
                        }
                    }
                    live(change, notice);
                    if let Some(owner) = departed {
                        apps.remove(&owner);
                        live(Change::Left(owner), None);
                    }
                }
                Some(Next::Signal(Signal::Launcher(key))) => {
                    let is_other = self.app(&mut apps, &key.0).await.is_some_and(|app| *app != key.1);
                    let changes = streams.signals.with(|signals| {
                        if is_other {
                            signals.launchers.refuse(&key);
                            return [None, None];
                        }
                        signals.launchers.take(&key)
                    });
                    changes.into_iter().flatten().for_each(|change| live(change, None));
                }
                Some(Next::Signal(Signal::Left(owner))) => {
                    apps.remove(&owner);
                    self.left(owner, &streams, hear, live).await;
                }
                Some(Next::Signal(Signal::ManyLeft)) => {
                    // Those that are known go first, or one that comes meanwhile would seem to have left.
                    let mut known: BTreeSet<String> = apps.keys().cloned().chain(self.jobs.owners()).collect();
                    known.extend(streams.signals.with(|it| it.launchers.owners().cloned().collect::<Vec<_>>()));
                    {
                        let registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
                        known.extend(registry.records.values().map(|record| record.owner.clone()));
                    }
                    let there = DBusProxy::new(&self.bus).await?.list_names().await?;
                    let there: HashSet<&str> = there.iter().map(|name| name.as_str()).collect();
                    for owner in known.into_iter().filter(|owner| !there.contains(owner.as_str())) {
                        apps.remove(&owner);
                        self.left(owner, &streams, hear, live).await;
                    }
                }
                None => return Ok(()),
            }
        }
    }

    /// The app of a connection, where the system knows one.
    async fn app<'a>(&self, apps: &'a mut HashMap<String, Option<String>>, owner: &str) -> Option<&'a String> {
        if !apps.contains_key(owner) {
            if apps.len() >= MAX_APPS {
                apps.clear();
            }
            apps.insert(owner.to_owned(), live::identity(&self.bus, owner).await);
        }
        apps.get(owner)?.as_ref()
    }

    /// Takes away what a connection had that is gone.
    async fn left(
        &self,
        owner: String,
        streams: &Streams,
        hear: &impl Fn(Event),
        live: &impl Fn(Change, Option<Box<Notice>>),
    ) {
        streams.signals.with(|signals| signals.launchers.left(&owner));
        self.jobs.left(&self.bus, &owner).await;
        let mut gone = Vec::new();
        {
            let mut registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
            for (&id, record) in &mut registry.records {
                if record.owner != owner {
                    continue;
                }
                if let Some(script) = &mut record.script
                    && record.sent.elapsed() < Duration::from_secs(1)
                {
                    script.left = true;
                    if !record.live {
                        continue;
                    }
                    // Replacing a record cancels its expiry, even for a long requested timeout.
                    let deadline = record.sent + script.grace;
                    let records = Arc::downgrade(&self.records);
                    let who = owner.clone();
                    record._expiry = Some(self.bus.executor().spawn(
                        async move {
                            async_io::Timer::at(deadline).await;
                            let Some(records) = records.upgrade() else { return };
                            let mut registry = records.lock().unwrap_or_else(|e| e.into_inner());
                            if registry.records.get(&id).is_some_and(|r| r.owner == who)
                                && let Some(record) = registry.records.remove(&id)
                                && let Some(script) = record.script
                            {
                                registry.hints.retire(id, script.name);
                            }
                        },
                        "retire one-shot notification",
                    ));
                } else if record.live || !record.keys.is_empty() {
                    gone.push((id, record.live));
                }
            }
            for &(id, _) in &gone {
                registry.remove(id);
            }
        }
        for (id, running) in gone {
            closed(&self.bus, id, CloseReason::Dismissed).await;
            if !running {
                hear(Event::Gone(Id::Number(id)));
            }
        }
        live(Change::Left(owner), None);
    }

    pub async fn end(&self, id: u32, why: End) {
        let record = self.records.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        if record.is_some() {
            closed(
                &self.bus,
                id,
                match why {
                    End::Expired => CloseReason::Expired,
                    End::Dismissed => CloseReason::Dismissed,
                },
            )
            .await;
        }
    }
    pub async fn act(&self, id: u32, key: &str, token: Option<&str>) {
        let resident = {
            let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
            let Some(record) = records.records.get(&id).filter(|r| r.keys.iter().any(|k| k == key)) else { return };
            record.resident
        };
        if let Some(token) = token {
            let _ = self.bus.emit_signal(None::<()>, OBJECT_PATH, BUS_NAME, "ActivationToken", &(id, token)).await;
        }
        let _ = self.bus.emit_signal(None::<()>, OBJECT_PATH, BUS_NAME, "ActionInvoked", &(id, key)).await;
        if !resident {
            self.end(id, End::Dismissed).await;
        }
    }
}

/// The name of an icon in the theme, which is no path.
pub fn icon(name: &str) -> Option<Picture> {
    (!name.is_empty() && name.len() <= NAMED && !name.contains('/')).then(|| Picture::Icon(name.into()))
}

/// A path, or an address of a file, or the name of an icon.
pub fn picture(named: &str) -> Option<Picture> {
    let path = named.strip_prefix("file://").unwrap_or(named);
    match Path::new(path) {
        _ if path.is_empty() => None,
        file if file.is_absolute() => (path.len() <= NAMED).then(|| Picture::File(file.into())),
        _ => icon(path),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a missing bus fails the test")]
mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };

    #[test]
    fn late_notify_after_departure_leaves_no_activity() {
        struct Bus(Child);
        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        #[allow(clippy::disallowed_methods, reason = "a private test bus")]
        let mut bus = Bus(Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap());
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap()).read_line(&mut address).unwrap();
        let test = async {
            let open = || Builder::address(address.trim()).unwrap();
            let (server, streams) = Server::start(open()).await.unwrap();
            let client = open().build().await.unwrap();
            let owner = client.unique_name().unwrap().to_string();
            let endpoint = server.bus.object_server().interface::<_, Endpoint>(OBJECT_PATH).await.unwrap();
            // The object server cannot answer until follow has seen the wrapper leave.
            let stalled = endpoint.get_mut().await;
            let fields = HashMap::from([("x-dwerg-live", Value::from("task")), ("resident", true.into())]);
            let body = ("Terminal", 0_u32, "", "Build", "", Vec::<String>::new(), fields, 0_i32);
            let request = zbus::Message::method_call(OBJECT_PATH, "Notify")
                .unwrap()
                .interface(BUS_NAME)
                .unwrap()
                .destination(BUS_NAME)
                .unwrap()
                .build(&body)
                .unwrap();
            client.send(&request).await.unwrap();
            client.close().await.unwrap();
            let (send, receive) = async_channel::unbounded();
            let hear = |change, _| send.try_send(change).unwrap();
            let check = async {
                assert!(matches!(receive.recv().await.unwrap(), Change::Left(name) if name == owner));
                drop(stalled);
                assert!(
                    matches!(receive.recv().await.unwrap(), Change::Close(Source::Notice(_))),
                    "a late Notify left a running row after the sender had gone"
                );
                assert!(server.records.lock().unwrap().records.is_empty());
            };
            or(check, async {
                server.follow(streams, &|_| {}, &hear).await.unwrap();
                panic!("server stopped");
            })
            .await;
        };
        async_io::block_on(or(test, async {
            async_io::Timer::after(Duration::from_secs(8)).await;
            panic!("no response on the private bus");
        }));
    }

    /// A server that does nothing but what `steps` has it do.
    async fn by_hand(address: &str) -> (Server, Streams) {
        let records = Shared::default();
        let (out, notices) = async_channel::bounded(64);
        let builder = Builder::address(address).unwrap().internal_executor(false);
        let builder = builder.serve_at(OBJECT_PATH, Endpoint { records: records.clone(), out }).unwrap();
        let bus = builder.build().await.unwrap();
        crate::bus::tests::steps(&bus, Server::on(bus.clone(), records, notices)).await.unwrap()
    }

    #[test]
    fn an_update_never_outlives_its_sender() {
        use crate::bus::tests::{left, private, steps};
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let other = connect().await;
            for round in 0..12 {
                let app = connect().await;
                let owner = app.unique_name().unwrap().to_string();
                // A connection of its own for each round: the order of its streams is another one each time.
                let (server, streams) = by_hand(address).await;
                let bus = server.bus.clone();
                let name = format!("org.example.Other{round}");
                other.request_name(&*name).await.unwrap();
                other.release_name(&*name).await.unwrap();
                let said = ("application://files.desktop", HashMap::from([("progress-visible", Value::from(true))]));
                app.emit_signal(None::<()>, "/launcher", LAUNCHER, "Update", &said).await.unwrap();
                app.close().await.unwrap();
                left(&other, &owner).await;
                let (send, receive) = async_channel::unbounded();
                let hear = |change, _| send.try_send(change).unwrap();
                let follows = async {
                    server.follow(streams, &|_| {}, &hear).await.unwrap();
                    panic!("server stopped");
                };
                let check = async {
                    let mut store = live::Store::default();
                    let mut has_left = false;
                    loop {
                        let now = (Instant::now(), std::time::SystemTime::now());
                        let quiet = async {
                            async_io::Timer::after(Duration::from_millis(50)).await;
                            None
                        };
                        match or(async { receive.recv().await.ok() }, quiet).await {
                            Some(Change::Set(item)) => _ = store.set(*item, now.0, now.1),
                            Some(Change::Close(source)) => store.remove(&source),
                            Some(Change::Left(who)) => {
                                has_left |= who == owner;
                                store.left(&who, now.0);
                            }
                            None if has_left => break,
                            None => {}
                        }
                    }
                    assert!(store.entries().is_empty(), "a row stays for a launcher that has left");
                };
                steps(&bus, or(check, follows)).await;
            }
        });
    }

    #[test]
    fn departures_beyond_the_limit_are_one_and_updates_stay_before_it() {
        use crate::bus::tests::{owned, signal};
        let mut all = Signals::default();
        let body = ("application://files.desktop", HashMap::from([("progress-visible", Value::from(true))]));
        let update = |from: &str| signal(from, ["/launcher", LAUNCHER, "Update"], &body);
        for n in 0..5000 {
            all.put(&owned(&format!(":1.{n}"), ""));
            all.put(&owned("org.example.Name", ""));
            all.put(&update(":2.1"));
            assert!(all.waiting.len() <= MAX_LEFT + 2, "{} wait", all.waiting.len());
        }
        assert!(all.waiting.iter().any(|signal| matches!(signal, Signal::ManyLeft)));
        assert!(matches!(all.take(), Some(Signal::Launcher(key)) if key.0 == ":2.1"));
        assert!(matches!(all.take(), Some(Signal::ManyLeft)));
        while let Some(signal) = all.take() {
            assert!(matches!(signal, Signal::Left(_)));
        }
        assert_eq!(all.left, 0);
    }
}
