//! After the session: the user's systemd is as it was before. It goes on when the user is logged in elsewhere as well, or
//! has programs that outlive a login, and the next desktop finds it.

use std::{collections::BTreeSet, io::ErrorKind, path::Path, time::Duration};

use zbus::{Connection, zvariant::OwnedObjectPath};

use crate::{
    Failure, autostart,
    environment::{Changes, DISPLAY, ours, parse, undo, write},
    folder,
    systemd::{ManagerProxy, ServiceProxy, UnitProxy, at_rest},
};

/// What the session has changed, in its folder.
pub const CHANGES: &str = "environment.json";
/// The services that ran before it, in the same place.
const SERVICES: &str = "services.json";
const RUNNING: [&str; 2] = ["active", "activating"];

/// The last step of `dwerg-leader.service`, however the session ended. A part that fails keeps no other from its turn.
pub fn restore() -> Result<(), Failure> {
    let folder = folder()?;
    async_io::block_on(async {
        let bus = Connection::session().await?;
        let manager = ManagerProxy::new(&bus).await?;
        // The services come after the environment, which those that start again get.
        let environment = environment(&manager, &folder).await;
        let services = services(&bus, &manager, &folder).await;
        let autostart = autostart::forget(&manager).await;
        environment.and(services).and(autostart)
    })
}

/// Takes back what the session has set. Nothing the second time.
pub async fn environment(manager: &ManagerProxy<'_>, folder: &Path) -> Result<(), Failure> {
    let file = folder.join(CHANGES);
    let changes: Changes = match std::fs::read(&file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        text => {
            text.map_err(Failure::from).and_then(|text| Ok(serde_json::from_slice(&text)?)).unwrap_or_else(|error| {
                tracing::warn!("what the session had set is not known, only what it always sets: {error}");
                ours()
            })
        }
    };
    let (unset, set) = undo(changes, &parse(manager.environment().await?));
    manager.unset_and_set_environment(&unset, &set).await?;
    Ok(std::fs::remove_file(file)?)
}

/// Writes down which services run before the session.
pub async fn note_services(manager: &ManagerProxy<'_>, folder: &Path) -> Result<(), Failure> {
    let all = manager.list_units_by_patterns(&RUNNING, &["*.service"]).await?;
    let names: Vec<_> = all.into_iter().map(|(name, ..)| name).collect();
    Ok(write(&folder.join(SERVICES), serde_json::to_vec(&names)?)?)
}

/// What becomes of a service that has the session's environment, which the next desktop would get its answers from.
#[derive(Debug, PartialEq, Eq)]
enum Fate {
    /// It ran before the session too, and was started again in it.
    Again,
    /// The bus or a socket started it for somebody who asked, and does so for the next one.
    Stops,
    /// The user started it.
    Stays,
}

fn fate(name: &str, before: &BTreeSet<String>, bus_name: &str, triggered_by: &[String]) -> Fate {
    // The bus gives a service that has no unit one with a name of this kind.
    let by_the_bus = !bus_name.is_empty() || name.starts_with("dbus-");
    if before.contains(name) {
        Fate::Again
    } else if by_the_bus || triggered_by.iter().any(|unit| unit.ends_with(".socket")) {
        Fate::Stops
    } else {
        Fate::Stays
    }
}

/// Sees to the services that were started in this session and are no part of it.
async fn services(bus: &Connection, manager: &ManagerProxy<'_>, folder: &Path) -> Result<(), Failure> {
    let file = folder.join(SERVICES);
    let before = std::fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
    std::fs::remove_file(file).ok();
    let mut stopped = Vec::new();
    for (name, .., path, _, _, _) in manager.list_units_by_patterns(&RUNNING, &["*.service"]).await? {
        // One that has ended by now has nothing to say.
        let Ok(Some(fate)) = fate_of(bus, &name, path, &before).await else { continue };
        let done = match fate {
            Fate::Again => manager.restart_unit(&name, "replace").await,
            Fate::Stops => manager.stop_unit(&name, "replace").await,
            Fate::Stays => continue,
        };
        match done {
            Ok(_) if fate == Fate::Stops => stopped.push(name),
            Ok(_) => {}
            Err(error) => tracing::warn!("{name} still has the session's environment: {error}"),
        }
    }
    let names: Vec<_> = stopped.iter().map(String::as_str).collect();
    if !names.is_empty() && !at_rest(manager, &names, Duration::from_secs(5)).await? {
        tracing::warn!("some of these are still there: {}", names.join(", "));
    }
    Ok(())
}

/// Nothing for a service that was not started in the session.
async fn fate_of(
    bus: &Connection,
    name: &str,
    path: OwnedObjectPath,
    before: &BTreeSet<String>,
) -> zbus::Result<Option<Fate>> {
    let service = ServiceProxy::builder(bus).path(&path)?.build().await?;
    let environment = std::fs::read(format!("/proc/{}/environ", service.main_pid().await?)).unwrap_or_default();
    let ours = format!("WAYLAND_DISPLAY={DISPLAY}");
    if !environment.split(|byte| *byte == 0).any(|one| one == ours.as_bytes()) {
        return Ok(None);
    }
    let unit = UnitProxy::builder(bus).path(&path)?.build().await?;
    Ok(Some(fate(name, before, &service.bus_name().await?, &unit.triggered_by().await?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_starts_by_itself_when_somebody_asks_is_stopped() {
        let before = BTreeSet::from(["sync.service".to_owned(), "mail.service".to_owned()]);
        let fate = |name, bus_name, by: &[&str]| {
            fate(name, &before, bus_name, &by.iter().map(|one| (*one).to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(fate("sync.service", "", &[]), Fate::Again);
        assert_eq!(fate("mail.service", "org.example.Mail", &["mail.socket"]), Fate::Again);
        assert_eq!(fate("xdg-desktop-portal.service", "org.freedesktop.portal.Desktop", &[]), Fate::Stops);
        assert_eq!(fate("dbus-:1.2-org.example.Notes@0.service", "", &[]), Fate::Stops);
        assert_eq!(fate("gnome-keyring-daemon.service", "", &["gnome-keyring-daemon.socket"]), Fate::Stops);
        assert_eq!(fate("backup.service", "", &["backup.timer"]), Fate::Stays);
    }
}
