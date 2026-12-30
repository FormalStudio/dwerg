//! The shared view of work in progress. The popup exists only between a press and the end of its closing motion.
mod detail;
mod draw;

use crate::{
    apps::Apps,
    model::Desktop,
    surface::{Surface, activation_token},
};
use dwerg_services::{
    live::{Activity, Change, Kind, Progress, Source, State, Store},
    notices::{Act, Button, Event, Id, Notice, Notices, Urgency},
};
use dwerg_settings::{LiveLock, Settings};
use dwerg_ui::gpui::{App, AppContext, Context, DisplayId, Entity, Task};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub(crate) use draw::{Compact, RingMotion, RingPosition, lock_rows};

pub(crate) struct Activities {
    desktop: Entity<Desktop>,
    pub apps: Option<Entity<Apps>>,
    pub server: Option<Arc<Notices>>,
    store: Store,
    overflow: Overflow,
    disabled: Vec<String>,
    lock: Option<bool>,
    awake: Option<Instant>,
    wake: Option<Task<()>>,
    seen: std::collections::HashSet<DisplayId>,
    in_bar: bool,
    open: Option<(DisplayId, Surface)>,
    pub compact: Compact,
}

impl Activities {
    pub fn new(desktop: Entity<Desktop>, cx: &mut Context<Self>) -> Self {
        cx.observe(&desktop, |this, _, cx| this.builtins(cx)).detach();
        Self {
            desktop,
            apps: None,
            server: None,
            store: Store::default(),
            overflow: Overflow::default(),
            disabled: Vec::new(),
            lock: Some(false),
            awake: None,
            wake: None,
            seen: Default::default(),
            in_bar: true,
            open: None,
            compact: Compact::default(),
        }
    }

    pub fn configure(&mut self, settings: &Settings, cx: &mut Context<Self>) {
        self.disabled =
            settings.apps.iter().filter(|(_, app)| app.live == Some(false)).map(|(key, _)| key.clone()).collect();
        self.lock = match settings.live.lock_screen {
            LiveLock::None => None,
            LiveLock::Names => Some(false),
            LiveLock::All => Some(true),
        };
        self.in_bar = [&settings.bar.left, &settings.bar.center, &settings.bar.right]
            .into_iter()
            .flatten()
            .any(|id| id == "live");
        let off: Vec<_> = self
            .store
            .entries()
            .iter()
            .filter(|e| self.disabled.contains(&e.live.app))
            .map(|e| e.live.source.clone())
            .collect();
        for source in off {
            self.store.remove(&source);
        }
        self.refresh(cx);
    }

    pub fn bar_seen(&mut self, display: DisplayId, seen: bool, cx: &mut Context<Self>) {
        let changed = if seen { self.seen.insert(display) } else { self.seen.remove(&display) };
        if changed && !self.store.entries().is_empty() {
            self.refresh(cx);
        }
    }

    fn builtins(&mut self, cx: &mut Context<Self>) {
        let desktop = self.desktop.read(cx);
        let recording = desktop.recording.is_some();
        let awake = desktop.awake.flatten();
        let recorded = self.store.entries().iter().any(|e| e.live.source == Source::Recorder);
        if recorded == recording && awake == self.awake {
            return;
        }
        let (now, wall) = (Instant::now(), SystemTime::now());
        let own = |source, kind, title: &str, progress| {
            let mut item = Activity::new(source, String::new(), "org.dwerg.Shell".into(), "Dwerg".into());
            item.title = title.into();
            item.actions.push(("stop".into(), "Stop".into()));
            item.kind = kind;
            item.progress = progress;
            item
        };
        if recording && !recorded {
            self.store.set(
                own(Source::Recorder, Kind::Recording, "Screen Recording", Progress::Since(wall)),
                now,
                wall,
            );
        } else if !recording {
            self.store.remove(&Source::Recorder);
        }
        if self.awake != awake {
            self.awake = awake;
            self.store.remove(&Source::Awake);
            if let Some(at) = awake {
                let progress = Progress::Until(wall + at.saturating_duration_since(now));
                self.store.set(own(Source::Awake, Kind::Timer, "Keep Awake", progress), now, wall);
            }
        }
        self.refresh(cx);
    }

    pub fn hear(&mut self, change: Change, notice: Option<Box<Notice>>, cx: &mut Context<Self>) -> Vec<Event> {
        let (now, wall) = (Instant::now(), SystemTime::now());
        let mut notices = Vec::new();
        match change {
            Change::Set(mut item) => {
                if !item.app.starts_with(':')
                    && let Some(app) =
                        self.apps.as_ref().and_then(|apps| apps.read(cx).find(Some(&item.app), &item.name))
                {
                    item.name = app.name.to_string();
                    if matches!(item.source, Source::Launcher(..)) {
                        item.title.clone_from(&item.name);
                    }
                }
                let entry = self.store.entries().iter().find(|e| e.live.source == item.source);
                let began = item.progress_since.or_else(|| entry.map(|e| e.began));
                let pending = entry.is_some_and(|e| e.pending());
                let disabled = self.disabled.contains(&item.app);
                let end = item.state.ended();
                if let Some(event) = self.overflow.update(&item, end) {
                    if matches!(&event, Some(Event::Shown(n)) if matches!(n.id, Id::Number(_))) {
                        notices.push(Event::Gone(Id::Live(item.source.clone())));
                    }
                    notices.extend(event);
                    return notices;
                }
                if item.state == State::Cancelled {
                    self.store.remove(&item.source);
                } else if !disabled && !self.store.set(*item.clone(), now, wall) {
                    return self.overflow.start(&item).into_iter().collect();
                } else if !end && self.store.entries().iter().any(|e| e.live.source == item.source && e.pending()) {
                    if !pending {
                        self.schedule(now, wall, cx);
                    }
                    return notices;
                } else if end && !item.transient {
                    let mut notice = notice.map_or_else(
                        || {
                            let mut finished = message(&item);
                            finished.urgency = Urgency::Normal;
                            finished
                        },
                        |n| *n,
                    );
                    notice.is_passing = false;
                    let desktop = self.desktop.read(cx);
                    let front =
                        desktop.focus.and_then(|id| desktop.windows.get(&id)).is_some_and(|w| w.app_id == item.app);
                    if item.kind == Kind::Timer {
                        notice.urgency = Urgency::Critical;
                    } else if item.state == State::Done
                        && (front || began.is_none_or(|t| now.duration_since(t) < Duration::from_secs(5)))
                    {
                        notice.urgency = Urgency::Low;
                    }
                    notices.push(Event::Shown(Box::new(notice)));
                }
            }
            Change::Close(source) => {
                self.store.remove(&source);
                if self.overflow.0.remove(&source).is_some() {
                    notices.push(Event::Gone(Id::Live(source)));
                }
            }
            Change::Left(owner) => {
                self.overflow.0.retain(|_, who| *who != owner);
                if !self.store.entries().iter().any(|e| e.live.owner == owner) {
                    return notices;
                }
                for item in self.store.left(&owner, now) {
                    let mut notice = message(&item);
                    notice.id = Id::Stopped(item.source.clone());
                    notice.body = match item.progress.fraction() {
                        Some(value) => format!("Stopped at {:.0}%", value * 100.).into(),
                        None => "Stopped".into(),
                    };
                    notices.push(Event::Shown(Box::new(notice)));
                }
            }
        }
        self.refresh(cx);
        notices
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (now, wall) = (Instant::now(), SystemTime::now());
        self.store.advance(now, wall);
        let order = self.store.order(now, wall);
        self.compact = Compact::of(&order, wall, self.open.as_ref().map(|(on, _)| *on));
        if order.is_empty()
            && let Some((_, surface)) = &self.open
        {
            surface.close();
        }
        if let Some(server) = &self.server {
            server.publish(self.store.for_lock(self.lock, now, wall));
        }
        self.schedule(now, wall, cx);
        cx.notify();
    }

    fn schedule(&mut self, now: Instant, wall: SystemTime, cx: &mut Context<Self>) {
        let visible = !self.seen.is_empty() && (self.in_bar || self.open.is_some());
        self.wake = self.store.next(now, wall, visible).map(|after| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                this.update(cx, Self::refresh).ok();
            })
        });
    }

    pub fn listed(&self) -> Vec<Notice> {
        self.store
            .distinct()
            .filter(|e| !e.live.state.ended())
            .map(|e| {
                let mut notice = message(&e.live);
                notice.stays = true;
                let label = if e.hidden { "Show in Bar" } else { "Hide from Bar" };
                notice.buttons.push(Button { label: label.into(), act: Act::Key("visibility".into()) });
                notice
            })
            .collect()
    }

    pub fn toggle_hidden(&mut self, source: &Source, cx: &mut Context<Self>) {
        let hidden = self.store.entries().iter().any(|e| &e.live.source == source && e.hidden);
        self.store.hide(source, !hidden);
        self.refresh(cx);
    }

    pub fn press(&self, source: &Source, key: &str, cx: &mut App) {
        let Some(entry) = self.store.entries().iter().find(|e| &e.live.source == source) else { return };
        if key == "default" && !entry.live.opens {
            if let Some(apps) = &self.apps {
                apps.update(cx, |apps, cx| apps.open(&entry.live.app, cx));
            }
            return;
        }
        match source {
            Source::Recorder => {
                if let Some(stop) = &self.desktop.read(cx).recording {
                    stop.store(true, std::sync::atomic::Ordering::Release);
                }
            }
            Source::Awake => self.desktop.read(cx).keep_awake(None),
            _ => {
                if let Some(server) = self.server.clone() {
                    let (source, turn, key) = (source.clone(), entry.live.turn, key.to_owned());
                    let send = move |token: Option<String>, cx: &mut App| {
                        cx.background_spawn(async move { server.press(&source, turn, &key, token.as_deref()).await })
                            .detach();
                    };
                    if entry.live.opens {
                        activation_token(&entry.live.app, cx, send);
                    } else {
                        send(None, cx);
                    }
                }
            }
        }
    }
}

fn message(item: &Activity) -> Notice {
    Notice {
        id: match item.source {
            Source::Notice(id) if item.state.ended() => Id::Number(id),
            _ => Id::Live(item.source.clone()),
        },
        turn: item.turn,
        app: Some(item.app.as_str().into()),
        app_name: item.name.as_str().into(),
        app_icon: None,
        title: item.title.as_str().into(),
        body: item.detail.as_str().into(),
        picture: None,
        buttons: Vec::new(),
        opens: None,
        urgency: Urgency::Low,
        is_call: item.kind == Kind::Call,
        is_passing: false,
        stays: false,
        progress: item.progress.fraction(),
        chime: None,
        at: dwerg_services::clock::now(),
    }
}

#[derive(Default)]
struct Overflow(std::collections::HashMap<Source, String>);

impl Overflow {
    fn start(&mut self, item: &Activity) -> Option<Event> {
        if !item.state.ended() {
            if self.0.len() >= 256 {
                return None;
            }
            self.0.insert(item.source.clone(), item.owner.clone());
        }
        let mut notice = message(item);
        notice.urgency = Urgency::Normal;
        Some(Event::Shown(Box::new(notice)))
    }

    fn update(&mut self, item: &Activity, end: bool) -> Option<Option<Event>> {
        let owner = self.0.get_mut(&item.source)?;
        if !end {
            owner.clone_from(&item.owner);
            return Some(None);
        }
        self.0.remove(&item.source);
        Some(Some(if item.state == State::Cancelled {
            Event::Gone(Id::Live(item.source.clone()))
        } else {
            Event::Shown(Box::new(message(item)))
        }))
    }
}

/// The bus and the app supervisor can report the same exit in either order.
pub(crate) fn merge_exit(incoming: &mut Notice, previous: &Notice) -> bool {
    let (crash, stopped) = match (&incoming.id, &previous.id) {
        (Id::Crash(app), Id::Stopped(_)) if previous.app.as_ref() == Some(app) => (&*incoming, previous),
        (Id::Stopped(_), Id::Crash(app)) if incoming.app.as_ref() == Some(app) => (previous, &*incoming),
        _ => return false,
    };
    if (crash.at - stopped.at).num_milliseconds().unsigned_abs() > 5000 {
        return false;
    }
    let mut combined = crash.clone();
    combined.body =
        if crash.body.is_empty() { stopped.body.clone() } else { format!("{}\n{}", crash.body, stopped.body).into() };
    *incoming = combined;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_notifies_once_and_the_end_replaces_that_message() {
        let mut overflow = Overflow::default();
        let mut item = Activity::new(Source::Job("copy".into(), true), ":1.1".into(), "Files".into(), "Files".into());
        let Some(Event::Shown(first)) = overflow.start(&item) else { panic!("no overflow notice") };
        for n in 1..1000 {
            item.progress = Progress::Fraction(n as f64 / 1000.);
            assert!(matches!(overflow.update(&item, false), Some(None)));
        }
        item.state = State::Done;
        let Some(Some(Event::Shown(last))) = overflow.update(&item, true) else { panic!("no completion") };
        assert_eq!(first.id, last.id);
        assert!(overflow.0.is_empty());
    }

    #[test]
    fn overflow_completions_keep_the_notification_number_even_when_full() {
        let mut overflow = Overflow::default();
        let mut item = Activity::new(Source::Notice(1), String::new(), "Files".into(), "Files".into());
        overflow.start(&item);
        item.state = State::Done;
        let Some(Some(Event::Shown(last))) = overflow.update(&item, true) else { panic!("no completion") };
        assert_eq!(last.id, Id::Number(1));
        item.state = State::Running;
        for n in 2..258 {
            item.source = Source::Notice(n);
            overflow.start(&item);
        }
        item.source = Source::Notice(258);
        item.state = State::Failed;
        let Some(Event::Shown(last)) = overflow.start(&item) else { panic!("no room for an end") };
        assert_eq!(last.id, Id::Number(258));
    }
}
