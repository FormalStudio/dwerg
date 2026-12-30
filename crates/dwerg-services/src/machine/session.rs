//! What ends the machine's day or the session: whether the machine can, and who does not want it now. logind has it sleep.
//! The rest is the compositor's to do, which has the desktop leave first.

use std::{
    cell::{Cell, RefCell},
    io::ErrorKind,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use async_io::Timer;
use dwerg_setup::Sessions;
use futures_lite::future::{or, zip};
use zbus::{Connection, proxy, zvariant::OwnedObjectPath};

use crate::bus::name_of;

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
pub(crate) trait Manager {
    fn can_hibernate(&self) -> zbus::Result<String>;
    fn can_hybrid_sleep(&self) -> zbus::Result<String>;
    fn can_suspend_then_hibernate(&self) -> zbus::Result<String>;
    fn hibernate(&self, interactive: bool) -> zbus::Result<()>;
    fn hybrid_sleep(&self, interactive: bool) -> zbus::Result<()>;
    fn suspend_then_hibernate(&self, interactive: bool) -> zbus::Result<()>;
    fn can_suspend(&self) -> zbus::Result<String>;
    fn can_reboot(&self) -> zbus::Result<String>;
    fn can_power_off(&self) -> zbus::Result<String>;
    fn suspend(&self, interactive: bool) -> zbus::Result<()>;
    fn reboot(&self, interactive: bool) -> zbus::Result<()>;
    fn power_off(&self, interactive: bool) -> zbus::Result<()>;

    /// What, who, why, the mode, the user and the process of each.
    #[allow(clippy::type_complexity, reason = "it is what logind says")]
    fn list_inhibitors(&self) -> zbus::Result<Vec<(String, String, String, String, u32, u32)>>;
}

#[proxy(
    interface = "org.gnome.SessionManager",
    default_service = "org.gnome.SessionManager",
    default_path = "/org/gnome/SessionManager",
    gen_blocking = false
)]
trait Session {
    fn is_inhibited(&self, flags: u32) -> zbus::Result<bool>;
    fn get_inhibitors(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

#[proxy(
    interface = "org.gnome.SessionManager.Inhibitor",
    default_service = "org.gnome.SessionManager",
    gen_blocking = false
)]
trait Inhibitor {
    fn get_app_id(&self) -> zbus::Result<String>;
    fn get_reason(&self) -> zbus::Result<String>;
    fn get_flags(&self) -> zbus::Result<u32>;
}

#[proxy(
    interface = "org.dwerg.Portal.SessionEnd",
    default_service = "org.freedesktop.impl.portal.desktop.dwerg",
    default_path = "/org/freedesktop/portal/desktop",
    gen_blocking = false
)]
trait SessionEnd {
    #[zbus(no_autostart)]
    fn asks(&self) -> zbus::Result<()>;
    #[zbus(no_autostart)]
    fn stays(&self) -> zbus::Result<()>;
}

/// GNOME's flag for a session that is not to end.
const LOG_OUT: u32 = 1;

/// How long whoever keeps the lists may take. The user has asked for the end, and waits for the question.
const PATIENCE: Duration = Duration::from_secs(1);

/// The portal gives apps a second to say that they have heard of the question, and then answers itself.
const APPS_ANSWER: Duration = Duration::from_millis(1500);

/// What ends the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum End {
    /// The login screen comes.
    LogOut,
    /// The machine starts again.
    Restart,
    /// The machine is turned off.
    PowerOff,
}

/// A program that does not want something to happen now, in the words that it gave. Without words it is one that has not said
/// in time who it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blocker {
    /// What it calls itself, which can be the id of an app.
    pub who: String,
    /// Why it does.
    pub why: String,
}

/// What the machine can do and this user may.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Able {
    /// Whether it can sleep, with who holds that up now.
    pub suspend: Option<Vec<Blocker>>,
    /// Whether it can start again.
    pub restart: bool,
    /// Whether it can be turned off.
    pub power_off: bool,
}

/// Asks logind for what there is.
pub async fn able(system: &Connection) -> zbus::Result<Able> {
    let logind = ManagerProxy::new(system).await?;
    // Any other answer is a yes, after a password or once whoever holds it up lets go.
    let is_yes = |answer: String| !["na", "no"].contains(&&*answer);
    let suspend = if is_yes(logind.can_suspend().await?) { Some(held(&logind, "sleep").await?) } else { None };
    Ok(Able { suspend, restart: is_yes(logind.can_reboot().await?), power_off: is_yes(logind.can_power_off().await?) })
}

/// Who holds this up at logind.
async fn held(logind: &ManagerProxy<'_>, what: &str) -> zbus::Result<Vec<Blocker>> {
    let holds = logind.list_inhibitors().await?.into_iter();
    // logind waits for one that only wants a moment before it.
    let blocks = holds.filter(|(of, _, _, mode, ..)| mode.starts_with("block") && of.split(':').any(|of| of == what));
    Ok(blocks.map(|(_, who, why, ..)| Blocker { who, why }).collect())
}

/// Which apps do not want the session to end. When not all of them have said in time who they are, one more
/// counts for those.
async fn busy(user: &Connection) -> Vec<Blocker> {
    let (found, is_unsaid) = (RefCell::new(Vec::new()), Cell::new(false));
    let asks = async {
        let session = SessionProxy::new(user).await?;
        if !session.is_inhibited(LOG_OUT).await? {
            return Ok(());
        }
        is_unsaid.set(true);
        for path in session.get_inhibitors().await? {
            let one = InhibitorProxy::new(user, path).await?;
            let asks = async {
                let holds = one.get_flags().await? & LOG_OUT != 0;
                zbus::Result::Ok(if holds {
                    Some(Blocker { who: one.get_app_id().await?, why: one.get_reason().await? })
                } else {
                    None
                })
            };
            // One that lets go meanwhile holds up nothing.
            let one = asks.await.ok().flatten();
            found.borrow_mut().extend(one);
        }
        is_unsaid.set(false);
        Ok(())
    };
    in_time(asks).await;
    let mut found = found.into_inner();
    if is_unsaid.get() {
        found.push(Blocker::default());
    }
    found
}

/// What the apps that follow the session through the portal hear from the shell.
#[derive(Clone, Copy, Debug)]
pub(super) enum Tells {
    /// The user is asked whether it ends, in time for them to hold that up.
    Asks,
    /// The user does not want the end that was asked for.
    Stays,
}

/// The portal takes it only from the connection with the shell's name.
pub(super) async fn tell_apps(shell: Option<Connection>, what: Tells) {
    let tells = async {
        let shell = shell.ok_or_else(|| zbus::Error::Failure("this has not got the shell's name".into()))?;
        let portal = SessionEndProxy::new(&shell).await?;
        match what {
            Tells::Asks => portal.asks().await,
            Tells::Stays => portal.stays().await,
        }
    };
    let late = async {
        Timer::after(APPS_ANSWER).await;
        Err(zbus::Error::InputOutput(std::sync::Arc::new(ErrorKind::TimedOut.into())))
    };
    if let Err(error) = or(tells, late).await {
        tracing::debug!(?what, "no app hears it from the portal: {}", name_of(&error));
    }
}

/// Who does not want this end now, each of them once. Whoever keeps such a list and says nothing at all holds
/// up nothing.
pub async fn blockers(system: &Connection, user: &Connection, end: End) -> Vec<Blocker> {
    let machine = async {
        if end == End::LogOut {
            return Ok(Vec::new());
        }
        held(&ManagerProxy::new(system).await?, "shutdown").await
    };
    let (apps, machine) = zip(busy(user), in_time(machine)).await;
    let mut all: Vec<Blocker> = Vec::new();
    for blocker in apps.into_iter().chain(machine) {
        if !all.contains(&blocker) {
            all.push(blocker);
        }
    }
    all
}

async fn in_time<T: Default>(asks: impl Future<Output = zbus::Result<T>>) -> T {
    let late = async {
        Timer::after(PATIENCE).await;
        Err(zbus::Error::InputOutput(std::sync::Arc::new(std::io::ErrorKind::TimedOut.into())))
    };
    or(asks, late).await.unwrap_or_else(|error| {
        tracing::warn!("nobody says who holds up the end of the session: {}", name_of(&error));
        T::default()
    })
}

/// What logind calls this session. The shell runs under the user's systemd, so its process does not say it.
fn own() -> String {
    std::env::var("XDG_SESSION_ID").ok().filter(|id| !id.is_empty()).unwrap_or_else(|| "auto".into())
}

/// Whether a login screen for somebody else can come beside this session.
pub async fn can_switch_user(system: &Connection) -> Result<bool, dwerg_setup::Error> {
    Sessions::new(system).can_switch_user(&own()).await
}

/// How long logind may take to say who is logged in. Somebody waits for that at the login screen, and can log in without it.
const ANSWERS: Duration = Duration::from_secs(2);

/// The desktops that are open on this machine. None on one that has no logind, where nobody can have any. Any other error
/// says nothing about who has one, and neither does a logind that was there before and is not now.
pub async fn open_sessions() -> Result<Vec<dwerg_setup::Session>, dwerg_setup::Error> {
    static WAS_THERE: AtomicBool = AtomicBool::new(false);
    let asks = async { Sessions::new(&crate::bus::system().await?).open().await };
    let late = async {
        Timer::after(ANSWERS).await;
        Err(dwerg_setup::Error::System(ErrorKind::TimedOut.into()))
    };
    let open = or(asks, late).await;
    let is_absent = match &open {
        Err(dwerg_setup::Error::Missing(_)) => true,
        Err(dwerg_setup::Error::Bus(zbus::Error::Connection(error, _))) => error.kind() == ErrorKind::NotFound,
        _ => false,
    };
    if !is_absent {
        WAS_THERE.store(true, Ordering::Relaxed);
    } else if !WAS_THERE.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    open.inspect_err(|error| tracing::warn!("nobody says who is logged in: {error}"))
}

/// Locks this session and has a login screen come beside it, where whoever has a session gets back to it. Nothing here ends.
pub async fn switch_user(system: &Connection) -> Result<(), dwerg_setup::Error> {
    Sessions::new(system).switch_user(&own()).await
}
