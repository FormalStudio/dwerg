//! A logind with some sessions, each of which can be locked and be the one that is seen.

use std::sync::{Arc, Mutex, MutexGuard};

use zbus::{
    Connection, ObjectServer,
    connection::Builder,
    fdo, interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath},
};

const MANAGER: &str = "/org/freedesktop/login1";
const SEAT: &str = "/org/freedesktop/login1/seat/seat0";

/// A session.
#[derive(Clone, Debug)]
pub struct One {
    pub id: &'static str,
    pub user: u32,
    pub login: &'static str,
    pub class: &'static str,
    pub kind: &'static str,
    pub service: &'static str,
    pub state: &'static str,
    pub is_locked: bool,
    /// Whether it does what `Lock` asks for.
    pub locks: bool,
}

impl One {
    /// The desktop of somebody, which our login screen has opened.
    pub fn desktop(id: &'static str, user: u32, login: &'static str) -> Self {
        let (class, kind, service) = ("user", "wayland", "dwerg-login");
        Self { id, user, login, class, kind, service, state: "online", is_locked: false, locks: true }
    }

    pub fn greeter(id: &'static str) -> Self {
        Self { class: "greeter", service: "dwerg-switch", ..Self::desktop(id, 960, "dwerg-greeter") }
    }
}

#[derive(Default)]
struct Machine {
    sessions: Vec<One>,
    seen: &'static str,
    heard: Vec<String>,
    /// So many questions after who is logged in have no answer in time.
    silent: usize,
    /// It has gone once it has said who is logged in.
    goes: bool,
}

#[derive(Clone, Default)]
pub struct Logind(Arc<Mutex<Machine>>);

pub fn path(id: &str) -> OwnedObjectPath {
    ObjectPath::try_from(format!("{MANAGER}/session/{id}")).unwrap().into()
}

impl Logind {
    fn machine(&self) -> MutexGuard<'_, Machine> {
        self.0.lock().unwrap()
    }

    pub async fn on(&self, address: &str) -> Connection {
        let builder = Builder::address(address).unwrap().name("org.freedesktop.login1").unwrap();
        let builder = builder.serve_at(MANAGER, Manager(self.clone())).unwrap();
        builder.serve_at(SEAT, Seat(self.clone())).unwrap().build().await.unwrap()
    }

    /// Somebody logs in, and is seen from then on.
    pub async fn opens(&self, bus: &Connection, one: One) {
        let id = one.id;
        self.machine().sessions.push(one);
        bus.object_server().at(path(id), Session(self.clone(), id)).await.unwrap();
        self.shows(bus.object_server(), id).await.unwrap();
    }

    /// Has somebody in the list whose session cannot be read: it has gone, or logind has a problem with it.
    pub async fn only_lists(&self, bus: &Connection, one: One, has_gone: bool) {
        let path = path(one.id);
        self.machine().sessions.push(one);
        if !has_gone {
            bus.object_server().at(path, Broken).await.unwrap();
        }
    }

    #[allow(dead_code, reason = "only the tests of the login screen need it")]
    pub fn keeps_silent(&self, times: usize) {
        self.machine().silent = times;
    }

    pub fn goes_after_the_list(&self) {
        self.machine().goes = true;
    }

    async fn shows(&self, server: &ObjectServer, id: &'static str) -> fdo::Result<()> {
        self.machine().seen = id;
        let seat = server.interface::<_, Seat>(SEAT).await?;
        seat.get().await.active_session_changed(seat.signal_emitter()).await?;
        Ok(())
    }

    pub fn change(&self, id: &str, how: impl FnOnce(&mut One)) {
        how(self.machine().sessions.iter_mut().find(|one| one.id == id).unwrap());
    }

    pub fn seen(&self) -> &'static str {
        self.machine().seen
    }

    pub fn is_locked(&self, id: &str) -> bool {
        self.machine().sessions.iter().any(|one| one.id == id && one.is_locked)
    }

    /// What the sessions were asked to do.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.machine().heard)
    }
}

struct Manager(Logind);

#[interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    async fn list_sessions(
        &self,
        #[zbus(connection)] bus: &Connection,
    ) -> Vec<(String, u32, String, String, OwnedObjectPath)> {
        let goes = self.0.machine().goes;
        if goes {
            bus.release_name("org.freedesktop.login1").await.unwrap();
        }
        let is_silent = {
            let mut machine = self.0.machine();
            let is_silent = machine.silent > 0;
            machine.silent = machine.silent.saturating_sub(1);
            is_silent
        };
        if is_silent {
            async_io::Timer::after(std::time::Duration::from_secs(4)).await;
        }
        let of = |one: &One| (one.id.into(), one.user, one.login.into(), "seat0".into(), path(one.id));
        self.0.machine().sessions.iter().map(of).collect()
    }

    fn get_session(&self, id: &str) -> fdo::Result<OwnedObjectPath> {
        let is_there = self.0.machine().sessions.iter().any(|one| one.id == id);
        if is_there { Ok(path(id)) } else { Err(fdo::Error::Failed(format!("No session '{id}' known"))) }
    }
}

/// What is at the path of a session without being one.
struct Broken;

#[interface(name = "org.dwerg.Test.Broken")]
impl Broken {}

struct Seat(Logind);

#[interface(name = "org.freedesktop.login1.Seat")]
impl Seat {
    #[zbus(property)]
    fn active_session(&self) -> (String, OwnedObjectPath) {
        let seen = self.0.seen();
        (seen.into(), path(seen))
    }
}

struct Session(Logind, &'static str);

impl Session {
    fn one(&self) -> One {
        self.0.machine().sessions.iter().find(|one| one.id == self.1).unwrap().clone()
    }
}

#[interface(name = "org.freedesktop.login1.Session")]
impl Session {
    async fn lock(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) -> fdo::Result<()> {
        self.0.machine().heard.push(format!("lock {}", self.1));
        if self.one().locks {
            self.0.change(self.1, |one| one.is_locked = true);
            self.locked_hint_changed(&emitter).await?;
        }
        Ok(())
    }

    async fn activate(&self, #[zbus(object_server)] server: &ObjectServer) -> fdo::Result<()> {
        self.0.machine().heard.push(format!("activate {}", self.1));
        self.0.shows(server, self.1).await
    }

    #[zbus(property)]
    fn locked_hint(&self) -> bool {
        self.one().is_locked
    }

    #[zbus(property)]
    fn active(&self) -> bool {
        self.0.seen() == self.1
    }

    #[zbus(property)]
    fn class(&self) -> String {
        self.one().class.into()
    }

    #[zbus(property, name = "Type")]
    fn kind(&self) -> String {
        self.one().kind.into()
    }

    #[zbus(property)]
    fn service(&self) -> String {
        self.one().service.into()
    }

    #[zbus(property)]
    fn state(&self) -> String {
        self.one().state.into()
    }
}
