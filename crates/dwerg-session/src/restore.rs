//! After the session: the user's systemd is as it was before. It goes on when the user is logged in elsewhere as well, or
//! has programs that outlive a login, and the next desktop finds it.

use std::{collections::BTreeSet, io::ErrorKind, path::Path, time::Duration};

use zbus::{
    Connection,
    connection::Builder,
    fdo::{DBusProxy, RequestNameFlags},
    interface,
    zvariant::OwnedObjectPath,
};

use crate::{
    Failure, autostart,
    environment::{Changes, DISPLAY, add_x11, ours, parse, undo, write},
    folder,
    leader::ANY,
    systemd::{ManagerProxy, ServiceProxy, UnitProxy, at_rest},
};

/// What the session has changed, in its folder.
pub const CHANGES: &str = "environment.json";
/// The services that ran before it, in the same place.
const SERVICES: &str = "services.json";
const RUNNING: [&str; 2] = ["active", "activating"];

/// GNOME's service for this name ends at once without GNOME's shell, and dbus-broker can wait for it for as long as the bus is
/// there, with everybody who asks in the next session. So nobody may start it in this one.
const SCREEN_SAVER: &str = "org.gnome.ScreenSaver";
/// By these gcr asks for the password of a keyring, and the bus starts gcr's own prompter for whoever calls one that nobody
/// has. So the shell's is the only one in this session, and while that starts nobody asks.
const PROMPTERS: [&str; 2] = ["org.gnome.keyring.SystemPrompter", "org.gnome.keyring.PrivatePrompter"];
/// By this one the compositor knows from whom it may take the other.
const LOGIN: &str = "org.dwerg.Login";

struct Login;

#[interface(name = "org.dwerg.Login")]
impl Login {}

/// The user's bus, with a word for whoever calls a name of this process. A call that comes right behind a name is lost for ever
/// unless something was served before the connection was there.
pub async fn connect(bus: Builder<'_>) -> zbus::Result<Connection> {
    bus.serve_at("/org/dwerg/Login", Login)?.build().await
}

/// Has the name for as long as the connection is there. The compositor takes it over and answers, and the bus gives it back in
/// the moment in which that ends. Whoever asks then is told that there is nothing. Nobody else loses it by this.
///
/// GNOME on another terminal of the same user starts its own service, so then the name is not even waited for. The compositor
/// says so in the log.
pub async fn keep_screen_saver(bus: &Connection) -> zbus::Result<()> {
    let none: [RequestNameFlags; 0] = [];
    bus.request_name_with_flags(LOGIN, none.into_iter().collect()).await?;
    if DBusProxy::new(bus).await?.name_has_owner("org.gnome.Shell".try_into()?).await? {
        return Ok(());
    }
    bus.request_name_with_flags(SCREEN_SAVER, RequestNameFlags::AllowReplacement.into()).await?;
    Ok(())
}

/// The same for the names of gcr's prompter, which the shell takes over.
pub async fn keep_prompter(bus: &Connection) -> zbus::Result<()> {
    if DBusProxy::new(bus).await?.name_has_owner("org.gnome.Shell".try_into()?).await? {
        return Ok(());
    }
    for name in PROMPTERS {
        // One that is left from before ends by itself, and lets nobody have it until then.
        bus.request_name_with_flags(name, RequestNameFlags::AllowReplacement.into()).await?;
    }
    Ok(())
}

/// The step after the compositor's start. It leaves its X11 display in a file, and nothing when it has none.
pub fn set_x11_display() -> Result<(), Failure> {
    let folder = folder()?;
    let file = folder.join("x11-display");
    let display = match std::fs::read_to_string(&file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        display => display?,
    };
    async_io::block_on(async {
        let bus = Connection::session().await?;
        let manager = ManagerProxy::new(&bus).await?;
        // The change is written down before it is made, or nothing would take it back.
        let changes = folder.join(CHANGES);
        let mut all: Changes = serde_json::from_slice(&std::fs::read(&changes)?)?;
        add_x11(&mut all, &display, &parse(manager.environment().await?));
        write(&changes, serde_json::to_vec(&all)?)?;
        manager.set_environment(&[format!("DISPLAY={display}")]).await?;
        // The next session may have none.
        Ok(std::fs::remove_file(file)?)
    })
}

/// The last step of `dwerg-leader.service`, however the session ended. A part that fails keeps no other from its turn.
pub fn restore() -> Result<(), Failure> {
    let folder = folder()?;
    async_io::block_on(async {
        let bus = connect(Builder::session()?).await?;
        // The program of the login has it, unless it was killed.
        if let Err(error) = keep_screen_saver(&bus).await {
            tracing::warn!("{SCREEN_SAVER} is not kept to the end: {error}");
        }
        if let Err(error) = keep_prompter(&bus).await {
            tracing::warn!("gcr's prompter can start before the end: {error}");
        }
        let manager = ManagerProxy::new(&bus).await?;
        // After a crash systemd leaves it running when one of its services is just starting, and then no desktop can start.
        let stopped = manager.stop_unit(ANY, "replace").await.map(drop).map_err(Failure::from);
        // The services come after the environment, which those that start again get.
        crate::preview::service(&bus, &folder, false).await;
        let environment = environment(&manager, &folder).await;
        let services = services(&bus, &manager, &folder).await;
        let autostart = autostart::forget(&manager).await;
        stopped.and(environment).and(services).and(autostart)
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
    /// The user started it, or it is not done yet.
    Stays,
}

/// Whether the bus started it, or can start it again, for which it has to know the name.
fn by_the_bus(name: &str, bus_name: &str, known: &BTreeSet<String>) -> bool {
    // A service that has no unit gets one with a name of this kind from the bus.
    name.starts_with("dbus-:") || known.contains(bus_name)
}

/// Whether a socket starts it for the next one who asks. One that has an instance for each connection leaves each to
/// whoever is connected.
fn by_a_socket(name: &str, triggered_by: &[String]) -> bool {
    triggered_by.iter().any(|unit| unit.ends_with(".socket") && unit.contains('@') == name.contains('@'))
}

fn fate(name: &str, before: &BTreeSet<String>, asked_for: bool) -> Fate {
    if before.contains(name) {
        Fate::Again
    } else if asked_for {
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
    let known = DBusProxy::new(bus).await?.list_activatable_names().await?;
    let known = known.into_iter().map(|name| name.to_string()).collect();
    let mut stopped = Vec::new();
    for (name, _, _, state, .., path, _, _, _) in manager.list_units_by_patterns(&RUNNING, &["*.service"]).await? {
        // One that has ended by now has nothing to say.
        let Ok(Some(fate)) = fate_of(bus, &name, &state, path, &before, &known).await else { continue };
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
    state: &str,
    path: OwnedObjectPath,
    before: &BTreeSet<String>,
    known: &BTreeSet<String>,
) -> zbus::Result<Option<Fate>> {
    let service = ServiceProxy::builder(bus).path(&path)?.build().await?;
    let environment = std::fs::read(format!("/proc/{}/environ", service.main_pid().await?)).unwrap_or_default();
    let ours = format!("WAYLAND_DISPLAY={DISPLAY}");
    if !environment.split(|byte| *byte == 0).any(|one| one == ours.as_bytes()) {
        return Ok(None);
    }
    // It is in the middle of what it has to do, a backup for one, and ends after that.
    if state == "activating" && service.kind().await? == "oneshot" {
        return Ok(Some(Fate::Stays));
    }
    let unit = UnitProxy::builder(bus).path(&path)?.build().await?;
    let asked_for =
        by_the_bus(name, &service.bus_name().await?, known) || by_a_socket(name, &unit.triggered_by().await?);
    Ok(Some(fate(name, before, asked_for)))
}

#[cfg(test)]
pub mod tests {
    use std::{
        future::Future,
        io::{BufRead, BufReader},
        pin::Pin,
    };

    use zbus::export::ordered_stream::OrderedStreamExt;

    use super::*;

    pub fn with_a_bus(does: impl AsyncFnOnce(&dyn Fn() -> Pin<Box<dyn Future<Output = Connection>>>)) {
        let dir = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", dir.path().join("bus").display());
        let mut daemon = std::process::Command::new("dbus-daemon");
        daemon.args(["--session", "--nofork", "--print-address", "--address", &address]);
        let mut daemon = daemon.stdout(std::process::Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        async_io::block_on(does(&|| {
            let address = address.clone();
            Box::pin(async move { super::connect(Builder::address(&*address).unwrap()).await.unwrap() })
        }));
        daemon.kill().unwrap();
        daemon.wait().unwrap();
    }

    /// As the compositor takes it, and ends in whatever way.
    #[test]
    fn the_screen_savers_name_is_never_free_between_the_login_and_its_end() {
        with_a_bus(async |connect| {
            let (login, compositor, end, other) = (connect().await, connect().await, connect().await, connect().await);
            let names = DBusProxy::new(&other).await.unwrap();
            let mut changes = names.receive_name_owner_changed_with_args(&[(0, SCREEN_SAVER)]).await.unwrap();
            keep_screen_saver(&login).await.unwrap();
            let takes = RequestNameFlags::ReplaceExisting | RequestNameFlags::DoNotQueue;
            compositor.request_name_with_flags(SCREEN_SAVER, takes).await.unwrap();
            keep_screen_saver(&end).await.unwrap();
            let owners = [&login, &compositor, &login, &end].map(|bus| bus.unique_name().unwrap().to_string());
            compositor.close().await.unwrap();
            // Whoever asks between the two is told so at once.
            let asked =
                other.call_method(Some(SCREEN_SAVER), "/org/gnome/ScreenSaver", Some(SCREEN_SAVER), "GetActive", &());
            assert!(matches!(asked.await, Err(zbus::Error::MethodError(..))));
            login.close().await.unwrap();
            let mut before = String::new();
            for owner in owners {
                let change = changes.next().await.unwrap();
                let change = change.args().unwrap();
                let name = |owner: &Option<zbus::names::UniqueName<'_>>| owner.as_ref().map(ToString::to_string);
                assert_eq!(name(change.old_owner()).unwrap_or_default(), before);
                assert_eq!(name(change.new_owner()).as_deref(), Some(&*owner));
                before = owner;
            }
        });
    }

    /// As the shell takes them, and ends in whatever way.
    #[test]
    fn gcrs_prompter_is_never_started_between_the_login_and_its_end() {
        with_a_bus(async |connect| {
            let (login, shell, other) = (connect().await, connect().await, connect().await);
            let names = DBusProxy::new(&other).await.unwrap();
            let owner = async |name: &str| names.get_name_owner(name.try_into().unwrap()).await.unwrap().to_string();
            let name_of = |bus: &Connection| bus.unique_name().unwrap().to_string();
            keep_prompter(&login).await.unwrap();
            for name in PROMPTERS {
                assert_eq!(owner(name).await, name_of(&login));
                shell.request_name_with_flags(name, RequestNameFlags::ReplaceExisting.into()).await.unwrap();
                assert_eq!(owner(name).await, name_of(&shell));
            }
            let path = "/org/gnome/keyring/Prompter";
            shell.close().await.unwrap();
            for name in PROMPTERS {
                let asked = other.call_method(Some(name), path, Some("org.example.Asks"), "Asks", &()).await;
                assert!(matches!(asked, Err(zbus::Error::MethodError(..))));
                assert_eq!(owner(name).await, name_of(&login), "it has it again without a moment between");
            }
            login.close().await.unwrap();
            // GNOME has its own prompter.
            let (gnome, login) = (connect().await, connect().await);
            gnome.request_name("org.gnome.Shell").await.unwrap();
            keep_prompter(&login).await.unwrap();
            assert!(!names.name_has_owner(PROMPTERS[0].try_into().unwrap()).await.unwrap());
        });
    }

    #[test]
    fn whoever_asks_the_moment_the_login_has_the_name_is_answered() {
        with_a_bus(async |connect| {
            let other = connect().await;
            for _ in 0..200 {
                let login = connect().await;
                let asks = async {
                    let path = "/org/gnome/ScreenSaver";
                    while let Err(zbus::Error::MethodError(name, ..)) =
                        other.call_method(Some(SCREEN_SAVER), path, Some(SCREEN_SAVER), "GetActive", &()).await
                    {
                        if name != "org.freedesktop.DBus.Error.ServiceUnknown" {
                            return true;
                        }
                    }
                    false
                };
                let late = async {
                    async_io::Timer::after(Duration::from_secs(5)).await;
                    false
                };
                let both = futures_lite::future::zip(futures_lite::future::or(asks, late), keep_screen_saver(&login));
                assert!(both.await.0);
                login.close().await.unwrap();
            }
        });
    }

    /// GNOME's service is not there before somebody asks, and lets anybody replace it.
    #[test]
    fn gnome_keeps_the_name_and_nobody_waits_for_it() {
        with_a_bus(async |connect| {
            let (gnome, login) = (connect().await, connect().await);
            let names = DBusProxy::new(&gnome).await.unwrap();
            gnome.request_name("org.gnome.Shell").await.unwrap();
            keep_screen_saver(&login).await.unwrap();
            assert!(!names.name_has_owner(SCREEN_SAVER.try_into().unwrap()).await.unwrap());
            gnome.request_name_with_flags(SCREEN_SAVER, RequestNameFlags::AllowReplacement.into()).await.unwrap();
            keep_screen_saver(&login).await.unwrap();
            let queue = names.list_queued_owners(SCREEN_SAVER.try_into().unwrap()).await.unwrap();
            assert_eq!(queue, [gnome.unique_name().unwrap().clone()]);
        });
    }

    /// Another program than GNOME's.
    #[test]
    fn the_queue_for_the_name_is_left_at_the_end() {
        with_a_bus(async |connect| {
            let (other, login) = (connect().await, connect().await);
            let names = DBusProxy::new(&other).await.unwrap();
            other.request_name_with_flags(SCREEN_SAVER, RequestNameFlags::AllowReplacement.into()).await.unwrap();
            keep_screen_saver(&login).await.unwrap();
            login.close().await.unwrap();
            let queue = names.list_queued_owners(SCREEN_SAVER.try_into().unwrap()).await.unwrap();
            assert_eq!(queue, [other.unique_name().unwrap().clone()]);
        });
    }

    #[test]
    fn only_what_starts_by_itself_when_somebody_asks_is_stopped() {
        let known = BTreeSet::from(["org.freedesktop.portal.Desktop".to_owned()]);
        assert!(by_the_bus("xdg-desktop-portal.service", "org.freedesktop.portal.Desktop", &known));
        assert!(by_the_bus("dbus-:1.2-org.example.Notes@0.service", "", &known));
        // A name says only that it has one.
        assert!(!by_the_bus("mine.service", "org.example.Mine", &known));
        assert!(!by_the_bus("dbus-monitor.service", "", &known));

        let by_a_socket = |name, by: &str| by_a_socket(name, &[by.to_owned()]);
        assert!(by_a_socket("gnome-keyring-daemon.service", "gnome-keyring-daemon.socket"));
        assert!(by_a_socket("agent@work.service", "agent@work.socket"));
        assert!(!by_a_socket("asks@3-1000.service", "asks.socket"));
        assert!(!by_a_socket("backup.service", "backup.timer"));

        let before = BTreeSet::from(["sync.service".to_owned()]);
        assert_eq!(fate("sync.service", &before, false), Fate::Again);
        assert_eq!(fate("sync.service", &before, true), Fate::Again);
        assert_eq!(fate("notes.service", &before, true), Fate::Stops);
        assert_eq!(fate("notes.service", &before, false), Fate::Stays);
    }
}
