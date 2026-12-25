//! Programs of the user's that have a key.

use std::{
    cell::RefCell,
    io,
    process::{Child, Command, ExitStatus, Stdio},
    rc::Rc,
};

use dwerg_settings::keys;

use crate::{
    State, process,
    shell_process::{COMES, in_a_scope, may_be_killed},
};

/// What a shell ends with when there is no such program.
const NOT_THERE: i32 = 127;

/// One that is started, and the right of its window to the focus.
struct Start {
    words: Vec<String>,
    token: String,
}

impl State {
    /// Runs one, with a token that lets its window have the focus.
    pub(super) fn run_command(&mut self, command: &keys::Command) {
        #[cfg(feature = "test-control")]
        self.input.done.push(format!("command {}", command.words()[0]));
        let token = self.token_of_a_key();
        self.start_command(Start { words: command.words().to_vec(), token });
    }

    fn start_command(&mut self, start: Start) {
        let Some(program) = start.words.first().cloned() else { return };
        let scope = self.shell_process.may_have_scope();
        match self.spawn_command(start, scope) {
            Ok(()) => {}
            Err((error, start)) if scope => {
                self.shell_process.has_no_scopes(&error);
                self.start_command(start);
            }
            Err((error, _)) if error.kind() == io::ErrorKind::NotFound => self.program_missing(program),
            Err((error, _)) => tracing::warn!(%error, program, "the command of a key could not be started"),
        }
    }

    /// In a unit of its own, or it would end with the desktop's and count as a part of it.
    fn spawn_command(&mut self, start: Start, scope: bool) -> Result<(), (io::Error, Start)> {
        let spawned = (|| {
            let (mut command, runs) = if scope {
                let (command, runs) =
                    in_a_scope(start.words[0].as_ref(), "app.slice", "Started by a key", "graphical-session.target")?;
                (command, Some(runs))
            } else {
                let mut command = Command::new(&start.words[0]);
                command.stdin(Stdio::null());
                (command, None)
            };
            command.args(&start.words[1..]);
            command.env("WAYLAND_DISPLAY", self.shell_process.display()).env("XDG_ACTIVATION_TOKEN", &start.token);
            self.x11.give_display(&mut command);
            Ok((process::start(&mut command)?, runs))
        })();
        let (child, runs) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => return Err((error, start)),
        };
        let pid = child.id();
        if let Err(error) = may_be_killed(pid) {
            tracing::debug!(%error, "a command is as protected from the end of memory as the compositor");
        }
        let child = Rc::new(RefCell::new((child, runs)));
        let ended = child.clone();
        let watched = self.when_ended(pid, move |state| {
            let (child, runs) = &mut *ended.borrow_mut();
            let status = child.wait();
            if runs.as_mut().is_some_and(|runs| !runs.is_so()) {
                state.shell_process.has_no_scopes(&"it ended before the program ran");
                return state.start_command(start);
            }
            match status {
                Ok(status) => state.command_ended(&start.words[0], status),
                Err(error) => tracing::warn!(%error, "nobody knows how the command of a key ended"),
            }
        });
        if let Err(error) = watched {
            // Nobody would hear of its end, and it would stay in the list of processes for ever.
            tracing::error!(%error, "the command of a key cannot be watched, so it is ended");
            end(&mut child.borrow_mut().0);
            return Ok(());
        }
        if scope {
            self.after(COMES, move |_| {
                let (child, runs) = &mut *child.borrow_mut();
                if runs.as_mut().is_some_and(|runs| !runs.is_so())
                    && let Err(error) = child.kill()
                {
                    tracing::error!(%error, "a systemd-run that hangs cannot be ended");
                }
            });
        }
        Ok(())
    }

    fn command_ended(&mut self, program: &str, status: ExitStatus) {
        match status.code() {
            Some(NOT_THERE) => self.program_missing(program.to_owned()),
            _ if status.success() => {}
            _ => tracing::warn!(%status, program, "the command of a key failed"),
        }
    }

    /// Says so, once for each of them.
    fn program_missing(&mut self, program: String) {
        if !self.input.missing.contains(&program) {
            tracing::error!(program, "a key has a command whose program is not there");
            self.input.missing.insert(program);
        }
    }
}

fn end(child: &mut Child) {
    if let Err(error) = child.kill().and_then(|()| child.wait()) {
        tracing::error!(%error, "it cannot be ended");
    }
}
