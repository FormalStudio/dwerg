//! The machine's end: logind restarts it or turns it off.

use zbus::Connection;

use crate::bus;

/// How it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// It starts again.
    Restart,
    /// It is turned off.
    PowerOff,
}

impl End {
    /// Whether that is allowed now, without asking anybody.
    pub async fn is_allowed(self) -> zbus::Result<bool> {
        let method = match self {
            Self::Restart => "CanReboot",
            Self::PowerOff => "CanPowerOff",
        };
        let answer = call(&bus::system().await?, method, &()).await?;
        Ok(answer.body().deserialize::<String>()? == "yes")
    }

    /// Does it, unless something holds it up.
    pub async fn begin(self) -> zbus::Result<()> {
        let method = match self {
            Self::Restart => "Reboot",
            Self::PowerOff => "PowerOff",
        };
        // Without a question to anybody.
        call(&bus::system().await?, method, &false).await.map(|_| ())
    }
}

async fn call(
    bus: &Connection,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType + Sync),
) -> zbus::Result<zbus::Message> {
    let (name, path) = ("org.freedesktop.login1", "/org/freedesktop/login1");
    bus.call_method(Some(name), path, Some("org.freedesktop.login1.Manager"), method, body).await
}
