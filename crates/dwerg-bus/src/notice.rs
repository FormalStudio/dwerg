//! What the user has to know of the compositor. The bus is only connected to for as long as something is said there.

use std::{collections::HashMap, future};

use async_io::Async;
use rustix::fd::OwnedFd;
use zbus::{Connection, connection::Builder, proxy, zvariant::Value};

use crate::{Facts, beside, connect, first, woken, words};

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        title: &str,
        text: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        for_ms: i32,
    ) -> zbus::Result<u32>;
}

/// A service that stops answering must not keep the compositor from trying to end the session again.
pub async fn serve<'a>(place: impl Fn() -> zbus::Result<Builder<'a>>, facts: &Facts) {
    let tell = async |when: &Async<OwnedFd>, icon: &str, message: [&str; 2]| {
        while woken(when).await.is_ok() {
            if let Err(error) = say(place(), icon, message).await {
                tracing::warn!("the user could not be told: {error}");
            }
        }
        future::pending().await
    };
    let typing = tell(&facts.method_hangs, "input-keyboard-symbolic", words::METHOD_HANGS);
    let restart = tell(&facts.restart_refused, "system-reboot-symbolic", words::RESTART_REFUSED);
    let power = tell(&facts.power_off_refused, "system-shutdown-symbolic", words::POWER_OFF_REFUSED);
    first(typing, first(restart, power)).await
}

async fn say(place: zbus::Result<Builder<'_>>, icon: &str, [title, text]: [&str; 2]) -> zbus::Result<()> {
    let bus = connect(place).await?;
    beside(&bus, notify(&bus, icon, title, text)).await
}

async fn notify(bus: &Connection, icon: &str, title: &str, text: &str) -> zbus::Result<()> {
    let to = NotificationsProxy::new(bus).await?;
    to.notify("Dwerg", 0, icon, title, text, &[], HashMap::new(), -1).await.map(drop)
}
