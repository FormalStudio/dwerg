//! Ends an Xwayland that the main thread has waited for too long. The window manager asks it things and waits for the
//! answer, and one that stands still would stop the desktop.

use std::{io, os::fd::OwnedFd, sync::Arc, time::Duration};

use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
    process::{Signal, pidfd_send_signal},
    time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime},
};

/// How long the desktop can stand still for X11.
const MOST: Duration = Duration::from_millis(500);

/// The clock of a thread that lives as long as the process it looks after.
#[derive(Debug)]
pub(super) struct Watch {
    timer: Arc<OwnedFd>,
}

fn after(wait: Duration) -> Itimerspec {
    let none = Timespec { tv_sec: 0, tv_nsec: 0 };
    let value = Timespec { tv_sec: wait.as_secs() as i64, tv_nsec: wait.subsec_nanos().into() };
    Itimerspec { it_interval: none, it_value: value }
}

impl Watch {
    pub fn new(process: OwnedFd) -> io::Result<Self> {
        let timer = Arc::new(timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)?);
        let own = timer.clone();
        std::thread::Builder::new().name("x11-watch".into()).spawn(move || look_after(&process, &own))?;
        Ok(Self { timer })
    }

    /// The main thread goes into the module.
    pub fn begin(&self) {
        self.set(MOST);
    }

    /// It is out again.
    pub fn end(&self) {
        self.set(Duration::ZERO);
    }

    fn set(&self, wait: Duration) {
        if let Err(error) = timerfd_settime(&self.timer, TimerfdTimerFlags::empty(), &after(wait)) {
            tracing::warn!(%error, "nobody looks after Xwayland");
        }
    }
}

fn look_after(process: &OwnedFd, timer: &OwnedFd) {
    let mut both = [PollFd::new(process, PollFlags::IN), PollFd::new(timer, PollFlags::IN)];
    while let Err(Errno::INTR) = poll(&mut both, None) {}
    if both[0].revents().is_empty() {
        tracing::error!("the desktop waited {MOST:?} for Xwayland, which is ended with all X11 apps");
        // It ends by itself at times just then.
        let _ = pidfd_send_signal(process, Signal::KILL);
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
        sleep(MOST + MOST / 2);
        assert!(child.try_wait().unwrap().is_none());
        pidfd_send_signal(&process, Signal::STOP).unwrap();
        watch.begin();
        assert_eq!(child.wait().unwrap().signal(), Some(Signal::KILL.as_raw()));
    }
}
