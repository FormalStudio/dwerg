//! What ends the machine's day or the session: whether the machine can, and who does not want it now. logind has it sleep.
//! The rest is the compositor's to do, which has the desktop leave first.

use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use async_io::Timer;
use futures_lite::future::{or, zip};
use zbus::{Connection, proxy, zvariant::OwnedObjectPath};

use crate::bus::name_of;

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
pub(super) trait Manager {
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

/// GNOME's flag for a session that is not to end.
const LOG_OUT: u32 = 1;

/// How long whoever keeps the lists may take. The user has asked for the end, and waits for the question.
const PATIENCE: Duration = Duration::from_secs(1);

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

/// Has the machine sleep.
pub async fn suspend(system: &Connection) -> zbus::Result<()> {
    ManagerProxy::new(system).await?.suspend(true).await
}
