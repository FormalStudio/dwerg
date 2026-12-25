//! How the compositor runs as a process, and how it starts others.

use std::{
    io,
    os::{fd::AsRawFd as _, unix::net::UnixStream},
    process::{Child, Command},
};

use rustix::{io::FdFlags, thread::disable_transparent_huge_pages};

use crate::shell_process::gpu;

/// Has the kernel give this process pages of 4 KB only. Where it gives huge ones to everybody, each of the renderer's
/// threads takes some of 2 MB, which is more than twice the memory all in all.
pub(crate) fn use_small_pages() -> io::Result<()> {
    Ok(disable_transparent_huge_pages(true)?)
}

/// Starts a program. Every program is started here, which the `clippy.toml` of each crate that is in the compositor's
/// process sees to.
#[allow(clippy::disallowed_methods, reason = "this is the one place")]
pub fn start(command: &mut Command) -> io::Result<Child> {
    as_the_system_has_it(|| command.spawn())
}

/// Starts a client with a connection of its own in `WAYLAND_SOCKET`, and gives the compositor's end of that. `display` is for
/// `WAYLAND_DISPLAY`: GPUI, which every one of them draws with, only looks for Wayland when it is there.
pub(crate) fn start_client(command: &mut Command, display: &str) -> io::Result<(Child, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    // std makes both ends close on exec. The client's has to survive it, and no other process is started before it is closed
    // here again.
    rustix::io::fcntl_setfd(&theirs, FdFlags::empty())?;
    command.env("WAYLAND_DISPLAY", display).env("WAYLAND_SOCKET", theirs.as_raw_fd().to_string());
    Ok((start(command.envs(gpu::environment()))?, ours))
}

/// Does something that starts a program, with the pages the system gives to everybody: a program inherits how its parent
/// has them when it is started. For [`start`], and for a library that starts one by itself, as Smithay does with Xwayland.
pub fn as_the_system_has_it<T>(start: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    disable_transparent_huge_pages(false)?;
    let started = start();
    use_small_pages()?;
    started
}
