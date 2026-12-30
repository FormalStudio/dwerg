//! The proxy that apps go through: read and written where all of them look, and followed there. Those that run take another
//! one at once.

use std::io;

pub use dwerg_settings::{Proxy, ProxyMistake, ProxyMode, ProxyServer, ProxyStore};
use futures_lite::StreamExt;
use zbus::{Connection, MatchRule, MessageStream, message::Type};

/// The proxy as it is now.
pub async fn read(store: &ProxyStore) -> io::Result<Proxy> {
    let store = store.clone();
    blocking::unblock(move || store.read()).await
}

/// Has apps use another one. What [`Proxy::check`] does not take is an error of the kind `InvalidInput`.
pub async fn write(store: &ProxyStore, proxy: Proxy) -> io::Result<()> {
    let store = store.clone();
    blocking::unblock(move || store.write(&proxy)).await
}

/// Tells of it now and each time that anybody changes it, for as long as the user's bus is there.
pub async fn follow(bus: &Connection, store: &ProxyStore, mut hear: impl FnMut(Proxy)) -> zbus::Result<()> {
    let rule = MatchRule::builder().msg_type(Type::Signal).interface("ca.desrt.dconf.Writer")?.member("Notify")?;
    let rule = rule.path("/ca/desrt/dconf/Writer/user")?.build();
    let mut changes = MessageStream::for_match_rule(rule, bus, None).await?;
    let mut told = None;
    loop {
        match read(store).await {
            Ok(now) if told.as_ref() != Some(&now) => {
                told = Some(now.clone());
                hear(now);
            }
            Ok(_) => {}
            Err(error) => tracing::warn!("the proxy is not known: {error}"),
        }
        loop {
            let Some(change) = changes.next().await else { return Ok(()) };
            let body = change?.body();
            let change = body.deserialize::<(String, Vec<String>, String)>();
            if change.is_ok_and(|(start, ends, _)| ProxyStore::is_about(&start, &ends)) {
                break;
            }
        }
    }
}
