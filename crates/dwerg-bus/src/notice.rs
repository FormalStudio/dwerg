//! What the user has to know of the compositor. The bus is only connected to for as long as something is said there.

use std::{collections::HashMap, future};

use zbus::{Connection, connection::Builder, proxy, zvariant::Value};

use crate::{Facts, beside, connect, woken};

const METHOD_HANGS: [&str; 2] =
    ["Input Method Not Responding", "You can type without it. It comes back when it responds again."];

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

/// Says so whenever the input method does not answer. Never ends.
pub async fn serve(address: Option<&str>, facts: &Facts) {
    while woken(&facts.method_hangs).await.is_ok() {
        if let Err(error) = say(address, METHOD_HANGS).await {
            tracing::warn!("the user could not be told that the input method does not answer: {error}");
        }
    }
    future::pending().await
}

async fn say(address: Option<&str>, [title, text]: [&str; 2]) -> zbus::Result<()> {
    let bus = connect(address.map_or_else(Builder::session, Builder::address)).await?;
    beside(&bus, notify(&bus, title, text)).await
}

async fn notify(bus: &Connection, title: &str, text: &str) -> zbus::Result<()> {
    let to = NotificationsProxy::new(bus).await?;
    to.notify("Dwerg", 0, "input-keyboard-symbolic", title, text, &[], HashMap::new(), -1).await.map(drop)
}
