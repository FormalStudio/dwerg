//! Who may say how the session ends. Every program of the user can call the portal, and one that says that the session ends
//! has every app that follows it save, close or hold the end up.

use std::{io, os::unix::net::UnixStream};

use async_io::Async;
use rustix::net::sockopt::socket_peercred;
use zbus::{
    Connection, fdo,
    message::Header,
    names::{BusName, OwnedUniqueName},
};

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
        if owner(bus, role).await?.is_some_and(|owner| *owner == *sender) {
            return if runs_as(bus, sender.to_owned().into(), role).await { Ok(role) } else { Err(refused()) };
        }
    }
    Err(refused())
}

/// Who has the name of a part now.
pub(crate) async fn owner(bus: &Connection, role: Role) -> fdo::Result<Option<OwnedUniqueName>> {
    let name = role.name().try_into().map_err(zbus::Error::from)?;
    match fdo::DBusProxy::new(bus).await?.get_name_owner(name).await {
        Ok(owner) => Ok(Some(owner)),
        Err(fdo::Error::NameHasNoOwner(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn runs_as(bus: &Connection, who: BusName<'_>, role: Role) -> bool {
    let is_so = async {
        let known = fdo::DBusProxy::new(bus).await?.get_connection_credentials(who).await?;
        let pid = known.process_id().ok_or_else(|| zbus::Error::Failure("the bus knows no process".into()))?;
        let compositor = compositor().await?;
        // The compositor's own process can be the shell as well, which it is where both are threads of a test.
        zbus::Result::Ok(pid == compositor || role == Role::Shell && parent(pid)? == compositor)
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
