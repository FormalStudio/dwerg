//! The process that shows the lock and can end it. The session stays locked however it ends, and another one is started for
//! as long as that takes.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::{
        fd::{AsRawFd as _, OwnedFd},
        unix::{ffi::OsStrExt as _, process::CommandExt as _},
    },
    process::{Child, Command},
    time::Duration,
};

use dwerg_anim::Time;
use rustix::{
    fs::{Mode as FileMode, OFlags, open},
    io::Errno,
    process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};
use smithay::reexports::calloop::{Interest, Mode, PostAction, generic::Generic};

use crate::{Error, State, access::Kind, process, shell_process::may_be_killed, time::TimerId};

/// After so many ends within this time it is started only so often. Any program of the user can end it, and may not keep
/// the machine busy or the user out by that.
const LIMIT: usize = 3;
const MINUTE: Duration = Duration::from_secs(60);
const WAIT: Duration = Duration::from_secs(1);
/// To start a process takes the time of a frame or more, so black is on the displays first. One that shows none by then does
/// not hold it up.
const BLACK: Duration = Duration::from_millis(100);
/// One that has nothing on a display by then never will. This and the next are twice as long after each time that they were too short,
/// or a machine that is out of memory would end every one before it can show itself.
const COMES: Duration = Duration::from_secs(10);
/// How long it can take to answer, once somebody uses it.
const ANSWERS: Duration = Duration::from_secs(5);
const DOUBLED: u32 = 5;
/// So many wrong tries are free. The next one has the user wait, and each after it for twice as long up to the most. A module
/// that counts them by itself cannot always do so here, where it runs as the user.
const FREE: u32 = 3;
const FIRST: Duration = Duration::from_secs(5);
const MOST: Duration = MINUTE;
/// Who was let in by a finger, or whose dialog went by itself, may still be writing a password, and the rest of it is for no
/// app. It is over once no key came for so long, and in any case after the second.
const TYPES: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(2)];
/// How long it can take to end by itself after the lock.
const LEAVES: Duration = Duration::from_secs(2);
const WORDS: &str =
    "The lock screen stopped three times within a minute.\nIt is started again. Your session is still there.";

/// One that runs.
struct Running {
    pid: u32,
    process: OwnedFd,
}

/// The lock's process, and what it takes to start another one.
#[derive(Default)]
pub(super) struct LockProcess {
    command: Vec<OsString>,
    /// The program, from when the session began. An update puts another one in its place, which may not know this compositor.
    file: Option<OwnedFd>,
    display: String,
    running: Option<Running>,
    /// When it is ended for showing nothing, not answering, or staying after the lock.
    patience: Option<TimerId>,
    /// When the next one is started.
    next: Option<TimerId>,
    /// It was asked whether it still answers.
    asked: bool,
    /// How often one was ended in this lock for being too slow.
    slow: u32,
    /// It has been on every display.
    was_there: bool,
    /// When it ended, within the last minute, and at the login screen since it was last there.
    ends: Vec<Time>,
    /// Until when the try takes that is under way.
    tries: Option<Time>,
    /// Until when a key is still for the lock, now and at the most.
    types: Option<[Time; 2]>,
    /// How many were wrong since the lock began, in all of its processes.
    wrong: u32,
    /// Until when no other may begin. The end of a process is no way around it.
    rests: Option<Time>,
}

impl LockProcess {
    pub fn is_known(&self) -> bool {
        !self.command.is_empty()
    }
}

impl State {
    /// The program that shows the lock, with its arguments.
    pub(crate) fn set_lock_program(&mut self, command: Vec<OsString>) {
        self.lock.process.file = command.first().and_then(|program| {
            let file = open_program(program);
            file.inspect_err(|error| tracing::error!(%error, ?program, "the lock's program is not there")).ok()
        });
        self.lock.process.command = command;
    }

    /// What it finds in `WAYLAND_DISPLAY`.
    pub(crate) fn set_lock_display(&mut self, display: &str) {
        self.lock.process.display = display.into();
    }

    /// The number of the lock's process, while there is one.
    pub fn lock_pid(&self) -> Option<u32> {
        self.lock.process.running.as_ref().map(|running| running.pid)
    }

    /// Starts it, in place of one from the last lock that has not gone yet.
    pub(super) fn start_lock(&mut self) {
        self.end_lock_process();
        if let Err(error) = self.spawn_lock() {
            tracing::error!(%error, "the lock's program could not be started");
            if self.is_login_screen() {
                return self.fails(Error::NoGreeter);
            }
            self.start_lock_later(WAIT);
        }
    }

    /// Starts it as soon as black is seen, in [`start_waiting_lock`](Self::start_waiting_lock).
    pub(super) fn start_lock_after_black(&mut self) {
        self.end_lock_process();
        self.start_lock_later(BLACK);
        if self.shows_lock() {
            self.start_waiting_lock();
        }
    }

    /// Starts the one that was to be started later.
    pub(super) fn start_waiting_lock(&mut self) {
        if let Some(next) = self.lock.process.next.take() {
            self.cancel(next);
            self.start_lock();
        }
    }

    fn start_lock_later(&mut self, wait: Duration) {
        let next = self.after(wait, |state| {
            state.lock.process.next = None;
            if state.is_locked() {
                state.start_lock();
            }
        });
        if let Some(before) = self.lock.process.next.replace(next) {
            self.cancel(before);
        }
    }

    /// With its own connection, which is all that makes it the lock.
    pub(super) fn spawn_lock(&mut self) -> io::Result<()> {
        let lock = &self.lock.process;
        let Some((program, arguments)) = lock.command.split_first() else { return Ok(()) };
        let mut command = match &lock.file {
            Some(file) => Command::new(format!("/proc/self/fd/{}", file.as_raw_fd())),
            None => Command::new(program),
        };
        command.arg0(program);
        if self.is_ending() || self.brings_clock() {
            command.env("DWERG_LOCK_PICTURE", if self.is_ending() { "logout" } else { "1" });
            // A question about colors would start the portals, which begin after the desktop and end before it.
            command.env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
        } else {
            command.env_remove("DWERG_LOCK_PICTURE");
        }
        let wait = self.lock_rests();
        command.env("DWERG_LOCK_WAIT", wait.as_millis().to_string());
        let (mut child, ours) = process::start_client(command.args(arguments), &lock.display)?;
        let pid = child.id();
        let process = match watched(&child) {
            Ok(process) => process,
            Err(error) => {
                child.kill()?;
                child.wait()?;
                return Err(error);
            }
        };
        let running = Running { pid, process: process.try_clone()? };
        let source = Generic::new(process, Interest::READ, Mode::Level);
        let watched = self.handle.insert_source(source, move |_, _, state| {
            let status = child.wait();
            state.lock_process_ended(pid, &status);
            Ok(PostAction::Remove)
        });
        if let Err(error) = watched {
            pidfd_send_signal(&running.process, Signal::KILL)?;
            return Err(io::Error::other(error.to_string()));
        }
        if let Err(error) = may_be_killed(pid) {
            tracing::warn!(%error, "the lock is as protected from the end of memory as the compositor");
        }
        self.lock.process.running = Some(running);
        self.lock.process.was_there = false;
        self.insert_client(ours, Kind::Lock);
        self.watch_lock();
        Ok(())
    }

    /// Somebody tries to get in, and no other try begins for so long. With no time the try is over.
    pub(super) fn lock_tries(&mut self, time: Duration, named: bool) {
        // A wrong number must not keep the user out. PAM counts in microseconds and can name no more than an hour or so.
        let most = if named { Duration::from_micros(u32::MAX.into()) } else { MINUTE };
        self.lock.process.tries = (!time.is_zero()).then(|| self.now() + time.min(most));
    }

    /// One was wrong. Gives how long the next one has to wait.
    pub(super) fn lock_refused(&mut self) -> Duration {
        let now = self.now();
        let lock = &mut self.lock.process;
        lock.wrong = lock.wrong.saturating_add(1);
        lock.rests = lock.rests.max(Some(now + wait_after(lock.wrong)));
        self.lock_rests()
    }

    fn lock_rests(&self) -> Duration {
        self.lock.process.rests.map_or(Duration::ZERO, |until| until.max(self.now()) - self.now())
    }

    /// Its connection ends. How a try went that was under way is not known, so it was wrong.
    pub(super) fn lock_leaves_try(&mut self) {
        if let Some(until) = self.lock.process.tries.take() {
            self.lock.process.rests = self.lock.process.rests.max(Some(until));
            self.lock_refused();
        }
    }

    /// The session is there again. Without a try under way it was a finger that did it.
    pub(super) fn still_types(&mut self) {
        if self.lock.process.tries.is_none() {
            self.comes_back();
            self.still_writes();
        }
    }

    /// What has the keyboard goes while the user may be writing a password in it.
    pub(crate) fn still_writes(&mut self) {
        self.lock.process.types = Some(TYPES.map(|time| self.now() + time));
    }

    /// Whether a key that goes down now was meant for the lock or the dialog that has just gone.
    pub(crate) fn is_for_what_went(&mut self) -> bool {
        let now = self.now();
        let still = self.lock.process.types.filter(|until| now < until[0] && !self.is_locked());
        self.lock.process.types = still.map(|[_, most]| [most.min(now + TYPES[0]), most]);
        still.is_some()
    }

    fn longer(&self, time: Duration) -> Duration {
        time * 2u32.pow(self.lock.process.slow.min(DOUBLED))
    }

    /// Ends it when nothing calls that off in time.
    fn wait_for_lock(&mut self, time: Duration, why: &'static str) {
        let patience = self.after(time, move |state| {
            state.lock.process.patience = None;
            state.lock.process.slow += 1;
            tracing::error!(why, "the lock's process is ended");
            // What follows is as after any other end.
            state.kill_lock();
        });
        self.be_patient(Some(patience));
    }

    fn be_patient(&mut self, patience: Option<TimerId>) {
        if let Some(before) = std::mem::replace(&mut self.lock.process.patience, patience) {
            self.cancel(before);
        }
    }

    /// A display or a surface of the lock came or went. Whatever keeps the process from showing itself on all of them, the
    /// next one may do better.
    pub(crate) fn watch_lock(&mut self) {
        if !self.is_locked() || self.lock.process.running.is_none() {
            return;
        }
        // Without a display there is nothing that it could answer with.
        self.lock.process.asked &= !self.outputs.ids().is_empty();
        if self.lock.process.asked {
            return;
        }
        if self.lock_is_whole() {
            self.lock.process.was_there = true;
            self.be_patient(None);
        } else if self.lock.process.patience.is_none() {
            self.wait_for_lock(self.longer(COMES), "a display has nothing of it");
        }
    }

    /// Somebody presses something at the lock. One that hangs would keep them out, so it has to answer, but it is never
    /// asked at rest.
    pub(crate) fn lock_used(&mut self) {
        if self.lock.process.running.is_some() && self.lock.process.patience.is_none() && self.ask_lock() {
            self.lock.process.asked = true;
            self.wait_for_lock(self.longer(ANSWERS), "it does not answer");
        }
    }

    /// It answered what it was asked.
    pub(crate) fn lock_answered(&mut self) {
        if std::mem::take(&mut self.lock.process.asked) {
            self.be_patient(None);
            self.watch_lock();
        }
    }

    /// The user is in again, and the process has nothing more to do.
    pub(super) fn lock_ends(&mut self) {
        self.lock.process.ends.clear();
        self.lock.process.tries = None;
        self.lock.process.wrong = 0;
        self.lock.process.rests = None;
        self.lock.process.slow = 0;
        self.lock.process.asked = false;
        if let Some(next) = self.lock.process.next.take() {
            self.cancel(next);
        }
        if self.lock.process.running.is_some() {
            self.wait_for_lock(LEAVES, "the session is not locked any more");
        }
    }

    fn kill_lock(&self) {
        if let Some(running) = &self.lock.process.running
            && let Err(error) = pidfd_send_signal(&running.process, Signal::KILL)
            && error != Errno::SRCH
        {
            tracing::error!(%error, "it cannot be ended");
        }
    }

    /// Ends the process and forgets it. Its end is heard of all the same, and means nothing then.
    pub(super) fn end_lock_process(&mut self) {
        self.kill_lock();
        self.lock.process.running = None;
        self.lock.process.asked = false;
        self.be_patient(None);
        self.drop_lock_client();
    }

    fn lock_process_ended(&mut self, pid: u32, status: &io::Result<std::process::ExitStatus>) {
        if self.lock_pid() != Some(pid) {
            return;
        }
        self.end_lock_process();
        if self.brings_clock() {
            tracing::warn!(?status, "the clock of the login screen goes at once");
            self.give_up_clock();
        }
        if !self.is_locked() {
            return;
        }
        tracing::error!(?status, "the lock's process ended, and the session stays locked");
        let (now, is_login_screen) = (self.now(), self.is_login_screen());
        let LockProcess { ends, was_there, .. } = &mut self.lock.process;
        // The patience with one that shows nothing grows past the minute, and at the login screen nobody has seen any then.
        if *was_there || !is_login_screen {
            ends.retain(|end| now - *end < MINUTE);
        }
        ends.push(now);
        let count = ends.len();
        if count >= LIMIT && is_login_screen {
            return self.fails(Error::NoGreeter);
        }
        if count == LIMIT {
            self.say(WORDS);
        }
        self.start_lock_later(if count >= LIMIT { WAIT } else { Duration::ZERO });
    }
}

/// How long the next try has to wait after so many wrong ones. Never for good: only the user is kept out by that.
fn wait_after(wrong: u32) -> Duration {
    let Some(more) = wrong.checked_sub(FREE + 1) else { return Duration::ZERO };
    FIRST.saturating_mul(2u32.saturating_pow(more)).min(MOST)
}

/// Opens a program where `Command` would find it.
fn open_program(name: &OsStr) -> io::Result<OwnedFd> {
    let paths = std::env::var_os("PATH").filter(|_| !name.as_bytes().contains(&b'/')).unwrap_or_default();
    let found = std::env::split_paths(&paths).map(|folder| folder.join(name)).find(|path| path.is_file());
    let path = found.unwrap_or_else(|| name.into());
    Ok(open(path, OFlags::PATH | OFlags::CLOEXEC, FileMode::empty())?)
}

fn watched(child: &Child) -> io::Result<OwnedFd> {
    let pid = Pid::from_raw(child.id() as i32).ok_or(io::ErrorKind::NotFound)?;
    Ok(pidfd_open(pid, PidfdFlags::empty())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_are_free_and_nobody_waits_for_longer_than_a_minute() {
        let waits: Vec<_> =
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 40, u32::MAX].map(|wrong| wait_after(wrong).as_secs()).into();
        assert_eq!(waits, [0, 0, 0, 0, 5, 10, 20, 40, 60, 60, 60, 60]);
    }
}
