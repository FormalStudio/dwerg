//! The machine turned off from the login screen, where no desktop leaves first and nobody can answer a question.

use super::session::ManagerProxy;
use crate::bus;

/// How it is turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    /// It starts again.
    Restart,
    /// It stays off.
    PowerOff,
}

impl Off {
    /// Whether that is allowed now, without asking anybody.
    pub async fn is_allowed(self) -> zbus::Result<bool> {
        let logind = ManagerProxy::new(&bus::system().await?).await?;
        let answer = match self {
            Self::Restart => logind.can_reboot().await?,
            Self::PowerOff => logind.can_power_off().await?,
        };
        Ok(answer == "yes")
    }

    /// Does it, unless something holds it up.
    pub async fn begin(self) -> zbus::Result<()> {
        let logind = ManagerProxy::new(&bus::system().await?).await?;
        match self {
            Self::Restart => logind.reboot(false).await,
            Self::PowerOff => logind.power_off(false).await,
        }
    }
}
