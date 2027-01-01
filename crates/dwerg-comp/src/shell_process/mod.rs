//! Starting the shell, and starting it again. Only the compositor can do that, since the shell gets one end of a socket
//! from it (`docs/ARCHITECTURE.md`, "When something crashes").

pub(crate) mod gpu;
pub(crate) mod hang;
mod scope;

use std::{
    ffi::OsString,
    fmt, io,
    process::{Child, Command},
    time::Duration,
};

use dwerg_anim::Time;
use rustix::process::{Pid, PidfdFlags, Signal, kill_process, pidfd_open};
use smithay::reexports::calloop::{
    Interest, Mode, PostAction,
    generic::Generic,
    timer::{TimeoutAction, Timer},
};

pub(crate) use self::scope::in_a_scope;
use self::scope::{Runs, has_systemd};
use crate::{State, access::Kind, process, time::TimerId};

/// So many ends within this time, and it starts without its plugins.
const LIMIT: usize = 3;
const MINUTE: Duration = Duration::from_secs(60);
/// When even that does not help it is started again only so often.
const WAIT: Duration = Duration::from_secs(5);
/// One that is not connected by then never will be.
pub(crate) const COMES: Duration = Duration::from_secs(10);
const LEAVES: Duration = Duration::from_millis(250);
/// The shell's last argument then.
const WITHOUT_PLUGINS: &str = "--no-plugins";
const WORDS: &str = "The desktop's panel stopped three times within a minute.\nIt runs without its plugins now.";

/// The shell's process, and what it takes to start another one.
#[derive(Debug, Default)]
pub struct ShellProcess {
    child: Option<Child>,
    stopping: bool,
    /// Until it runs, when it is to be in a scope.
    ran: Option<Runs>,
    /// When it is ended for not having the desktop's own protocol yet, or a scope.
    patience: Option<TimerId>,
    command: Vec<OsString>,
    display: String,
    /// When it ended, within the last minute.
    ends: Vec<Time>,
    /// It got no plugins the last time, and gets none any more.
    plain: bool,
    /// systemd did not give it a scope, and is not asked again.
    unscoped: bool,
    hang: hang::Hang,
}

impl ShellProcess {
    /// The number of the process, while there is one.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// Whether the compositor was started without one.
    pub(crate) fn is_none(&self) -> bool {
        self.command.is_empty()
    }

    /// The compositor's own Wayland socket.
    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// Whether a program can be put in a scope, as far as is known.
    pub(crate) fn may_have_scope(&self) -> bool {
        !self.unscoped && has_systemd()
    }

    /// It was asked for one in vain, and is not asked again.
    pub(crate) fn has_no_scopes(&mut self, why: &dyn fmt::Display) {
        if !std::mem::replace(&mut self.unscoped, true) {
            tracing::warn!(%why, "systemd gives a program no scope of its own");
        }
    }
}

/// Has the kernel end this process before the compositor when memory runs out, as far behind it as systemd puts the apps.
pub(crate) fn may_be_killed(pid: u32) -> io::Result<()> {
    let own = std::fs::read_to_string("/proc/self/oom_score_adj")?;
    let own: i32 = own.trim().parse().map_err(io::Error::other)?;
    std::fs::write(format!("/proc/{pid}/oom_score_adj"), (own + 100).clamp(0, 1000).to_string())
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
        if self.shell_process.may_have_scope() {
            match self.spawn_in(true) {
                Err(error) => self.shell_process.has_no_scopes(&error),
                started => return started,
            }
        }
        self.spawn_in(false)
    }

    fn spawn_in(&mut self, scope: bool) -> io::Result<()> {
        let shell = &self.shell_process;
        let Some((program, arguments)) = shell.command.split_first() else { return Ok(()) };
        let (ran, mut command) = if scope {
            let (command, ran) = in_a_scope(program, "session.slice", "Dwerg's shell", "dwerg.service")?;
            self.watch_scope(&ran)?;
            (Some(ran), command)
        } else {
            (None, Command::new(program))
        };
        command.args(arguments).args(shell.plain.then_some(WITHOUT_PLUGINS));
        let is_dwerg = |desktops: String| desktops.split(':').any(|desktop| desktop == "Dwerg");
        if !self.ready.is_session() && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(is_dwerg) {
            // One in a window of the session is not the user's desktop, whose settings its shell would change.
            command.env_remove("XDG_CURRENT_DESKTOP");
        }
        self.x11.name_display(&mut command);
        let (mut child, ours) = process::start_client(&mut command, &shell.display)?;
        // One that ends unheard would never be started again.
        if let Err(error) = self.when_ended(child.id(), Self::shell_ended) {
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
        self.wait_for_the_shell();
        Ok(())
    }

    /// Hears that the shell runs in its scope, or that it never will.
    fn watch_scope(&self, ran: &Runs) -> io::Result<()> {
        let source = Generic::new(ran.stream()?, Interest::READ, Mode::Level);
        let watched = self.handle.insert_source(source, |_, _, state| {
            state.scope_answers();
            Ok(PostAction::Remove)
        });
        watched.map(drop).map_err(|error| io::Error::other(error.to_string()))
    }

    /// Whether the shell runs just now for the first time. Its own time begins with that, however long systemd took.
    fn scope_answers(&mut self) -> bool {
        let runs = self.shell_process.ran.as_mut().is_some_and(Runs::is_so);
        if runs {
            self.shell_process.ran = None;
            self.wait_for_the_shell();
        }
        runs
    }

    fn wait_for_the_shell(&mut self) {
        let patience = self.at(self.now() + COMES, Self::shell_should_be_there);
        if let Some(before) = self.shell_process.patience.replace(patience) {
            self.cancel(before);
        }
    }

    /// It has the desktop's own protocol, or has ended.
    pub(crate) fn stop_waiting_for_the_shell(&mut self) {
        // One that has the protocol runs, also when that is heard of first.
        self.shell_process.ran = None;
        if let Some(patience) = self.shell_process.patience.take() {
            self.cancel(patience);
        }
    }

    /// Ends one that hangs before anything of it is seen, which counts as any other end once it runs.
    fn shell_should_be_there(&mut self) {
        self.shell_process.patience = None;
        if self.scope_answers() {
            return;
        }
        let Some(child) = &mut self.shell_process.child else { return };
        tracing::error!("the shell has not connected in {COMES:?}");
        if let Err(error) = child.kill() {
            tracing::error!(%error, "it cannot be ended");
        }
    }

    /// Does something at the end of a process, however that comes.
    pub(crate) fn when_ended(&self, pid: u32, then: impl FnOnce(&mut Self) + 'static) -> io::Result<()> {
        let Some(pid) = Pid::from_raw(pid as i32) else { return Ok(()) };
        let process = pidfd_open(pid, PidfdFlags::empty())?;
        let source = Generic::new(process, Interest::READ, Mode::Level);
        let mut then = Some(then);
        let watched = self.handle.insert_source(source, move |_, _, state| {
            if let Some(then) = then.take() {
                then(state);
            }
            Ok(PostAction::Remove)
        });
        watched.map(drop).map_err(|error| io::Error::other(error.to_string()))
    }

    // A renderer can still be presenting a frame. Keep serving Wayland until the shell has left.
    pub(crate) fn end_shell(&mut self) {
        if std::mem::replace(&mut self.shell_process.stopping, true) {
            return;
        }
        let Some(child) = &self.shell_process.child else { return self.finish_after_shell() };
        if let Err(error) = kill_process(Pid::from_child(child), Signal::TERM) {
            tracing::debug!(%error, "the shell may have left already");
        }
        self.stop_waiting_for_the_shell();
        // Like the shell's ping, this has a deadline even while the frame clock stands still.
        let timer = Timer::from_duration(LEAVES);
        if let Err(error) = self.handle.insert_source(timer, |_, _, state| {
            state.shell_stayed();
            TimeoutAction::Drop
        }) {
            tracing::warn!(%error, "cannot wait for the shell to leave");
            self.shell_stayed();
        }
    }

    fn shell_stayed(&mut self) {
        if let Some(mut child) = self.shell_process.child.take() {
            tracing::warn!("the shell did not leave in {LEAVES:?}");
            if let Err(error) = child.kill() {
                tracing::error!(%error, "it cannot be ended");
            }
            self.finish_after_shell();
        }
    }

    fn shell_ended(&mut self) {
        let Some(mut child) = self.shell_process.child.take() else { return };
        let status = child.wait();
        if self.shell_process.stopping {
            return self.finish_after_shell();
        }
        self.shell_is_gone();
        if self.is_ending() {
            tracing::info!(?status, "the shell ended with the session");
            self.stop_waiting_for_the_shell();
            self.no_shell_draws();
            return;
        }
        tracing::error!(?status, "the shell ended");
        self.scope_answers();
        let never_ran = self.shell_process.ran.is_some();
        let too_late = self.shell_process.patience.is_none();
        self.stop_waiting_for_the_shell();
        let now = self.now();
        let shell = &mut self.shell_process;
        let by_itself = status.is_ok_and(|status| status.code().is_some());
        if never_ran && (by_itself || too_late) {
            shell.has_no_scopes(&"it ended before the shell ran");
            self.at(now, State::start_shell_again);
            return;
        }
        self.no_shell_draws();
        let shell = &mut self.shell_process;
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

    /// Not while the session ends, which would leave a scope behind that never ran. When that is refused, this is asked for once
    /// more, and the time that was set before then comes to nothing.
    pub(crate) fn start_shell_again(&mut self) {
        if self.is_ending() || self.shell_process.child.is_some() {
            return;
        }
        if let Err(error) = self.spawn_shell() {
            tracing::error!(%error, "the shell could not be started again");
            self.at(self.now() + WAIT, State::start_shell_again);
        }
    }
}
