//! Who is logged in at the displays, by logind, and the way from one session to the next without an end of either.

use std::{io, pin::pin, time::Duration};

use async_io::Timer;
use async_lock::Mutex;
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
/// How long a login screen may take to be seen. With [`LOCKS`] it is less than a caller on the bus waits for an answer.
const COMES: Duration = Duration::from_secs(12);
/// Held for as long as one switch takes, since the next one has to find the login screen of the one before.
static SWITCHES: Mutex<()> = Mutex::new(());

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
        Ok(all
            .filter(|found| found.has_desktop && found.class.starts_with("user"))
            .map(|found| found.session)
            .collect())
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
        let _alone = SWITCHES.lock().await;
        let own = self.path_of(own).await?;
        let screen = self.login_screen(&own).await?;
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

    /// Has another login screen than this one be seen, where there is one, and says whether there is. `own` is as for
    /// [`Self::can_switch_user`].
    pub async fn go_to_another_login_screen(&self, own: &str) -> Result<bool, Error> {
        let own = self.path_of(own).await?;
        let all = self.all().await?;
        let other = all.iter().find(|found| found.class == "greeter" && found.session.path != own);
        let Some(other) = other else { return Ok(false) };
        self.activate(&other.session.path).await?;
        Ok(true)
    }

    /// Returns once no desktop of anybody's is seen, which can be at once.
    pub async fn wait_until_none_is_seen(&self) -> Result<(), Error> {
        let seat = PropertiesProxy::new(&self.0, LOGIND, SEAT_PATH).await?;
        let mut changes = seat.receive_properties_changed().await?;
        while self.open().await?.iter().any(|session| session.is_seen) {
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
