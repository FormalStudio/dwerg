//! Starting the shell, and starting it again. Only the compositor can do that, since the shell gets one end of a socket
//! from it (`docs/ARCHITECTURE.md`, "When something crashes").

use std::{
    ffi::OsString,
    io::{self, Read as _},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Child, Command},
    time::Duration,
};

use dwerg_anim::Time;
use rustix::{
    io::FdFlags,
    process::{Pid, PidfdFlags, pidfd_open},
};
use smithay::reexports::calloop::{Interest, Mode, PostAction, generic::Generic};

use crate::{State, access::Kind, process, time::TimerId};

/// So many ends within this time, and it starts without its plugins.
const LIMIT: usize = 3;
const MINUTE: Duration = Duration::from_secs(60);
/// When even that does not help it is started again only so often.
const WAIT: Duration = Duration::from_secs(5);
/// One that is not connected by then never will be.
const COMES: Duration = Duration::from_secs(10);
/// The shell's last argument then.
const WITHOUT_PLUGINS: &str = "--no-plugins";
const WORDS: &str = "The desktop's panel stopped three times within a minute.\nIt runs without its plugins now.";

/// The shell's process, and what it takes to start another one.
#[derive(Debug, Default)]
pub struct ShellProcess {
    child: Option<Child>,
    /// Says whether it has run at all, when it is in a scope: `systemd-run` ends in its place when there is none to be had.
    ran: Option<UnixStream>,
    /// When it is ended for not having the desktop's own protocol yet.
    patience: Option<TimerId>,
    command: Vec<OsString>,
    display: String,
    /// When it ended, within the last minute.
    ends: Vec<Time>,
    /// It got no plugins the last time, and gets none any more.
    plain: bool,
    /// systemd did not give it a scope, and is not asked again.
    unscoped: bool,
}

impl ShellProcess {
    /// The number of the process, while there is one.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
}

/// Puts a program in a scope of its own, so that it is not counted as the compositor when memory runs out or a unit is
/// stopped. `systemd-run` becomes the program itself, so number, socket and environment stay. What it becomes first says
/// one byte to the other end of `says`, since the code it ends with can be the program's as well.
fn in_a_scope(program: &OsString, says: UnixStream) -> Command {
    let mut command = Command::new("systemd-run");
    let options = ["--user", "--scope", "--quiet", "--collect", "--slice=session.slice", "--description=Dwerg's shell"];
    command.args(options).args(["--", "sh", "-c", r#"echo >&0; exec "$0" "$@" </dev/null"#]).arg(program);
    command.stdin(OwnedFd::from(says));
    command
}

/// Whether there is a systemd of this user, as its own programs find it.
fn has_systemd() -> bool {
    let of = std::env::var_os("XDG_RUNTIME_DIR");
    of.is_some_and(|dir| Path::new(&dir).join("systemd/private").exists())
}

/// Has the kernel end this process before the compositor when memory runs out, also when that is protected.
fn may_be_killed(pid: u32) -> io::Result<()> {
    let own = std::fs::read_to_string("/proc/self/oom_score_adj")?;
    if own.trim().parse::<i32>().is_ok_and(|own| own < 0) {
        std::fs::write(format!("/proc/{pid}/oom_score_adj"), "0")?;
    }
    Ok(())
}

impl State {
    /// Starts the shell, and starts it again whenever it ends. `WAYLAND_DISPLAY` is for the apps it starts, and GPUI only
    /// looks for Wayland when it is there.
    pub(crate) fn start_shell(&mut self, command: &[OsString], display: &str) -> io::Result<()> {
        let shell = &mut self.shell_process;
        (shell.command, shell.display) = (command.to_vec(), display.into());
        self.spawn_shell()
    }

    /// With its own connection in `WAYLAND_SOCKET`.
    fn spawn_shell(&mut self) -> io::Result<()> {
        if !self.shell_process.unscoped && has_systemd() {
            match self.spawn_in(true) {
                Err(error) => tracing::warn!(%error, "the shell gets no scope of its own"),
                started => return started,
            }
            self.shell_process.unscoped = true;
        }
        self.spawn_in(false)
    }

    fn spawn_in(&mut self, scope: bool) -> io::Result<()> {
        let shell = &self.shell_process;
        let Some((program, arguments)) = shell.command.split_first() else { return Ok(()) };
        let (ran, mut command) = if scope {
            let (ran, says) = UnixStream::pair()?;
            ran.set_nonblocking(true)?;
            (Some(ran), in_a_scope(program, says))
        } else {
            (None, Command::new(program))
        };
        command.args(arguments).args(shell.plain.then_some(WITHOUT_PLUGINS));
        let (ours, theirs) = UnixStream::pair()?;
        // std makes both ends close on exec. The shell's end has to survive it, and no other process is started before
        // it is closed here again.
        rustix::io::fcntl_setfd(&theirs, FdFlags::empty())?;
        let socket = std::os::fd::AsRawFd::as_raw_fd(&theirs).to_string();
        command.env("WAYLAND_DISPLAY", &shell.display).env("WAYLAND_SOCKET", socket);
        let mut child = process::start(&mut command)?;
        // One that ends unheard would never be started again.
        if let Err(error) = self.watch_shell(child.id()) {
            child.kill()?;
            child.wait()?;
            return Err(error);
        }
        if let Err(error) = may_be_killed(child.id()) {
            tracing::warn!(%error, "the shell is as protected from the end of memory as the compositor");
        }
        let shell = &mut self.shell_process;
        (shell.child, shell.ran) = (Some(child), ran);
        self.insert_client(ours, Kind::Shell);
        let patience = self.at(self.now() + COMES, Self::shell_should_be_there);
        self.shell_process.patience = Some(patience);
        Ok(())
    }

    /// It has the desktop's own protocol, or has ended.
    pub(crate) fn stop_waiting_for_the_shell(&mut self) {
        if let Some(patience) = self.shell_process.patience.take() {
            self.cancel(patience);
        }
    }

    /// Ends one that hangs before anything of it is seen, which counts as any other end.
    fn shell_should_be_there(&mut self) {
        self.shell_process.patience = None;
        let Some(child) = &mut self.shell_process.child else { return };
        tracing::error!("the shell has not connected in {COMES:?}");
        if let Err(error) = child.kill() {
            tracing::error!(%error, "it cannot be ended");
        }
    }

    /// Hears of the end of the process, however it comes.
    fn watch_shell(&mut self, pid: u32) -> io::Result<()> {
        let Some(pid) = Pid::from_raw(pid as i32) else { return Ok(()) };
        let process = pidfd_open(pid, PidfdFlags::empty())?;
        let source = Generic::new(process, Interest::READ, Mode::Level);
        let watched = self.handle.insert_source(source, |_, _, state| {
            state.shell_ended();
            Ok(PostAction::Remove)
        });
        watched.map(drop).map_err(|error| io::Error::other(error.to_string()))
    }

    fn shell_ended(&mut self) {
        let status = self.shell_process.child.take().map(|mut child| child.wait());
        tracing::error!(?status, "the shell ended");
        self.stop_waiting_for_the_shell();
        let now = self.now();
        let shell = &mut self.shell_process;
        let by_itself = status.and_then(Result::ok).is_some_and(|status| status.code().is_some());
        let refused = |mut ran: UnixStream| !matches!(ran.read(&mut [0]), Ok(1));
        if shell.ran.take().is_some_and(refused) && by_itself {
            tracing::warn!("systemd gives the shell no scope of its own");
            shell.unscoped = true;
            self.at(now, State::start_shell_again);
            return;
        }
        shell.ends.retain(|end| now - *end < MINUTE);
        shell.ends.push(now);
        let often = shell.ends.len() >= LIMIT;
        let wait = if often && shell.plain { WAIT } else { Duration::ZERO };
        if often && !std::mem::replace(&mut shell.plain, true) {
            tracing::error!("that was the third time in a minute, so it runs without plugins now");
            self.say(WORDS);
        } else {
            shell.plain |= often;
        }
        // Not before the end of this turn, in which the last one's surfaces go.
        self.at(now + wait, State::start_shell_again);
    }

    fn start_shell_again(&mut self) {
        if let Err(error) = self.spawn_shell() {
            tracing::error!(%error, "the shell could not be started again");
            self.at(self.now() + WAIT, State::start_shell_again);
        }
    }
}
