//! Ends an Xwayland that the main thread has waited for too long. The window manager asks it things and waits for the
//! answer, and one that stands still would stop the desktop.

use std::{
    io,
    os::fd::{AsFd, OwnedFd},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
    process::{Pid, Signal, WaitId, WaitIdOptions, pidfd_send_signal, waitid},
    thread::gettid,
    time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime},
};

/// How long the desktop can stand still for an Xwayland that is stopped and cannot answer.
const STOPPED: Duration = Duration::from_millis(250);
/// How long it can for one answer of any other. An end costs the user every X11 app, and at a load of 65 the desk tests
/// waited 0.9 s for an Xwayland in order.
const MOST: Duration = Duration::from_secs(2);
/// How long it can for all answers together. A client that gives the X server much to do has each of them come late.
const LONGEST: Duration = Duration::from_secs(5);
/// Between two looks at it from then on.
const AGAIN: Timespec = Timespec { tv_sec: 0, tv_nsec: 50_000_000 };

/// The clock of a thread that lives as long as the process it looks after.
#[derive(Debug)]
pub(super) struct Watch {
    timer: Arc<OwnedFd>,
    /// When the main thread went into the module.
    visit: Arc<Mutex<Option<Instant>>>,
    /// How many visits there are in each other. The outermost counts.
    depth: AtomicU32,
}

fn after(wait: Duration) -> Itimerspec {
    let none = Timespec { tv_sec: 0, tv_nsec: 0 };
    let value = Timespec { tv_sec: wait.as_secs() as i64, tv_nsec: wait.subsec_nanos().into() };
    Itimerspec { it_interval: none, it_value: value }
}

impl Watch {
    /// Looks after the thread that calls this.
    pub fn new(process: OwnedFd) -> io::Result<Self> {
        let timer = Arc::new(timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)?);
        let (main, visit) = (gettid(), Arc::default());
        let (its_timer, its_visit) = (timer.clone(), Arc::clone(&visit));
        std::thread::Builder::new()
            .name("x11-watch".into())
            .spawn(move || look_after(&process, &its_timer, main, &its_visit))?;
        Ok(Self { timer, visit, depth: AtomicU32::new(0) })
    }

    /// The main thread goes into the module.
    pub fn begin(&self) {
        if self.depth.fetch_add(1, Relaxed) > 0 {
            return;
        }
        *self.visit.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        self.set(STOPPED);
    }

    /// It is out again.
    pub fn end(&self) {
        if self.depth.fetch_sub(1, Relaxed) > 1 {
            return;
        }
        self.set(Duration::ZERO);
        *self.visit.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn set(&self, wait: Duration) {
        if let Err(error) = timerfd_settime(&self.timer, TimerfdTimerFlags::empty(), &after(wait)) {
            tracing::warn!(%error, "nobody looks after Xwayland");
        }
    }
}

/// Whether a child of this process is stopped. That it is stays there for others to ask.
fn is_stopped(process: &OwnedFd) -> bool {
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    waitid(WaitId::PidFd(process.as_fd()), options).is_ok_and(|status| status.is_some())
}

/// How far a thread of this process has come: how long it has run and waited to, and how often. It stays as it is while the
/// thread sleeps, so with each answer it is another one.
fn progress(thread: Pid) -> String {
    std::fs::read_to_string(format!("/proc/self/task/{}/schedstat", thread.as_raw_nonzero())).unwrap_or_default()
}

fn look_after(process: &OwnedFd, timer: &OwnedFd, main: Pid, visit: &Mutex<Option<Instant>>) {
    let mut last = (String::new(), Instant::now());
    loop {
        let mut both = [PollFd::new(process, PollFlags::IN), PollFd::new(timer, PollFlags::IN)];
        while let Err(Errno::INTR) = poll(&mut both, None) {}
        if !both[0].revents().is_empty() {
            return;
        }
        // Before the lock, so that a pause of this thread, in which the main one cannot end the visit, does not count.
        let at = Instant::now();
        // The timer can have run out for a visit that has ended since. One that has not cannot end before the signal.
        let visit = visit.lock().unwrap_or_else(PoisonError::into_inner);
        let now = progress(main);
        if now != last.0 {
            last = (now, Instant::now());
        }
        let waited = visit.map_or(Duration::ZERO, |begin| at.saturating_duration_since(begin));
        let is_late = waited >= MOST && at.saturating_duration_since(last.1) >= MOST || waited >= LONGEST;
        if is_late || waited >= STOPPED && is_stopped(process) {
            tracing::error!("the desktop waited {waited:?} for Xwayland, which is ended with all X11 apps");
            // It ends by itself at times just then.
            let _ = pidfd_send_signal(process, Signal::KILL);
            return;
        }
        drop(visit);
        // The timer stays as it is until the main thread sets it.
        let _ = poll(&mut both[..1], Some(&AGAIN));
    }
}

#[cfg(test)]
mod tests {
    use std::{os::unix::process::ExitStatusExt, process::Command, thread::sleep};

    use rustix::process::{Pid, PidfdFlags, pidfd_open};

    use super::*;

    #[test]
    fn only_a_visit_that_lasts_ends_the_process() {
        #[allow(clippy::disallowed_methods, reason = "it is no program of the desktop's")]
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let process = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
        let watch = Watch::new(process.try_clone().unwrap()).unwrap();
        watch.begin();
        watch.end();
        sleep(STOPPED * 2);
        assert!(child.try_wait().unwrap().is_none());
        // One that runs has longer, and that again with each answer.
        watch.begin();
        for _ in 0..12 {
            sleep(STOPPED);
        }
        assert!(child.try_wait().unwrap().is_none());
        // Though not for ever.
        let begin = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(begin.elapsed() < LONGEST);
            sleep(STOPPED);
        }
    }

    #[test]
    fn one_that_gives_no_answer_is_ended_before_that() {
        #[allow(clippy::disallowed_methods, reason = "it is no program of the desktop's")]
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let process = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
        let watch = Watch::new(process).unwrap();
        let begin = Instant::now();
        watch.begin();
        assert_eq!(child.wait().unwrap().signal(), Some(Signal::KILL.as_raw()));
        assert!((MOST..LONGEST).contains(&begin.elapsed()));
    }

    #[test]
    fn a_stopped_process_is_ended_sooner() {
        #[allow(clippy::disallowed_methods, reason = "it is no program of the desktop's")]
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let process = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
        let watch = Watch::new(process.try_clone().unwrap()).unwrap();
        pidfd_send_signal(&process, Signal::STOP).unwrap();
        let begin = Instant::now();
        watch.begin();
        assert_eq!(child.wait().unwrap().signal(), Some(Signal::KILL.as_raw()));
        assert!((STOPPED..MOST).contains(&begin.elapsed()));
    }
}
