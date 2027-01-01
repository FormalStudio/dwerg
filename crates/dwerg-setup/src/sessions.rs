//! Who is logged in at the displays, by logind, and the way from one session to the next without an end of either.

use std::{
    fs::{File, TryLockError},
    io,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    pin::pin,
    time::Duration,
};

use async_io::Timer;
use futures_lite::{StreamExt, future::or};
use zbus::{
    Connection,
    fdo::{DBusProxy, PropertiesProxy},
    zvariant::OwnedObjectPath,
};

use crate::{Error, Values};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER: &str = "/org/freedesktop/login1";
/// The only seat that has terminals, and so more than one session.
const SEAT: &str = "seat0";
const SEAT_PATH: &str = "/org/freedesktop/login1/seat/seat0";
const SYSTEMD: &str = "org.freedesktop.systemd1";
const GDM: &str = "org.gnome.DisplayManager";
/// The PAM service of whoever logs in at Dwerg's own login screen, as `packaging/system` has it.
const OURS: &str = "dwerg-login";
/// How many login screens of ours can come beside the first, each with its own session after it. `packaging/polkit` lets
/// the user start these.
const MOST: u32 = 4;
/// How long a session may take to lock.
const LOCKS: Duration = Duration::from_secs(5);
/// How long a login screen may take to be seen.
const COMES: Duration = Duration::from_secs(12);
/// The bus caller waits 25 seconds, including time spent behind another switch.
const SWITCH: Duration = Duration::from_secs(23);

/// A desktop that somebody has open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The number of the user.
    pub user: u32,
    /// What they log in with.
    pub login: String,
    /// Whether it asks who it is before it shows anything.
    pub is_locked: bool,
    /// Whether it is the one that is seen.
    pub is_seen: bool,
    path: OwnedObjectPath,
}

/// One of any kind, as logind has it.
struct Found {
    session: Session,
    class: String,
    /// The PAM service that it was opened by.
    service: String,
    has_desktop: bool,
}

impl Found {
    fn is_desktop(&self) -> bool {
        self.has_desktop && self.class.starts_with("user")
    }

    fn user_is_active(&self) -> bool {
        self.session.is_seen && self.class.starts_with("user")
    }
}

enum Resume {
    Switch,
    Logout,
    FailedGreeter,
}

/// What came of going back to a desktop.
enum Comes {
    Back,
    SomebodyIsThere,
    NotLocked,
}

/// A login screen beside this session.
enum LoginScreen {
    /// One that is there already.
    There(OwnedObjectPath),
    /// One of ours, by its unit.
    Ours(String),
    Gdm,
}

/// The sessions of the machine.
#[derive(Clone, Debug)]
pub struct Sessions(Connection);

impl Sessions {
    /// Those that a bus knows, which is the system's.
    pub fn new(bus: &Connection) -> Self {
        Self(bus.clone())
    }

    /// The desktops that are open, whoever has them.
    pub async fn open(&self) -> Result<Vec<Session>, Error> {
        let all = self.all().await?.into_iter();
        Ok(all.filter(Found::is_desktop).map(|found| found.session).collect())
    }

    /// Has a session that is open be seen in place of this one. One that is locked still asks who it is.
    pub async fn return_to(&self, session: &Session) -> Result<(), Error> {
        self.activate(&session.path).await
    }

    /// Whether [`Self::switch_user`] has a login screen to go to. `own` is what logind calls this session, which
    /// `XDG_SESSION_ID` has, or `auto` where nobody knows.
    pub async fn can_switch_user(&self, own: &str) -> Result<bool, Error> {
        match self.login_screen(&self.path_of(own).await?).await {
            Ok(_) => Ok(true),
            Err(Error::NoLoginScreen) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Locks this session, and then brings a login screen beside it. Everything in it goes on. Nothing changes on the
    /// displays unless the session has said that it is locked. It returns once the login screen is seen.
    pub async fn switch_user(&self, own: &str) -> Result<(), Error> {
        self.switch_within(own, SWITCH).await
    }

    async fn switch_within(&self, own: &str, limit: Duration) -> Result<(), Error> {
        let deadline = Timer::after(limit);
        or(self.switch(own), async {
            deadline.await;
            Err(Error::NotSeen)
        })
        .await
    }

    async fn switch(&self, own: &str) -> Result<(), Error> {
        // The shell and lock run in separate processes. Keep the inode in place so waiters always lock the same file.
        let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => {
                let cache =
                    std::env::home_dir().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?.join(".cache/dwerg");
                std::fs::create_dir_all(&cache)?;
                cache
            }
        };
        let name = format!("dwerg-switch-{}-{SEAT}.lock", self.0.server_guid().as_str());
        let guard = File::options().write(true).create(true).truncate(false).mode(0o600).open(dir.join(name))?;
        let mut waited = false;
        loop {
            match guard.try_lock() {
                Ok(()) => break,
                Err(TryLockError::Error(error)) => return Err(error.into()),
                Err(TryLockError::WouldBlock) => {
                    waited = true;
                    Timer::after(Duration::from_millis(25)).await;
                }
            }
        }
        let own = self.path_of(own).await?;
        let screen = self.login_screen(&own).await?;
        if waited && !matches!(screen, LoginScreen::There(_)) {
            return Err(Error::NotSeen);
        }
        self.lock(&own).await?;
        let seat = PropertiesProxy::new(&self.0, LOGIND, SEAT_PATH).await?;
        let mut changes = seat.receive_properties_changed().await?;
        let chosen = if let LoginScreen::There(path) = &screen { Some(path.clone()) } else { None };
        match screen {
            LoginScreen::There(path) => self.activate(&path).await?,
            LoginScreen::Ours(unit) => {
                let manager = Some("org.freedesktop.systemd1.Manager");
                let path = "/org/freedesktop/systemd1";
                let started = self.0.call_method(Some(SYSTEMD), path, manager, "StartUnit", &(unit, "fail")).await;
                started.map_err(|error| Error::of(error, SYSTEMD))?;
            }
            LoginScreen::Gdm => {
                let factory = Some("org.gnome.DisplayManager.LocalDisplayFactory");
                let path = "/org/gnome/DisplayManager/LocalDisplayFactory";
                let made = self.0.call_method(Some(GDM), path, factory, "CreateTransientDisplay", &()).await;
                made.map_err(|error| Error::of(error, GDM))?;
            }
        }
        // systemd and GDM answer once they have begun, and what they begin can fail.
        let is_it = |found: &Found| match &chosen {
            Some(path) => found.session.path == *path,
            None => found.class == "greeter",
        };
        let comes = async {
            while !self.all().await?.iter().any(|found| found.session.is_seen && is_it(found)) {
                if changes.next().await.is_none() {
                    return Err(Error::Missing(LOGIND));
                }
            }
            Ok(())
        };
        let late = async {
            Timer::after(COMES).await;
            Err(Error::NotSeen)
        };
        or(pin!(comes), pin!(late)).await
    }

    /// Has another login screen than this one be seen, where there is one, and says whether there is. It stays behind the
    /// desktop of somebody else that is seen. `own` is as for [`Self::can_switch_user`].
    pub async fn go_to_another_login_screen(&self, own: &str) -> Result<bool, Error> {
        let own = self.path_of(own).await?;
        let all = self.all().await?;
        let other = all.iter().find(|found| found.class == "greeter" && found.session.path != own);
        let Some(other) = other else { return Ok(false) };
        if !all.iter().any(|found| found.user_is_active() && found.session.path != own) {
            self.activate(&other.session.path).await?;
        }
        Ok(true)
    }

    /// Goes back to a desktop that this login screen came in front of although nobody asked for that, and says whether
    /// there was one. Whoever asks for a login screen has locked before, so one that is open and not seen was in use. It
    /// comes back locked, since nobody has said who sits there now, and stays where it is while it does not say that it is.
    pub async fn give_back(&self) -> Result<bool, Error> {
        self.resume(Resume::Switch).await
    }

    /// After a second user leaves, go back even when the remaining desktop was locked by Switch User.
    pub async fn after_logout(&self) -> Result<bool, Error> {
        self.resume(Resume::Logout).await
    }

    /// When no other login screen can replace this one, any locked desktop will do.
    pub async fn after_greeter_failure(&self) -> Result<bool, Error> {
        self.resume(Resume::FailedGreeter).await
    }

    async fn resume(&self, reason: Resume) -> Result<bool, Error> {
        let all = self.all().await?;
        let desktops = |is_locked| {
            let some = all.iter().filter(move |found| found.is_desktop() && found.session.is_locked == is_locked);
            some.map(|found| &found.session.path).collect::<Vec<_>>()
        };
        let (locked, unlocked) = (desktops(true), desktops(false));
        let taken = match reason {
            // One that hangs does not lock, and the screen stays empty as long as that is waited for.
            Resume::FailedGreeter => [locked, unlocked].concat(),
            _ if !unlocked.is_empty() => vec![unlocked[0]],
            Resume::Logout if locked.len() == 1 => locked,
            _ => Vec::new(),
        };
        let mut failed = None;
        for path in taken {
            match self.come_back_to(path).await {
                Ok(Comes::Back) => return Ok(true),
                Ok(Comes::SomebodyIsThere) => return Ok(false),
                Ok(Comes::NotLocked) => {}
                Err(error) => failed = Some(error),
            }
        }
        failed.map_or(Ok(false), Err)
    }

    async fn come_back_to(&self, path: &OwnedObjectPath) -> Result<Comes, Error> {
        if self.all().await?.iter().any(Found::user_is_active) {
            return Ok(Comes::SomebodyIsThere);
        }
        self.lock(path).await?;
        let all = self.all().await?;
        if all.iter().any(Found::user_is_active) {
            return Ok(Comes::SomebodyIsThere);
        }
        if !all.iter().any(|found| found.is_desktop() && found.session.path == *path && found.session.is_locked) {
            return Ok(Comes::NotLocked);
        }
        self.activate(path).await?;
        Ok(Comes::Back)
    }

    /// Whether a user has the seat, even at a text console.
    pub async fn user_is_seen(&self) -> Result<bool, Error> {
        let seat = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&self.0).destination(LOGIND)?.path(SEAT_PATH)?;
        // A cached property is waited for without an end when the connection is gone.
        let seat = seat.interface("org.freedesktop.login1.Seat")?.cache_properties(zbus::proxy::CacheProperties::No);
        let seat = seat.build().await?;
        let (id, session): (String, OwnedObjectPath) = seat.get_property("ActiveSession").await?;
        if id.is_empty() {
            return Ok(false);
        }
        // The seat may have changed again before we hear whose session it is.
        match self.values(&session).await {
            Ok(values) => {
                let active = values.is("Active") && values.text("State") != "closing";
                Ok(active && values.text("Class").starts_with("user"))
            }
            Err(error) if is_gone(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Waits for the seat to be free, including any text console.
    pub async fn wait_until_none_is_seen(&self) -> Result<(), Error> {
        self.wait_for_user(false).await
    }

    /// A locked desktop and a text console both take the seat from a switch greeter.
    pub async fn wait_until_user_is_seen(&self) -> Result<(), Error> {
        self.wait_for_user(true).await
    }

    async fn wait_for_user(&self, active: bool) -> Result<(), Error> {
        let seat = PropertiesProxy::new(&self.0, LOGIND, SEAT_PATH).await?;
        let mut changes = seat.receive_properties_changed().await?;
        while self.user_is_seen().await? != active {
            if changes.next().await.is_none() {
                return Err(Error::Missing(LOGIND));
            }
        }
        Ok(())
    }

    /// All at the displays that have not ended.
    async fn all(&self) -> Result<Vec<Found>, Error> {
        let interface = Some("org.freedesktop.login1.Manager");
        let listed = self.0.call_method(Some(LOGIND), MANAGER, interface, "ListSessions", &()).await;
        let listed = listed.map_err(|error| Error::of(error, LOGIND))?;
        let listed: Vec<(String, u32, String, String, OwnedObjectPath)> = listed.body().deserialize()?;
        let mut all = Vec::new();
        for (_, user, login, _, path) in listed.into_iter().filter(|(.., seat, _)| seat == SEAT) {
            let values = match self.values(&path).await {
                Ok(values) => values,
                // One can end meanwhile.
                Err(error) if is_gone(&error) => continue,
                // It was there for the list, so this is no machine without a logind.
                Err(Error::Missing(_)) => return Err(io::Error::from(io::ErrorKind::NotConnected).into()),
                Err(error) => return Err(error),
            };
            // One that ends is there until its last process has gone.
            if values.text("State") == "closing" {
                continue;
            }
            let (is_locked, is_seen) = (values.is("LockedHint"), values.is("Active"));
            all.push(Found {
                session: Session { user, login, is_locked, is_seen, path },
                class: values.text("Class"),
                service: values.text("Service"),
                has_desktop: ["wayland", "x11"].contains(&&*values.text("Type")),
            });
        }
        Ok(all)
    }

    async fn values(&self, session: &OwnedObjectPath) -> Result<Values, Error> {
        Values::read(&self.0, LOGIND, session, "org.freedesktop.login1.Session").await
    }

    async fn path_of(&self, id: &str) -> Result<OwnedObjectPath, Error> {
        let interface = Some("org.freedesktop.login1.Manager");
        let found = self.0.call_method(Some(LOGIND), MANAGER, interface, "GetSession", &id).await;
        Ok(found.map_err(|error| Error::of(error, LOGIND))?.body().deserialize()?)
    }

    async fn ask(&self, session: &OwnedObjectPath, what: &str) -> Result<(), Error> {
        let interface = Some("org.freedesktop.login1.Session");
        let done = self.0.call_method(Some(LOGIND), session, interface, what, &()).await;
        done.map(drop).map_err(|error| Error::of(error, LOGIND))
    }

    async fn activate(&self, session: &OwnedObjectPath) -> Result<(), Error> {
        self.ask(session, "Activate").await
    }

    /// Asks for the lock, and waits until the session says that it has it.
    async fn lock(&self, session: &OwnedObjectPath) -> Result<(), Error> {
        let properties = PropertiesProxy::new(&self.0, LOGIND, session).await?;
        let mut changes = properties.receive_properties_changed().await?;
        self.ask(session, "Lock").await?;
        let locks = async {
            while !self.values(session).await?.is("LockedHint") {
                if changes.next().await.is_none() {
                    return Err(Error::Missing(LOGIND));
                }
            }
            Ok(())
        };
        let late = async {
            Timer::after(LOCKS).await;
            Err(Error::NotLocked)
        };
        or(pin!(locks), pin!(late)).await
    }

    /// The login screen that whoever started this session has for another one.
    async fn login_screen(&self, own: &OwnedObjectPath) -> Result<LoginScreen, Error> {
        let all = self.all().await?;
        let Some(this) = all.iter().find(|found| found.session.path == *own) else { return Err(Error::NoLoginScreen) };
        if let Some(there) = all.iter().find(|found| found.class == "greeter") {
            return Ok(LoginScreen::There(there.session.path.clone()));
        }
        match &*this.service {
            OURS => Ok(LoginScreen::Ours(self.free_unit().await?)),
            service if service.starts_with("gdm") => {
                // It can have ended since, or another one can have come in its place.
                let asks =
                    async { zbus::Result::Ok(DBusProxy::new(&self.0).await?.name_has_owner(GDM.try_into()?).await?) };
                if asks.await? { Ok(LoginScreen::Gdm) } else { Err(Error::NoLoginScreen) }
            }
            _ => Err(Error::NoLoginScreen),
        }
    }

    /// The first of our units that runs no login screen and no session after one.
    async fn free_unit(&self) -> Result<String, Error> {
        type Unit = (String, String, String, String, String, String, OwnedObjectPath, u32, String, OwnedObjectPath);
        let manager = Some("org.freedesktop.systemd1.Manager");
        let path = "/org/freedesktop/systemd1";
        let asked =
            (["active", "activating", "reloading", "deactivating"].as_slice(), ["dwerg-switch@*.service"].as_slice());
        let listed = self.0.call_method(Some(SYSTEMD), path, manager, "ListUnitsByPatterns", &asked).await;
        let listed: Vec<Unit> = listed.map_err(|error| Error::of(error, SYSTEMD))?.body().deserialize()?;
        let mut units = (1..=MOST).map(|number| format!("dwerg-switch@{number}.service"));
        units.find(|unit| listed.iter().all(|(name, ..)| name != unit)).ok_or(Error::NoLoginScreen)
    }
}

/// Whether logind says that it has no such session any more.
fn is_gone(error: &Error) -> bool {
    let Error::Bus(zbus::Error::MethodError(name, ..)) = error else { return false };
    ["org.freedesktop.DBus.Error.UnknownObject", "org.freedesktop.login1.NoSuchSession"].contains(&name.as_str())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, dead_code, reason = "shared bus fixture")]
#[path = "../tests/daemon/mod.rs"]
mod daemon;
#[cfg(test)]
#[allow(clippy::unwrap_used, dead_code, reason = "shared logind fixture")]
#[path = "../tests/logind/mod.rs"]
mod logind;

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::{
        process::Command,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use super::{
        Sessions,
        daemon::Bus,
        logind::{Logind, One},
    };
    use async_io::{Timer, block_on};
    use futures_lite::future::{or, zip};
    use zbus::{
        connection::Builder,
        interface,
        zvariant::{ObjectPath, OwnedObjectPath},
    };

    type Unit = (String, String, String, String, String, String, OwnedObjectPath, u32, String, OwnedObjectPath);

    fn root() -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked("/").into()
    }

    /// Its units have begun, and their login screens take a while to be seen.
    #[derive(Clone, Default)]
    struct Systemd(Arc<Mutex<Vec<String>>>);

    #[interface(name = "org.freedesktop.systemd1.Manager")]
    impl Systemd {
        fn list_units_by_patterns(&self, _states: Vec<String>, _patterns: Vec<String>) -> Vec<Unit> {
            let none = String::new;
            let of = |name: &String| {
                (name.clone(), none(), "loaded".into(), "active".into(), none(), none(), root(), 0, none(), root())
            };
            self.0.lock().unwrap().iter().map(of).collect()
        }

        fn start_unit(&self, unit: String, _mode: &str) -> OwnedObjectPath {
            self.0.lock().unwrap().push(unit);
            root()
        }
    }

    /// The shell, when the test below runs this file again.
    #[test]
    fn the_other_process() {
        let Ok(address) = std::env::var("DWERG_SWITCH_TEST_BUS") else { return };
        block_on(async {
            let bus = Builder::address(&*address).unwrap().build().await.unwrap();
            Sessions::new(&bus).switch_user("2").await.unwrap();
        });
    }

    fn started(two_processes: bool) -> Vec<String> {
        let bus = Bus::start();
        block_on(async {
            let (logind, systemd) = (Logind::default(), Systemd::default());
            let machine = logind.on(bus.address()).await;
            logind.opens(&machine, One::desktop("2", 1000, "own")).await;
            let served = bus.builder().serve_at("/org/freedesktop/systemd1", systemd.clone()).unwrap();
            let _served = served.name("org.freedesktop.systemd1").unwrap().build().await.unwrap();
            let sessions = Sessions::new(&bus.connect().await);
            let second = async {
                let begun = async {
                    while systemd.0.lock().unwrap().is_empty() {
                        Timer::after(Duration::from_millis(20)).await;
                    }
                };
                or(begun, async {
                    Timer::after(Duration::from_secs(5)).await;
                    panic!("no switch unit started");
                })
                .await;
                let show = async {
                    Timer::after(Duration::from_secs(1)).await;
                    logind.opens(&machine, One::greeter("3")).await;
                };
                let (result, ()) = zip(sessions.switch_user("2"), show).await;
                result.unwrap();
                assert_eq!(logind.seen(), "3");
            };
            if two_processes {
                let mut other = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "sessions::tests::the_other_process"])
                    .env("DWERG_SWITCH_TEST_BUS", bus.address())
                    .spawn()
                    .unwrap();
                second.await;
                assert!(other.wait().unwrap().success());
            } else {
                let (result, ()) = zip(sessions.switch_user("2"), second).await;
                result.unwrap();
            }
            assert_eq!(logind.take(), ["lock 2", "lock 2", "activate 3"]);
            sessions.switch_user("2").await.unwrap();
            assert_eq!(logind.take(), ["lock 2", "activate 3"]);
            systemd.0.lock().unwrap().clone()
        })
    }

    #[test]
    fn a_second_logout_returns_to_the_locked_desktop_but_a_new_switch_does_not() {
        let bus = Bus::start();
        block_on(async {
            let logind = Logind::default();
            let machine = logind.on(bus.address()).await;
            let sessions = Sessions::new(&bus.connect().await);
            logind.opens(&machine, One::desktop("2", 1000, "first")).await;
            logind.opens(&machine, One::greeter("3")).await;
            logind.change("2", |one| one.is_locked = true);
            assert!(!sessions.give_back().await.unwrap());
            assert_eq!(logind.seen(), "3");
            logind.change("3", |one| one.state = "closing");
            logind.opens(&machine, One::desktop("4", 1001, "second")).await;
            logind.change("4", |one| one.state = "closing");
            logind.opens(&machine, One::greeter("5")).await;
            assert!(sessions.after_logout().await.unwrap());
            assert_eq!(logind.seen(), "2");
            assert!(logind.is_locked("2"));
            assert_eq!(logind.take(), ["lock 2", "activate 2"]);
            assert!(!sessions.after_logout().await.unwrap());
        });
    }

    #[test]
    fn a_failed_greeter_returns_to_one_of_two_locked_desktops() {
        let bus = Bus::start();
        block_on(async {
            let logind = Logind::default();
            let machine = logind.on(bus.address()).await;
            let sessions = Sessions::new(&bus.connect().await);
            for (id, user) in [("2", 1000), ("3", 1001)] {
                logind.opens(&machine, One { is_locked: true, ..One::desktop(id, user, id) }).await;
            }
            logind.opens(&machine, One::greeter("4")).await;
            assert!(!sessions.after_logout().await.unwrap());
            assert!(sessions.after_greeter_failure().await.unwrap());
            assert_eq!(logind.take(), ["lock 2", "activate 2"]);
            assert!(logind.is_locked(logind.seen()));
        });
    }

    #[test]
    fn a_failed_greeter_shows_a_desktop_that_locks_and_not_the_one_that_hangs() {
        let bus = Bus::start();
        block_on(async {
            let logind = Logind::default();
            let machine = logind.on(bus.address()).await;
            let sessions = Sessions::new(&bus.connect().await);
            logind.opens(&machine, One { locks: false, ..One::desktop("2", 1000, "hangs") }).await;
            logind.opens(&machine, One { is_locked: true, ..One::desktop("3", 1001, "locked") }).await;
            logind.opens(&machine, One::greeter("4")).await;
            assert!(sessions.after_greeter_failure().await.unwrap());
            assert_eq!(logind.take(), ["lock 3", "activate 3"]);

            logind.change("3", |one| one.state = "closing");
            logind.opens(&machine, One::desktop("5", 1002, "open")).await;
            logind.opens(&machine, One::greeter("6")).await;
            assert!(sessions.after_greeter_failure().await.unwrap());
            assert_eq!(logind.take(), ["lock 2", "lock 5", "activate 5"]);
            assert!(logind.is_locked("5"));
        });
    }

    #[test]
    fn a_logout_leaves_a_visible_text_console_alone() {
        let bus = Bus::start();
        block_on(async {
            let logind = Logind::default();
            let machine = logind.on(bus.address()).await;
            let sessions = Sessions::new(&bus.connect().await);
            logind.opens(&machine, One { is_locked: true, ..One::desktop("2", 1000, "first") }).await;
            logind.opens(&machine, One::greeter("3")).await;
            logind.opens(&machine, One::greeter("5")).await;
            logind.opens(&machine, One { kind: "tty", ..One::desktop("4", 1001, "second") }).await;
            assert_eq!(sessions.open().await.unwrap().len(), 1);
            assert!(!sessions.after_logout().await.unwrap());
            assert!(!sessions.after_greeter_failure().await.unwrap());
            assert!(sessions.go_to_another_login_screen("5").await.unwrap());
            assert_eq!(logind.seen(), "4");
            assert!(logind.take().is_empty());
        });
    }

    #[test]
    fn the_switch_deadline_includes_waiting_for_another_caller() {
        let bus = Bus::start();
        block_on(async {
            let logind = Logind::default();
            let machine = logind.on(bus.address()).await;
            logind.opens(&machine, One::greeter("3")).await;
            logind.opens(&machine, One::desktop("2", 1000, "own")).await;
            logind.keeps_silent(1);
            let sessions = Sessions::new(&bus.connect().await);
            let first = sessions.switch_user("2");
            let second = sessions.switch_within("2", Duration::from_millis(150));
            let (one, other) = zip(first, second).await;
            one.unwrap();
            assert!(matches!(other, Err(crate::Error::NotSeen)));
            assert_eq!(logind.take(), ["lock 2", "activate 3"]);
            assert!(super::SWITCH < Duration::from_secs(25));
        });
    }

    #[test]
    fn one_process_that_is_asked_twice_starts_one_login_screen() {
        assert_eq!(started(false), ["dwerg-switch@1.service"]);
    }

    #[test]
    fn two_processes_that_are_asked_start_one_login_screen() {
        assert_eq!(started(true), ["dwerg-switch@1.service"]);
    }
}
