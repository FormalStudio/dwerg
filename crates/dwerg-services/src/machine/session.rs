//! What ends the session or the machine's day: logind for the machine, and the user's systemd for the session.

use zbus::{Connection, proxy, zvariant::OwnedObjectPath};

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
trait Manager {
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
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1",
    gen_blocking = false
)]
trait Units {
    fn stop_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
}

/// The unit that a graphical session is, whose end is the session's.
const SESSION: &str = "graphical-session.target";

/// What the power menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum End {
    /// The machine sleeps.
    Suspend,
    /// It starts again.
    Restart,
    /// It is turned off.
    PowerOff,
    /// The session ends and the login screen comes.
    LogOut,
}

/// A program that does not want something to happen now, in the words that it gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocker {
    /// What it calls itself.
    pub who: String,
    /// Why it does.
    pub why: String,
}

/// What of it the machine can do and this user may, with who holds each up now.
pub async fn able(system: &Connection) -> zbus::Result<Vec<(End, Vec<Blocker>)>> {
    let logind = ManagerProxy::new(system).await?;
    let answers = [
        (End::Suspend, "sleep", logind.can_suspend().await?),
        (End::Restart, "shutdown", logind.can_reboot().await?),
        (End::PowerOff, "shutdown", logind.can_power_off().await?),
    ];
    let holds = logind.list_inhibitors().await?;
    let blockers = |lock: &str| {
        // logind waits for one that only wants a moment before it.
        let blocks = holds
            .iter()
            .filter(|(what, _, _, mode, ..)| mode.starts_with("block") && what.split(':').any(|what| what == lock));
        blocks.map(|(_, who, why, ..)| Blocker { who: who.clone(), why: why.clone() }).collect::<Vec<_>>()
    };
    // Any other answer is a yes, after a password or once whoever holds it up lets go.
    let able = answers.into_iter().filter(|(_, _, answer)| !["na", "no"].contains(&&**answer));
    let able = able.map(|(end, lock, _)| (end, blockers(lock)));
    Ok(able.chain([(End::LogOut, Vec::new())]).collect())
}

/// Ends the session, which its program at the login screen waits for.
pub async fn log_out(user: &Connection) -> zbus::Result<()> {
    UnitsProxy::new(user).await?.stop_unit(SESSION, "replace").await.map(drop)
}

/// Does what logind is for.
pub async fn end(system: &Connection, end: End) -> zbus::Result<()> {
    let logind = ManagerProxy::new(system).await?;
    match end {
        End::Suspend => logind.suspend(true).await,
        End::Restart => logind.reboot(true).await,
        End::PowerOff => logind.power_off(true).await,
        End::LogOut => Ok(()),
    }
}
