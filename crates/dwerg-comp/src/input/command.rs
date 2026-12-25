//! Programs of the user's that have a key.

use std::{io, process::Command};

use dwerg_settings::keys::KeyCommand;

use crate::{State, process, shell_process::may_be_killed};

impl State {
    /// Runs one, with a token that lets its window have the focus.
    pub(super) fn run_command(&mut self, command: &KeyCommand) {
        #[cfg(feature = "test-control")]
        self.input.done.push(format!("command {}", command.name));
        if let Err(error) = self.start_command(&command.command) {
            tracing::warn!(%error, command = command.command, "the command of a key could not be started");
        }
    }

    fn start_command(&mut self, text: &str) -> io::Result<()> {
        // In a unit of its own, or it would end with the desktop's and count as a part of it.
        let mut command = if self.shell_process.may_have_scope() {
            let mut command = Command::new("systemd-run");
            command.args(["--user", "--scope", "--quiet", "--collect", "--slice=app.slice", "--", "sh"]);
            command
        } else {
            Command::new("sh")
        };
        command.args(["-c", text]).stdin(std::process::Stdio::null());
        command.env("WAYLAND_DISPLAY", self.shell_process.display()).env("XDG_ACTIVATION_TOKEN", self.token_of_a_key());
        let mut child = process::start(&mut command)?;
        if let Err(error) = may_be_killed(child.id()) {
            tracing::debug!(%error, "a command is as protected from the end of memory as the compositor");
        }
        self.when_ended(child.id(), move |_| {
            if let Err(error) = child.wait() {
                tracing::warn!(%error, "nobody knows how the command of a key ended");
            }
        })
    }
}
