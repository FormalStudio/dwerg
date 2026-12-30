//! The NativeDesktop notification hints and the conservative fallback for plain value updates.
use super::{Activity, Kind, Progress, Source, State};
use crate::notices::{Act, Notice, get, text};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant, UNIX_EPOCH},
};
use zbus::zvariant::{OwnedValue, Value};

pub(crate) type Fields = HashMap<String, OwnedValue>;

#[derive(Default)]
pub(crate) struct Hints {
    values: HashMap<u32, (Instant, i32, bool)>,
    // The gap between two one-shot updates counts towards the time the job ran.
    retired: VecDeque<(u32, Arc<str>, i32, Instant)>,
}

impl Hints {
    pub fn retire(&mut self, id: u32, name: Arc<str>) {
        if let Some((start, last, true)) = self.values.remove(&id) {
            if self.retired.len() == 256 {
                self.retired.pop_front();
            }
            self.retired.push_back((id, name, last, start));
        }
    }

    pub fn forget(&mut self, id: u32) {
        self.values.remove(&id);
    }

    pub fn read(
        &mut self,
        id: u32,
        owner: &str,
        notice: &Notice,
        fields: &Fields,
        timeout: i32,
        now: Instant,
    ) -> Option<Activity> {
        let string = |key| get::<&str>(fields, key);
        let kind = string("x-dwerg-live");
        let value = get::<i32>(fields, "value").filter(|n| (0..=100).contains(n));
        let previous = self.retired.iter().position(|(key, ..)| *key == id).and_then(|i| self.retired.remove(i));
        let mut progress_since = None;
        if kind.is_none() {
            if fields.contains_key("x-canonical-private-synchronous") || (timeout > 0 && timeout < 3000) {
                self.forget(id);
                return None;
            }
            let Some(n) = value else {
                self.forget(id);
                return None;
            };
            let resumed = previous.filter(|(_, name, last, _)| *name == notice.app_name && n >= *last);
            let first = resumed.map_or(now, |(_, _, _, start)| start);
            let (start, last, live) = self.values.entry(id).or_insert((first, n, false));
            if n < *last {
                *start = now;
                *live = false;
            }
            *last = n;
            *live |= now.duration_since(*start) >= Duration::from_secs(2);
            if !*live {
                return None;
            }
            progress_since = Some(*start);
        } else {
            self.forget(id);
        }
        // An unverified name may label the sender, but cannot select an installed app or its preferences.
        let name = if notice.app_name.is_empty() { "Unknown app".to_owned() } else { notice.app_name.to_string() };
        let mut item = Activity::new(Source::Notice(id), owner.to_owned(), format!(":{name}"), name);
        item.progress_since = progress_since;
        item.kind = match kind {
            Some("timer") => Kind::Timer,
            Some("recording") => Kind::Recording,
            Some("call") => Kind::Call,
            Some("delivery") => Kind::Delivery,
            _ => Kind::Task,
        };
        item.state = match string("x-dwerg-live-state") {
            Some("done") => State::Done,
            Some("cancelled") => State::Cancelled,
            Some("failed") => State::Failed,
            Some("waiting") => State::Waiting,
            Some("paused") => State::Paused,
            _ if kind.is_none() && value == Some(100) => State::Done,
            _ => State::Running,
        };
        if item.state.ended() {
            self.forget(id);
        }
        let pair = |key| match &**fields.get(key)? {
            Value::Structure(s) => Some(s.fields()),
            _ => None,
        };
        let date = |key| UNIX_EPOCH.checked_add(Duration::from_millis(u64::try_from(get::<i64>(fields, key)?).ok()?));
        if item.kind == Kind::Delivery {
            item.expected = date("x-dwerg-live-until").and_then(|at| {
                let seconds = i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
                chrono::DateTime::from_timestamp(seconds, 0)
                    .map(|time| time.with_timezone(&chrono::Local).format("%H:%M").to_string())
            });
        }
        item.progress = if let Some([Value::U64(done), Value::U64(total)]) = pair("x-dwerg-live-amount")
            && *total > 0
        {
            Progress::Amount(*done, *total)
        } else if let Some([Value::U32(at), Value::U32(of)]) = pair("x-dwerg-live-step")
            && *of > 0
        {
            Progress::Step((*at).clamp(1, *of), *of)
        } else if let Some(at) = date("x-dwerg-live-until") {
            Progress::Until(at)
        } else if let Some(at) = date("x-dwerg-live-since") {
            Progress::Since(at)
        } else {
            value.map_or(Progress::Unknown, |n| Progress::Fraction(n as f64 / 100.))
        };
        item.private = get(fields, "x-dwerg-live-private").unwrap_or(false);
        item.short = text::line(string("x-dwerg-live-short").unwrap_or_default(), 8);
        item.title = text::line(&notice.title, 200);
        item.detail = text::line(&notice.body, 400);
        item.opens = notice.opens.is_some();
        item.actions = notice
            .buttons
            .iter()
            .filter_map(|button| match &button.act {
                Act::Key(key) => Some((key.to_string(), button.label.to_string())),
                _ => None,
            })
            .take(2)
            .collect();
        if !item.opens && item.actions.is_empty() {
            item.grace = Some(Duration::from_millis(if timeout > 0 { timeout as u64 } else { 10000 }));
        }
        Some(item)
    }
}

#[test]
fn progress_history_keeps_only_the_last_256_scripts() {
    let mut hints = Hints::default();
    for id in 1..=257 {
        hints.values.insert(id, (Instant::now(), 40, true));
        hints.retire(id, "Backup".into());
    }
    assert!(hints.values.is_empty());
    assert_eq!(hints.retired.len(), 256);
    assert!(hints.retired.iter().map(|r| r.0).eq(2..=257));
}
