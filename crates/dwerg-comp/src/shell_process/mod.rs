//! Starting the shell, and starting it again. Only the compositor can do that, since the shell gets one end of a socket
//! from it (`docs/ARCHITECTURE.md`, "When something crashes").

use std::{
    ffi::OsString,
    io,
    os::unix::net::UnixStream,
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

use crate::{State, access::Kind, process};

/// So many ends within this time, and it starts without its plugins.
const LIMIT: usize = 3;
const MINUTE: Duration = Duration::from_secs(60);
/// When even that does not help it is started again only so often.
const WAIT: Duration = Duration::from_secs(5);
/// `systemd-run` has long failed or become the shell by then.
const REFUSAL: Duration = Duration::from_secs(1);
/// The shell's last argument then.
const WITHOUT_PLUGINS: &str = "--no-plugins";
const WORDS: &str = "The desktop's panel stopped three times within a minute.\nIt runs without its plugins now.";

/// The shell's process, and what it takes to start another one.
#[derive(Debug, Default)]
pub struct ShellProcess {
    child: Option<Child>,
    command: Vec<OsString>,
    display: String,
    begun: Time,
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
/// stopped. `systemd-run` becomes the program itself, so number, socket and environment stay.
fn in_a_scope(program: &OsString) -> Command {
    let mut command = Command::new("systemd-run");
    let options = ["--user", "--scope", "--quiet", "--collect", "--slice=session.slice", "--description=Dwerg's shell"];
    command.args(options).arg("--").arg(program);
    command
}

/// Whether there is a systemd of this user, as its own programs find it.
fn has_systemd() -> bool {
    let of = std::env::var_os("XDG_RUNTIME_DIR");
    of.is_some_and(|dir| Path::new(&dir).join("systemd/private").exists())
}

/// Whether it was `systemd-run` that ended, since there is no scope to be had. A shell that fails may end with the same code,
/// but later.
fn is_refusal(code: Option<i32>, after: Duration) -> bool {
    code == Some(1) && after < REFUSAL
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
        let shell = &self.shell_process;
        let scoped = !shell.unscoped && has_systemd();
        let Some((program, arguments)) = shell.command.split_first() else { return Ok(()) };
        let mut command = if scoped { in_a_scope(program) } else { Command::new(program) };
        command.args(arguments).args(shell.plain.then_some(WITHOUT_PLUGINS));
        let (ours, theirs) = UnixStream::pair()?;
        // std makes both ends close on exec. The shell's end has to survive it, and no other process is started before
        // it is closed here again.
        rustix::io::fcntl_setfd(&theirs, FdFlags::empty())?;
        let socket = std::os::fd::AsRawFd::as_raw_fd(&theirs).to_string();
        command.env("WAYLAND_DISPLAY", &shell.display).env("WAYLAND_SOCKET", socket);
        let mut child = match process::start(&mut command) {
            Err(error) if scoped => {
                tracing::warn!(%error, "the shell gets no scope of its own");
                self.shell_process.unscoped = true;
                return self.spawn_shell();
            }
            started => started?,
        };
        // One that ends unheard would never be started again.
        if let Err(error) = self.watch_shell(child.id()) {
            child.kill()?;
            child.wait()?;
            return Err(error);
        }
        if let Err(error) = may_be_killed(child.id()) {
            tracing::warn!(%error, "the shell is as protected from the end of memory as the compositor");
        }
        self.shell_process.begun = self.now();
        self.shell_process.child = Some(child);
        self.insert_client(ours, Kind::Shell);
        Ok(())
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
        let now = self.now();
        let shell = &mut self.shell_process;
        let code = status.and_then(Result::ok).and_then(|status| status.code());
        if !shell.unscoped && has_systemd() && is_refusal(code, now - shell.begun) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_that_fails_after_a_while_was_not_refused_a_scope() {
        let soon = Duration::from_millis(50);
        assert!(is_refusal(Some(1), soon));
        assert!(!is_refusal(Some(1), Duration::from_secs(3600)));
        assert!(!is_refusal(Some(2), soon) && !is_refusal(None, soon));
    }
}
