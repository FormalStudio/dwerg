//! Ends an Xwayland that the main thread has waited for too long. The window manager asks it things and waits for the
//! answer, and one that stands still would stop the desktop.

use std::{
    io,
    os::fd::OwnedFd,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
    process::{Signal, pidfd_send_signal},
    time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime},
};

/// How long the desktop can stand still for X11. An end costs the user every X11 app, and at a load of 65 the desk tests
/// waited 0.9 s for an Xwayland in order.
const MOST: Duration = Duration::from_secs(2);

/// The clock of a thread that lives as long as the process it looks after.
#[derive(Debug)]
pub(super) struct Watch {
    timer: Arc<OwnedFd>,
    /// When the main thread went into the module.
    visit: Arc<Mutex<Option<Instant>>>,
}

fn after(wait: Duration) -> Itimerspec {
    let none = Timespec { tv_sec: 0, tv_nsec: 0 };
    let value = Timespec { tv_sec: wait.as_secs() as i64, tv_nsec: wait.subsec_nanos().into() };
    Itimerspec { it_interval: none, it_value: value }
}

impl Watch {
    pub fn new(process: OwnedFd) -> io::Result<Self> {
        let timer = Arc::new(timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)?);
        let visit = Arc::default();
        let (its_timer, its_visit) = (timer.clone(), Arc::clone(&visit));
        std::thread::Builder::new()
            .name("x11-watch".into())
            .spawn(move || look_after(&process, &its_timer, &its_visit))?;
        Ok(Self { timer, visit })
    }

    /// The main thread goes into the module.
    pub fn begin(&self) {
        *self.visit.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        self.set(MOST);
    }

    /// It is out again.
    pub fn end(&self) {
        self.set(Duration::ZERO);
        *self.visit.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn set(&self, wait: Duration) {
        if let Err(error) = timerfd_settime(&self.timer, TimerfdTimerFlags::empty(), &after(wait)) {
            tracing::warn!(%error, "nobody looks after Xwayland");
        }
    }
}

fn look_after(process: &OwnedFd, timer: &OwnedFd, visit: &Mutex<Option<Instant>>) {
    loop {
        let mut both = [PollFd::new(process, PollFlags::IN), PollFd::new(timer, PollFlags::IN)];
        while let Err(Errno::INTR) = poll(&mut both, None) {}
        if !both[0].revents().is_empty() {
            return;
        }
        // The timer can have run out for a visit that has ended since. One that has not cannot end before the signal.
        let visit = visit.lock().unwrap_or_else(PoisonError::into_inner);
        if visit.is_some_and(|begin| begin.elapsed() >= MOST) {
            tracing::error!("the desktop waited {MOST:?} for Xwayland, which is ended with all X11 apps");
            // It ends by itself at times just then.
            let _ = pidfd_send_signal(process, Signal::KILL);
            return;
        }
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
        sleep(MOST + MOST / 4);
        assert!(child.try_wait().unwrap().is_none());
        pidfd_send_signal(&process, Signal::STOP).unwrap();
        watch.begin();
        assert_eq!(child.wait().unwrap().signal(), Some(Signal::KILL.as_raw()));
    }
}
