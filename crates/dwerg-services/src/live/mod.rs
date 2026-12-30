//! Work in progress, independent of the bus, the shell and its clock.

mod hints;
mod jobs;
mod launcher;
mod lock;

use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime},
};

pub(crate) use hints::{Fields, Hints};
pub(crate) use jobs::Jobs;
pub(crate) use launcher::{Key as LauncherKey, Launchers, Look};
pub(crate) use lock::Screen;
pub use lock::{LockRow, Rows, follow_lock};
use serde::{Deserialize, Serialize};

const INTERVAL: Duration = Duration::from_millis(250);
const STALE: Duration = Duration::from_secs(8 * 3600);

/// Identity at the source, also used to address a button press.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A notification number.
    Notice(u32),
    /// A KDE job object and its interface version.
    Job(String, bool),
    /// One progress indicator per application and connection.
    Launcher(String, String),
    /// The shell's own screen recorder.
    Recorder,
    /// The keep-awake timer.
    Awake,
}

/// The fixed presentation an app may ask for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// A copy, download or other job.
    #[default]
    Task,
    /// Counts down to a deadline.
    Timer,
    /// Counts up from the start.
    Recording,
    /// A conversation.
    Call,
    /// A sequence of steps.
    Delivery,
}

/// A change of state never changes the start time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Under way.
    #[default]
    Running,
    /// Stopped until resumed.
    Paused,
    /// Needs the user's attention.
    Waiting,
    /// Completed successfully.
    Done,
    /// Ended in error.
    Failed,
    /// Withdrawn.
    Cancelled,
}

impl State {
    /// Whether this is an end.
    pub fn ended(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// A measure, or a time the shell can count from without asking again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Progress {
    /// No estimate.
    #[default]
    Unknown,
    /// Between zero and one.
    Fraction(f64),
    /// Bytes done and total.
    Amount(u64, u64),
    /// Current step (one-based) and number of steps.
    Step(u32, u32),
    /// Deadline.
    Until(SystemTime),
    /// Starting time.
    Since(SystemTime),
}

impl Progress {
    /// How far the ring and the bar are filled.
    pub fn fraction(self) -> Option<f64> {
        let n = match self {
            Self::Fraction(n) if n.is_finite() => n,
            Self::Amount(at, of) if of > 0 => at as f64 / of as f64,
            Self::Step(at, of) if of > 0 => at.saturating_sub(1) as f64 / of as f64,
            _ => return None,
        };
        Some(n.clamp(0., 1.))
    }

    /// The shortest time unit that can change the label.
    pub fn tick(self, now: SystemTime) -> Option<Duration> {
        match self {
            Self::Until(at) if at > now => {
                let left = at.duration_since(now).ok()?;
                // A countdown rounds up. At 1:02:00 the label still says 1h 02m.
                let seconds = left.as_secs() + u64::from(left.subsec_nanos() != 0);
                let boundary = if seconds >= 3600 { seconds / 60 * 60 } else { seconds };
                Some(left - Duration::from_secs(boundary - 1))
            }
            Self::Since(at) => {
                let elapsed = now.duration_since(at).unwrap_or_default();
                let unit = if elapsed.as_secs() >= 3600 { 60 } else { 1 };
                Some(Duration::from_secs((elapsed.as_secs() / unit + 1) * unit) - elapsed)
            }
            _ => None,
        }
    }

    /// Tabular text used in the bar and on the lock.
    pub fn label(self, now: SystemTime) -> String {
        match self {
            Self::Step(at, of) => format!("{at} of {of}"),
            Self::Until(at) => {
                let left = at.duration_since(now).unwrap_or_default();
                time(left.as_secs() + u64::from(left.subsec_nanos() != 0))
            }
            Self::Since(at) => time(now.duration_since(at).unwrap_or_default().as_secs()),
            _ => self.fraction().map(|n| format!("{:.0}%", n * 100.)).unwrap_or_default(),
        }
    }
}

fn time(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// All fields of one update. No application-supplied graphics or markup.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    /// Where it came from.
    pub source: Source,
    /// Unique connection name, empty for built-ins.
    pub owner: String,
    /// Desktop file id without its extension.
    pub app: String,
    /// Application name, independent of title.
    pub name: String,
    /// Presentation.
    pub kind: Kind,
    /// What is going on.
    pub title: String,
    /// One line of detail.
    pub detail: String,
    /// Optional short text, never on the lock.
    pub short: String,
    /// Progress reported by the sender.
    pub progress: Progress,
    /// An expected local delivery time, independent of the current step.
    pub expected: Option<String>,
    /// How it is going.
    pub state: State,
    /// Key and label of each action.
    pub actions: Vec<(String, String)>,
    /// There is a default action.
    pub opens: bool,
    /// Never show a title on the lock.
    pub private: bool,
    /// The application supplies its own completion notice.
    pub transient: bool,
    /// Grace period for a one-shot notification sender.
    pub grace: Option<Duration>,
    /// First value of an inferred activity, even if it has since left the bar.
    pub progress_since: Option<Instant>,
    /// Which of all that had the number of its notification.
    pub turn: u64,
}

impl Activity {
    /// A job without an estimate.
    pub fn new(source: Source, owner: String, app: String, name: String) -> Self {
        Self {
            source,
            owner,
            app,
            title: name.clone(),
            name,
            kind: Kind::Task,
            detail: String::new(),
            short: String::new(),
            progress: Progress::Unknown,
            expected: None,
            state: State::Running,
            actions: Vec::new(),
            opens: false,
            private: false,
            transient: false,
            grace: None,
            progress_since: None,
            turn: 0,
        }
    }
}

/// A change from one of the adapters.
#[derive(Clone, Debug)]
pub enum Change {
    /// A complete replacement.
    Set(Box<Activity>),
    /// Taken back, without a notice.
    Close(Source),
    /// A bus connection vanished.
    Left(String),
}

/// The times are monotonic except where the app supplied a wall clock.
pub struct Entry {
    /// Last update on screen.
    pub live: Activity,
    /// The user hid this one.
    pub hidden: bool,
    /// First seen.
    pub began: Instant,
    last: Instant,
    pending: Option<Activity>,
    expires: Option<Instant>,
    paused: Option<SystemTime>,
    samples: VecDeque<(Instant, f64)>,
}

impl Entry {
    /// A trailing value has already been scheduled.
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Demote a job whose sender stopped reporting progress.
    pub fn stale(&self, now: Instant) -> bool {
        self.live.kind != Kind::Timer && now.duration_since(self.last) >= STALE
    }

    /// Last time a sender was heard from.
    pub fn last_update(&self) -> Instant {
        self.last
    }

    /// A paused clock stays where it was.
    pub fn clock(&self, now: SystemTime) -> SystemTime {
        self.paused.unwrap_or(now)
    }

    /// Estimate only after two comparable periods of steady progress.
    pub fn minutes(&self) -> Option<u64> {
        let &(start, first) = self.samples.front()?;
        let &(end, last) = self.samples.back()?;
        let span = end.duration_since(start).as_secs_f64();
        if span < 5. || last <= first || self.live.state != State::Running {
            return None;
        }
        let speed = (last - first) / span;
        let &(middle, value) = self.samples.get(self.samples.len() / 2)?;
        let recent = (last - value) / end.duration_since(middle).as_secs_f64();
        if !((0.75..=1.25).contains(&(recent / speed))) {
            return None;
        }
        Some(((1. - last) / speed / 60.).round().max(1.) as u64)
    }

    fn set(&mut self, live: Activity, now: Instant, wall: SystemTime) {
        self.last = now;
        self.pending = None;
        self.expires = match live.state {
            State::Done => Some(now + Duration::from_secs(4)),
            State::Failed => Some(now + Duration::from_secs(60)),
            _ => None,
        };
        self.paused = (live.state == State::Paused).then_some(self.paused.unwrap_or(wall));
        if let Some(value) = live.progress.fraction() {
            if self.samples.back().is_some_and(|(_, old)| *old > value) {
                self.samples.clear();
            }
            self.samples.retain(|(at, _)| now.duration_since(*at) <= Duration::from_secs(20));
            self.samples.push_back((now, value));
        }
        self.live = live;
    }
}

/// A bounded set with a single trailing update per running item.
#[derive(Default)]
pub struct Store {
    entries: Vec<Entry>,
    pinned: Option<Source>,
}

impl Store {
    /// All entries including the ones only in the message list.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Makes this the large one until it ends.
    pub fn pin(&mut self, source: &Source) {
        self.pinned = Some(source.clone());
    }

    /// Puts one away or brings it back.
    pub fn hide(&mut self, source: &Source, hidden: bool) {
        if let Some(entry) = self.entries.iter_mut().find(|e| &e.live.source == source) {
            entry.hidden = hidden;
        }
    }

    /// A receiver may show an ordinary notice instead when the store is full.
    pub fn set(&mut self, live: Activity, now: Instant, wall: SystemTime) -> bool {
        if live.state == State::Cancelled {
            self.remove(&live.source);
            return true;
        }
        if let Some(entry) = self.entries.iter_mut().find(|e| e.live.source == live.source) {
            if live.state.ended() || entry.live.owner != live.owner || now >= entry.last + INTERVAL {
                entry.set(live, now, wall);
            } else {
                entry.pending = Some(live);
            }
            return true;
        }
        if self.entries.len() >= 32 || self.entries.iter().filter(|e| e.live.app == live.app).count() >= 8 {
            return false;
        }
        let mut entry = Entry {
            live: live.clone(),
            hidden: false,
            began: now,
            last: now,
            pending: None,
            expires: None,
            paused: None,
            samples: VecDeque::new(),
        };
        entry.set(live, now, wall);
        self.entries.push(entry);
        true
    }

    /// Removes a withdrawn or disconnected source.
    pub fn remove(&mut self, source: &Source) {
        self.entries.retain(|e| &e.live.source != source);
        if self.pinned.as_ref() == Some(source) {
            self.pinned = None;
        }
    }

    /// Returns only work that ran long enough for a stopped notice.
    pub fn left(&mut self, owner: &str, now: Instant) -> Vec<Activity> {
        let mut stopped = Vec::new();
        let richer: Vec<_> = self
            .entries
            .iter()
            .filter(|e| !matches!(e.live.source, Source::Launcher(..)))
            .map(|e| e.live.app.clone())
            .collect();
        self.entries.retain_mut(|e| {
            if e.live.owner != owner || e.live.state.ended() {
                return true;
            }
            if matches!(e.live.source, Source::Launcher(..)) && richer.contains(&e.live.app) {
                return false;
            }
            if let Some(grace) = e.live.grace.filter(|_| now.duration_since(e.last) < Duration::from_secs(1)) {
                if let Some(live) = e.pending.take() {
                    e.live = live;
                    e.last = now;
                }
                e.expires = Some(e.last + grace);
                return true;
            }
            if now.duration_since(e.began) >= Duration::from_secs(5) {
                stopped.push(e.pending.take().unwrap_or_else(|| e.live.clone()));
            }
            false
        });
        stopped
    }

    /// Also includes hidden work, for the message list.
    pub fn distinct(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter().filter(|e| {
            !matches!(e.live.source, Source::Launcher(..))
                || !self
                    .entries
                    .iter()
                    .any(|other| other.live.app == e.live.app && !matches!(other.live.source, Source::Launcher(..)))
        })
    }

    /// Wait only for an outstanding update, a timed end, or a visible clock.
    pub fn next(&self, now: Instant, wall: SystemTime, visible: bool) -> Option<Duration> {
        self.entries
            .iter()
            .flat_map(|e| {
                let at = |t: Instant| t.saturating_duration_since(now);
                let tick = visible && !e.hidden && !e.live.state.ended() && e.paused.is_none();
                [
                    e.expires.map(at),
                    e.pending.as_ref().map(|_| at(e.last + INTERVAL)),
                    tick.then(|| e.live.progress.tick(wall)).flatten(),
                ]
            })
            .flatten()
            .min()
    }

    /// Publishes trailing values and retires the tick or warning.
    pub fn advance(&mut self, now: Instant, wall: SystemTime) {
        self.entries.retain_mut(|e| {
            if now >= e.last + INTERVAL
                && let Some(live) = e.pending.take()
            {
                e.set(live, now, wall);
            }
            e.expires.is_none_or(|at| at > now)
        });
        if !self.entries.iter().any(|e| Some(&e.live.source) == self.pinned.as_ref()) {
            self.pinned = None;
        }
    }

    /// The bar's order. A launcher signal never doubles a richer source.
    pub fn order(&self, now: Instant, wall: SystemTime) -> Vec<&Entry> {
        let mut entries: Vec<_> = self.distinct().rev().filter(|e| !e.hidden).collect();
        entries.sort_by_key(|e| {
            let live = &e.live;
            if self.pinned.as_ref() == Some(&live.source) {
                return 0;
            }
            if e.stale(now) {
                return 5;
            }
            match live {
                Activity { state: State::Waiting | State::Failed, .. } => 1,
                Activity { kind: Kind::Call, .. } => 2,
                Activity { kind: Kind::Timer, progress: Progress::Until(at), .. }
                    if at.duration_since(wall).unwrap_or_default().as_secs() < 60 =>
                {
                    3
                }
                _ => 4,
            }
        });
        entries
    }
}

pub(crate) async fn identity(bus: &zbus::Connection, owner: &str) -> Option<String> {
    let proxy = zbus::fdo::DBusProxy::new(bus).await.ok()?;
    let pid = proxy.get_connection_unix_process_id(owner.try_into().ok()?).await.ok()?;
    crate::media::unit::app_of(pid)
}

pub(crate) async fn connected(bus: &zbus::Connection, owner: &str) -> Option<bool> {
    let proxy = zbus::fdo::DBusProxy::new(bus).await.ok()?;
    proxy.name_has_owner(owner.try_into().ok()?).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(id: u32) -> Activity {
        let mut item = Activity::new(Source::Notice(id), id.to_string(), (id / 10).to_string(), "Files".into());
        item.title = "Confidential".into();
        item.detail = "Secret".into();
        item.progress = Progress::Fraction(0.43);
        item
    }

    #[test]
    fn bounded_order_and_redaction_survive_churn() {
        let mut store = Store::default();
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut seed = 8993u64;
        for i in 0..10000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let id = ((seed >> 24) % 40) as u32;
            let now = start + Duration::from_millis(i * 111);
            store.advance(now, wall);
            let mut item = task(id);
            match seed >> 60 {
                0 => {
                    store.left(&item.owner, now);
                }
                1 => store.remove(&item.source),
                _ => {
                    item.state = match seed % 13 {
                        0 => State::Cancelled,
                        1 => State::Waiting,
                        2 => State::Done,
                        3 => State::Failed,
                        _ => State::Running,
                    };
                    store.set(item, now, wall);
                }
            }
            assert!(store.entries().len() <= 32);
            for app in ["0", "1", "2", "3"] {
                assert!(store.entries().iter().filter(|e| e.live.app == app).count() <= 8);
            }
            let rows = store.for_lock(Some(false), now, wall);
            assert!(rows.rows.len() <= 3 && rows.rows.iter().all(|row| row.title == "Files" && row.detail.is_empty()));
            assert_eq!(store.for_lock(None, now, wall), Rows::default());
        }
    }

    #[test]
    fn a_clock_wakes_at_the_first_instant_its_label_changes() {
        let now = SystemTime::now();
        let fraction = Duration::from_nanos(123_456_789);
        for seconds in [1, 3599, 3600, 3720, 3750, 7200] {
            let span = Duration::from_secs(seconds) + fraction;
            for progress in [Progress::Since(now - span), Progress::Until(now + span)] {
                let Some(tick) = progress.tick(now) else { panic!("no clock") };
                let label = progress.label(now);
                assert_eq!(progress.label(now + tick - Duration::from_nanos(1)), label);
                assert_ne!(progress.label(now + tick), label);
            }
        }
    }

    #[test]
    fn a_burst_takes_four_updates_and_always_the_last_one() {
        let (start, wall) = (Instant::now(), SystemTime::now());
        let mut store = Store::default();
        assert_eq!(store.next(start, wall, true), None);
        let mut changes = 0;
        for n in 0..1000 {
            let at = start + Duration::from_millis(n);
            let mut item = task(1);
            item.progress = Progress::Fraction(n as f64 / 1000.);
            let old = store.entries().first().map(|e| e.live.progress);
            store.set(item, at, wall);
            changes += usize::from(old != Some(store.entries()[0].live.progress));
        }
        assert_eq!(changes, 4);
        let end = start + Duration::from_secs(1);
        store.advance(end, wall);
        assert_eq!(store.entries()[0].live.progress, Progress::Fraction(0.999));
        assert_eq!(store.next(end, wall, true), None);
    }

    #[test]
    fn only_rank_pin_or_end_changes_the_leader_and_a_death_leaves_one_line() {
        let mut store = Store::default();
        let (at, wall) = (Instant::now(), SystemTime::now());
        for id in [1, 2, 1] {
            store.set(task(id), at, wall);
        }
        let now = at + INTERVAL;
        store.advance(now, wall);
        assert_eq!(store.order(now, wall)[0].live.source, Source::Notice(2));
        let mut wait = task(1);
        wait.state = State::Waiting;
        wait.private = true;
        let now = now + INTERVAL;
        store.set(wait, now, wall);
        assert_eq!(store.for_lock(Some(true), now, wall).rows[0].title, "Files");
        store.pin(&Source::Notice(2));
        assert_eq!(store.order(now, wall)[0].live.source, Source::Notice(2));
        let now = now + Duration::from_secs(5);
        let stopped = store.left("2", now);
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].progress.label(wall), "43%");
        assert!(store.left("2", now).is_empty());
        assert_eq!(store.order(now, wall).len(), 1);
    }
}
