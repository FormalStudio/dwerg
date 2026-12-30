//! The numbered endpoint keeps the vendor hints beside the ordinary notification until promotion.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::{Act, BUTTONS, Button, End, Event, Id, NAMED, Notice, Picture, Urgency, get, text};
use crate::live::{self, Change, Fields, Hints, Jobs, Launchers, Screen, Source};
use async_channel::{Receiver, Sender};
use fs_notifd::{BUS_NAME, CloseReason, OBJECT_PATH};
use futures_lite::{StreamExt, future::or};
use zbus::{
    Connection, MatchRule, MessageStream,
    connection::Builder,
    interface,
    message::{Header, Type},
    zvariant::Value,
};

const LAUNCHER: &str = "com.canonical.Unity.LauncherEntry";

struct Record {
    owner: String,
    tag: Option<(String, String)>,
    keys: Vec<String>,
    resident: bool,
    live: bool,
    activity: bool,
    script: Option<(Arc<str>, Instant, Duration)>,
    retired: Option<zbus::Task<()>>,
}

#[derive(Default)]
struct Registry {
    next: u32,
    replayed: BTreeSet<u32>,
    records: BTreeMap<u32, Record>,
    hints: Hints,
}

type Shared = Arc<Mutex<Registry>>;

impl Registry {
    fn number(
        &mut self,
        owner: &str,
        replaces: u32,
        name: &str,
        tag: &Option<(String, String)>,
    ) -> zbus::fdo::Result<u32> {
        // A sender may outlive the shell or wait longer than a one-shot activity stays visible.
        if replaces != 0
            && self.records.get(&replaces).is_none_or(|r| {
                !r.live
                    || r.owner == owner
                    || r.retired.is_some() && r.script.as_ref().is_some_and(|(who, _, _)| &**who == name)
            })
        {
            // A replay can arrive out of order. Its number stays taken even after its record expires.
            if replaces > self.next {
                self.replayed.insert(replaces);
            }
            return Ok(replaces);
        }
        if tag.is_some()
            && let Some((&id, _)) = self.records.iter().find(|(_, r)| &r.tag == tag && !r.live)
        {
            return Ok(id);
        }
        loop {
            self.next = self
                .next
                .checked_add(1)
                .ok_or_else(|| zbus::fdo::Error::LimitsExceeded("No notification numbers left".into()))?;
            if !self.replayed.remove(&self.next) {
                return Ok(self.next);
            }
        }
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
        #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<u32> {
        let owner = header.sender().map(ToString::to_string).unwrap_or_default();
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
        let (id, live, was) = {
            let mut registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
            let id = registry.number(&owner, replaces_id, &notice.app_name, &tag)?;
            notice.id = Id::Number(id);
            let now = Instant::now();
            let mut live = registry.hints.read(id, &owner, &notice, &hints, expire_timeout, now);
            if registry.records.get(&id).is_some_and(|old| old.owner == owner)
                && let Some(item) = &mut live
            {
                item.grace = None;
            }
            let script = live.as_ref().and_then(|item| item.grace).map(|grace| (notice.app_name.clone(), now, grace));
            let running = live.as_ref().is_some_and(|item| !item.state.ended());
            let record = Record {
                owner,
                tag,
                keys,
                resident: notice.stays || running,
                live: running,
                activity: live.is_some(),
                script,
                retired: None,
            };
            let was = if live.as_ref().is_some_and(|item| item.state == live::State::Cancelled) {
                registry.remove(id)
            } else {
                registry.records.insert(id, record)
            };
            (id, live, was.is_some_and(|r| r.live))
        };
        if !was && live.is_some() && replaces_id != 0 {
            let _ = self.out.send(Delivery::Notice(Event::Gone(Id::Number(id)))).await;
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
            if registry
                .records
                .get(&id)
                .is_some_and(|r| r.live && Some(r.owner.as_str()) != h.sender().map(|s| s.as_str()))
            {
                return;
            }
            registry.remove(id)
        };
        if let Some(record) = removed {
            if record.activity {
                let _ = self.out.send(Delivery::Live(Change::Close(Source::Notice(id)), None)).await;
            }
            let _ = self.out.send(Delivery::Notice(Event::Gone(Id::Number(id)))).await;
            closed(bus, id, CloseReason::CloseRequested).await;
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

pub(super) struct Streams {
    notices: Receiver<Delivery>,
    jobs: Receiver<Change>,
    launcher: MessageStream,
    left: MessageStream,
}

impl Server {
    pub async fn start(builder: Builder<'_>) -> zbus::Result<(Self, Streams)> {
        let records = Shared::default();
        let (out, notices) = async_channel::bounded(64);
        let bus = builder.serve_at(OBJECT_PATH, Endpoint { records: records.clone(), out })?.build().await?;
        let left = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(2, "")?
            .build();
        let left = MessageStream::for_match_rule(left, &bus, None).await?;
        let rule = MatchRule::builder().msg_type(Type::Signal).interface(LAUNCHER)?.member("Update")?.build();
        let launcher = MessageStream::for_match_rule(rule, &bus, None).await?;
        let screen = Screen::default();
        screen.install(&bus).await?;
        let (send, changes) = async_channel::bounded(64);
        let jobs = Jobs::install(&bus, send).await?;
        crate::bus::wait_for(&bus, BUS_NAME).await?;
        Ok((Self { bus, records, jobs, screen }, Streams { notices, jobs: changes, launcher, left }))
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
            Signal(zbus::Message, bool),
        }
        let mut launchers = Launchers::default();
        let mut apps = std::collections::HashMap::new();
        loop {
            let notices = async { streams.notices.recv().await.ok().map(Next::Delivery) };
            let jobs = async { streams.jobs.recv().await.ok().map(|job| Next::Delivery(Delivery::Live(job, None))) };
            let launcher = async { streams.launcher.next().await?.ok().map(|m| Next::Signal(m, false)) };
            let left = async { streams.left.next().await?.ok().map(|m| Next::Signal(m, true)) };
            match or(or(notices, jobs), or(launcher, left)).await {
                Some(Next::Delivery(Delivery::Notice(event))) => hear(event),
                Some(Next::Delivery(Delivery::Live(mut change, mut notice))) => {
                    if let Change::Set(item) = &mut change
                        && matches!(item.source, Source::Notice(_))
                    {
                        if !apps.contains_key(&item.owner) {
                            apps.insert(item.owner.clone(), live::identity(&self.bus, &item.owner).await);
                        }
                        if let Some(Some(id)) = apps.get(&item.owner) {
                            item.app.clone_from(id);
                            item.name = id.rsplit('.').next().unwrap_or(id).to_owned();
                        }
                        if let Some(notice) = &mut notice {
                            notice.app = Some(item.app.as_str().into());
                            notice.app_name = item.name.as_str().into();
                        }
                    }
                    live(change, notice);
                }
                Some(Next::Signal(message, false)) => {
                    let Ok((uri, fields)) = message.body().deserialize::<(String, Fields)>() else { continue };
                    let Some(owner) = message.header().sender().map(ToString::to_string) else { continue };
                    if !apps.contains_key(&owner) {
                        apps.insert(owner.clone(), live::identity(&self.bus, &owner).await);
                    }
                    if let Some(change) = launchers.read(&owner, apps[&owner].as_deref(), &uri, &fields) {
                        live(change, None);
                    }
                }
                Some(Next::Signal(message, true)) => {
                    let Ok((owner, _, _)) = message.body().deserialize::<(String, String, String)>() else { continue };
                    if !owner.starts_with(':') {
                        continue;
                    }
                    apps.remove(&owner);
                    launchers.left(&owner);
                    self.jobs.left(&self.bus, &owner).await;
                    let mut gone = Vec::new();
                    {
                        let mut registry = self.records.lock().unwrap_or_else(|e| e.into_inner());
                        for (&id, record) in &mut registry.records {
                            if record.owner != owner || (!record.live && record.keys.is_empty()) {
                                continue;
                            }
                            if record.live
                                && let Some((_, sent, grace)) = &record.script
                                && sent.elapsed() < Duration::from_secs(1)
                            {
                                // Replacing a record cancels its expiry, even for a long requested timeout.
                                let deadline = *sent + *grace;
                                let records = Arc::downgrade(&self.records);
                                let who = owner.clone();
                                record.retired = Some(self.bus.executor().spawn(
                                    async move {
                                        async_io::Timer::at(deadline).await;
                                        let Some(records) = records.upgrade() else { return };
                                        let mut registry = records.lock().unwrap_or_else(|e| e.into_inner());
                                        if registry.records.get(&id).is_some_and(|r| r.owner == who)
                                            && let Some(record) = registry.records.remove(&id)
                                            && let Some((name, ..)) = record.script
                                        {
                                            registry.hints.retire(id, name);
                                        }
                                    },
                                    "retire one-shot notification",
                                ));
                            } else {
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
                None => return Ok(()),
            }
        }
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
