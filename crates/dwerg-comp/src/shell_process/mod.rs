//! Starting the shell, and starting it again. Only the compositor can do that, since the shell gets one end of a socket
//! from it (`docs/ARCHITECTURE.md`, "When something crashes").

use std::{
    ffi::OsString,
    os::unix::net::UnixStream,
    process::{Child, Command},
};

use rustix::io::FdFlags;

use crate::{State, access::Kind, process};

/// The shell's process. WP 1F adds the restarts, the limit of three and the scope; until then it is started once.
#[derive(Debug, Default)]
pub struct ShellProcess {
    child: Option<Child>,
}

impl ShellProcess {
    /// The number of the process, while there is one.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
}

impl State {
    /// Starts the shell with its own connection in `WAYLAND_SOCKET`. `WAYLAND_DISPLAY` is for the apps it starts, and GPUI
    /// only looks for Wayland when it is there.
    pub(crate) fn start_shell(&mut self, command: &[OsString], display: &str) -> std::io::Result<()> {
        let Some((program, arguments)) = command.split_first() else { return Ok(()) };
        let (ours, theirs) = UnixStream::pair()?;
        // std makes both ends close on exec. The shell's end has to survive it, and no other process is started before
        // it is closed here again.
        rustix::io::fcntl_setfd(&theirs, FdFlags::empty())?;
        let socket = std::os::fd::AsRawFd::as_raw_fd(&theirs).to_string();
        let mut command = Command::new(program);
        command.args(arguments).env("WAYLAND_DISPLAY", display).env("WAYLAND_SOCKET", socket);
        let child = process::start(&mut command)?;
        self.shell_process.child = Some(child);
        self.insert_client(ours, Kind::Shell);
        Ok(())
    }
}
