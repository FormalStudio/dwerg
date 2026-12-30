//! Who may say how the session ends. Every program of the user can call the portal, and one that says that the session ends
//! has every app that follows it save, close or hold the end up.

use std::{
    io,
    os::{fd::AsFd, unix::net::UnixStream},
};

use async_io::Async;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    net::sockopt::socket_peercred,
};
use zbus::{Connection, fdo, message::Header, names::UniqueName};

use crate::session;

/// A part of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// Asks the user whether the session ends.
    Shell,
    /// Ends it.
    Compositor,
}

impl Role {
    /// The name that this part has on the bus for as long as it runs.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shell => "org.dwerg.Shell",
            // Apps hold the end up in its list, so whoever has this name is who ends the session.
            Self::Compositor => "org.gnome.SessionManager",
        }
    }
}

/// Lets one of these parts through, and says which it is.
///
/// The bus gives a name to whoever asks first, so the owner of a name is the real one only when its process is as well: the
/// compositor's is the one that listens on our Wayland socket, and the shell's is a child of that. A stranger that has the
/// name before the real one, or while nobody has it, is refused. The real one is refused too for as long as that lasts: the
/// apps are not told of the end then, and the session ends all the same.
pub(crate) async fn only(bus: &Connection, header: &Header<'_>, roles: &[Role]) -> fdo::Result<Role> {
    let refused = || fdo::Error::AccessDenied("only the desktop says how the session ends".into());
    let sender = header.sender().ok_or_else(refused)?;
    for &role in roles {
        if dwerg_calls::owner(bus, role.name()).await?.is_some_and(|owner| *owner == *sender) {
            return if runs_as(bus, sender, role).await { Ok(role) } else { Err(refused()) };
        }
    }
    Err(refused())
}

async fn runs_as(bus: &Connection, who: &UniqueName<'_>, role: Role) -> bool {
    let is_so = async {
        let known = dwerg_calls::credentials(bus, who).await?;
        let pid = known.process_id().ok_or_else(|| zbus::Error::Failure("the bus knows no process".into()))?;
        let compositor = compositor().await?;
        // The compositor's own process can be the shell as well, which it is where both are threads of a test.
        let is_so = pid == compositor || role == Role::Shell && parent(pid)? == compositor;
        // The number can be another process's once the caller has ended. A bus before 1.15.8 has no way to tell.
        zbus::Result::Ok(is_so && !known.process_fd().map(has_ended).transpose()?.unwrap_or_default())
    };
    is_so.await.unwrap_or_else(|error| {
        tracing::warn!("nobody knows whether this is the {role:?}: {error}");
        false
    })
}

/// The process that listens on our Wayland socket, which the kernel says of the other end.
async fn compositor() -> io::Result<u32> {
    let socket = Async::<UnixStream>::connect(session::socket()?).await?;
    Ok(socket_peercred(&socket)?.pid.as_raw_nonzero().get().unsigned_abs())
}

fn parent(pid: u32) -> io::Result<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let parent = status.lines().find_map(|line| line.strip_prefix("PPid:")?.trim().parse().ok());
    parent.ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Of a pidfd, which stays with its process.
fn has_ended(process: impl AsFd) -> io::Result<bool> {
    let now = Timespec { tv_sec: 0, tv_nsec: 0 };
    Ok(poll(&mut [PollFd::new(&process, PollFlags::IN)], Some(&now))? > 0)
}

#[cfg(test)]
mod tests {
    use rustix::process::{Pid, PidfdFlags, pidfd_open};

    use super::*;

    #[test]
    #[allow(clippy::unwrap_used, clippy::disallowed_methods, reason = "a test starts what it likes")]
    fn a_process_that_has_ended_is_known_by_its_descriptor() {
        let mut child = std::process::Command::new("sleep").arg("600").spawn().unwrap();
        let process = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
        assert!(!has_ended(&process).unwrap());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(has_ended(&process).unwrap());
    }
}
