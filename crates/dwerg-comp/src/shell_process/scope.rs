//! A scope of systemd's for a program, so that it is not counted as the compositor when memory runs out or a unit is
//! stopped. For the shell and for the commands of keys.

use std::{
    ffi::OsStr,
    io::{self, Read as _},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::Command,
};

/// Says whether a program runs in the scope that it was to get. `systemd-run` ends in its place when there is none to be
/// had, or waits for a manager that does not answer.
#[derive(Debug)]
pub(crate) struct Runs {
    from: UnixStream,
    yes: bool,
}

impl Runs {
    pub fn is_so(&mut self) -> bool {
        self.yes = self.yes || matches!(self.from.read(&mut [0]), Ok(1));
        self.yes
    }

    pub(super) fn stream(&self) -> io::Result<UnixStream> {
        self.from.try_clone()
    }
}

/// Puts a program in a scope of its own. `systemd-run` becomes the program itself, so number, socket and environment stay.
/// What it becomes first says one byte to the other end, since the code it ends with can be the program's as well. It ends
/// with the unit `part_of`, also when it hangs and does not see that the compositor has gone.
pub(crate) fn in_a_scope(
    program: &OsStr,
    slice: &str,
    description: &str,
    part_of: &str,
) -> io::Result<(Command, Runs)> {
    let (from, says) = UnixStream::pair()?;
    from.set_nonblocking(true)?;
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--scope", "--quiet", "--collect"]);
    command.args([format!("--slice={slice}"), format!("--description={description}")]);
    // What cleans up after the session comes after it.
    command.args([format!("--property=PartOf={part_of}"), "--property=After=dwerg-leader.service".into()]);
    command.args(["--", "sh", "-c", r#"echo >&0; exec "$0" "$@" </dev/null"#]).arg(program);
    command.stdin(OwnedFd::from(says));
    Ok((command, Runs { from, yes: false }))
}

/// Whether there is a systemd of this user, as its own programs find it.
pub(super) fn has_systemd() -> bool {
    let of = std::env::var_os("XDG_RUNTIME_DIR");
    of.is_some_and(|dir| Path::new(&dir).join("systemd/private").exists())
}
