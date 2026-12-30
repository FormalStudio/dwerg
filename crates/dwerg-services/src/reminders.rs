//! Notifications of events at the time that they ask for, each once, also over a restart of the desktop.

use std::{collections::HashMap, io, path::PathBuf};

use async_channel::Receiver;
use async_io::Async;
use chrono::{Local, TimeZone};
use futures_lite::future;
use rustix::{
    fd::OwnedFd,
    io::Errno,
    time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime},
};
use serde::{Deserialize, Serialize};
use zbus::Connection;

use crate::{
    clock::ClockFormat,
    feeds::{read_kept, write_kept},
    notify::{Notification, Presses, Shown, show},
};

/// How long Snooze is, in seconds.
pub const SNOOZE: i64 = 10 * 60;

const BUTTON: [&str; 2] = ["snooze", "Snooze"];

/// Something to tell the user.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Reminder {
    /// When to tell it, in seconds of the Unix time.
    pub at: i64,
    /// The event.
    pub title: String,
    /// Where it is, or nothing.
    pub place: String,
    /// When it starts.
    pub starts: i64,
    /// When it is over. After that it is told no more.
    pub ends: i64,
    /// Whether it takes whole days.
    pub all_day: bool,
}

impl Reminder {
    /// The line under the title.
    pub fn text(&self, now: i64, format: &ClockFormat) -> String {
        let local = |at| Local.timestamp_opt(at, 0).earliest();
        let (Some(starts), Some(today)) = (local(self.starts), local(now)) else { return self.place.clone() };
        let days = (starts.date_naive() - today.date_naive()).num_days();
        let day = match days {
            0 => "Today".to_owned(),
            1 => "Tomorrow".to_owned(),
            _ => format.day(&starts),
        };
        let time = ClockFormat { date: false, weekday: false, seconds: false, ..format.clone() }.text(&starts);
        let when = if self.all_day {
            day
        } else if days == 0 {
            time
        } else {
            format!("{day}, {time}")
        };
        if self.place.is_empty() { when } else { format!("{when}, {}", self.place) }
    }
}

/// All that are to come, and how their times are written.
#[derive(Clone, Debug)]
pub struct Coming {
    /// In any order.
    pub all: Vec<Reminder>,
    /// The clock of the user.
    pub format: ClockFormat,
}

/// The time, or that of a test.
pub trait Clock {
    /// In seconds of the Unix time.
    fn now(&self) -> i64;
    /// Returns when it is that late, or when somebody has set the clock.
    fn until(&self, at: i64) -> impl Future<Output = ()>;
}

/// The machine's clock. It counts through a sleep, which ends the wait on waking.
pub struct Wall(Async<OwnedFd>);

impl Wall {
    /// A timer that has not been asked yet.
    pub fn new() -> io::Result<Self> {
        let flags = TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC;
        Ok(Self(Async::new(timerfd_create(TimerfdClockId::Realtime, flags)?)?))
    }

    /// What it says now, in seconds of the Unix time.
    pub fn time() -> i64 {
        Local::now().timestamp()
    }
}

impl Clock for Wall {
    fn now(&self) -> i64 {
        Self::time()
    }

    async fn until(&self, at: i64) {
        let time = |tv_sec| Timespec { tv_sec, tv_nsec: 0 };
        // Zero would turn the timer off.
        let once = Itimerspec { it_interval: time(0), it_value: time(at.max(1)) };
        let flags = TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET;
        if let Err(error) = timerfd_settime(self.0.get_ref(), flags, &once)
            && error != Errno::CANCELED
        {
            tracing::warn!("no timer for reminders: {error}");
            return future::pending().await;
        }
        let read = |timer: &OwnedFd| match rustix::io::read(timer, &mut [0; 8]) {
            Ok(_) | Err(Errno::CANCELED) => Ok(()),
            Err(error) => Err(io::Error::from(error)),
        };
        self.0.read_with(read).await.ok();
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct Kept {
    /// All until then were told.
    since: Option<i64>,
    snoozed: Vec<Reminder>,
}

/// Which are told and which are still to come.
struct Queue {
    file: PathBuf,
    kept: Kept,
    all: Vec<Reminder>,
}

impl Queue {
    fn next(&self) -> Option<i64> {
        let since = self.kept.since.unwrap_or(i64::MAX);
        let coming = self.all.iter().map(|one| one.at).filter(|at| *at > since);
        coming.chain(self.kept.snoozed.iter().map(|one| one.at)).min()
    }

    fn due(&mut self, now: i64) -> Vec<Reminder> {
        // One who turns it on now is not told what was before.
        let since = self.kept.since.unwrap_or(now);
        let mut due: Vec<_> = self.kept.snoozed.extract_if(.., |one| one.at <= now).collect();
        let is_due = |one: &&Reminder| one.at > since && one.at <= now;
        due.extend(self.all.iter().filter(is_due).filter(|one| one.ends.max(one.at + SNOOZE) > now).cloned());
        due.sort_by_key(|one| one.at);
        if !due.is_empty() || self.kept.since.is_none() || since > now {
            self.kept.since = Some(now);
            self.write();
        }
        self.kept.since = Some(now);
        due
    }

    fn snooze(&mut self, one: Reminder, now: i64) {
        self.kept.snoozed.push(Reminder { at: now + SNOOZE, ..one });
        self.write();
    }

    fn write(&self) {
        if let Err(error) = write_kept(&self.file, &self.kept) {
            tracing::warn!("which reminders were told is not kept: {error}");
        }
    }
}

fn plain(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Tells each of them at its time, until nobody sends any more. `changes` has all that are to come, each time that they are
/// others.
pub async fn tell<C: Clock>(
    user: &Connection,
    clock: &C,
    file: PathBuf,
    changes: Receiver<Coming>,
) -> zbus::Result<()> {
    enum Happened {
        Changed(Coming),
        Pressed(Shown, String),
        Due,
    }
    let mut presses = Presses::new(user).await?;
    let mut queue = Queue { kept: read_kept(&file), file, all: Vec::new() };
    let mut told: HashMap<Shown, Reminder> = HashMap::new();
    let Ok(Coming { all, mut format }) = changes.recv().await else { return Ok(()) };
    queue.all = all;
    loop {
        let now = clock.now();
        for one in queue.due(now) {
            let what = Notification {
                icon: "x-office-calendar-symbolic",
                title: &one.title,
                // A body can have markup, and who writes an event is not the user alone.
                body: &plain(&one.text(now, &format)),
                buttons: &[BUTTON],
                ..Notification::default()
            };
            let notice = show(user, what).await;
            told.retain(|_, one| one.ends.max(one.at) + 86_400 > now);
            if !notice.is_none() {
                told.insert(notice, one);
            }
        }
        let changed = async { changes.recv().await.ok().map(Happened::Changed) };
        let pressed = async { presses.next().await.map(|press| Happened::Pressed(press.notice, press.action)) };
        let due = async {
            match queue.next() {
                Some(at) => clock.until(at).await,
                None => future::pending().await,
            }
            Some(Happened::Due)
        };
        match future::or(future::or(changed, pressed), due).await {
            None => return Ok(()),
            Some(Happened::Due) => {}
            Some(Happened::Changed(coming)) => (queue.all, format) = (coming.all, coming.format),
            Some(Happened::Pressed(notice, action)) if action == BUTTON[0] => {
                if let Some(one) = told.remove(&notice) {
                    queue.snooze(one, clock.now());
                }
            }
            Some(Happened::Pressed(..)) => {}
        }
    }
}
