//! A connection that NetworkManager was asked to begin. A device tells how far it is with whatever it runs, which can be
//! somebody else's by now, so it is the connection itself that says how this one does.

use std::{collections::HashMap, time::Duration};

use async_io::Timer;
use futures_lite::{StreamExt, future};
use serde::{Serialize, de::DeserializeOwned};
use zbus::{
    Connection, MatchRule, MessageStream,
    message::Type,
    zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type as Signature},
};

pub(super) const SERVICE: &str = "org.freedesktop.NetworkManager";
pub(super) const ROOT: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";

/// Why a connection has not begun.
#[derive(Debug, thiserror::Error)]
pub enum NotBegun {
    /// NetworkManager gave up, for this reason of `NMDeviceStateReason`. It is 0 or that of the other one where another
    /// connection has taken the device.
    #[error("the connection has failed ({0})")]
    Failed(u32),
    /// Nothing came of it in time.
    #[error("the connection has not begun in time")]
    Timeout,
    /// The bus does not say.
    #[error("NetworkManager does not answer")]
    Bus(#[from] zbus::Error),
}

pub(super) async fn call<T: DeserializeOwned + Signature>(
    bus: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl Serialize + DynamicType),
) -> zbus::Result<T> {
    bus.call_method(Some(SERVICE), path, Some(interface), method, body).await?.body().deserialize()
}

/// What a device tells of how far it is. It has to be listened to before the connection is asked for.
pub async fn states(bus: &Connection, device: &OwnedObjectPath) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(SERVICE)?.path(device.clone())?;
    MessageStream::for_match_rule(rule.interface(DEVICE)?.member("StateChanged")?.build(), bus, None).await
}

/// Follows a connection until it is there. `tell` hears each `NMDeviceState` of its device. One that is late is not ended
/// by this, which [`end`] does.
pub async fn follow(
    bus: &Connection,
    active: &OwnedObjectPath,
    states: &mut MessageStream,
    patience: Duration,
    mut tell: impl FnMut(u32),
) -> Result<(), NotBegun> {
    let begins = async {
        let mut failed = None;
        while let Some(message) = states.next().await {
            let Ok((state, _, why)) = message?.body().deserialize::<(u32, u32, u32)>() else { continue };
            tell(state);
            let is_on_its_way = (40..100).contains(&state);
            match state {
                120 => failed = Some(why),
                _ if is_on_its_way => failed = None,
                _ => {}
            }
            match state_of(bus, active).await? {
                Some(2) => return Ok(()),
                Some(0 | 1) => {}
                // What has ended it is still to be told.
                _ if is_on_its_way => {}
                _ => return Err(NotBegun::Failed(failed.unwrap_or(why))),
            }
        }
        Err(NotBegun::Bus(zbus::Error::Failure("the bus has gone".into())))
    };
    let late = async {
        Timer::after(patience).await;
        Err(NotBegun::Timeout)
    };
    future::or(begins, late).await
}

/// Its `NMActiveConnectionState`, or nothing once it is gone.
async fn state_of(bus: &Connection, active: &OwnedObjectPath) -> zbus::Result<Option<u32>> {
    let all = call::<HashMap<String, OwnedValue>>(bus, active, "org.freedesktop.DBus.Properties", "GetAll", &ACTIVE);
    match all.await {
        Ok(all) => Ok(all.get("State").and_then(|state| u32::try_from(state).ok())),
        Err(zbus::Error::MethodError(..)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Ends a connection, whether it is there or on its way.
pub async fn end(bus: &Connection, active: &OwnedObjectPath) -> zbus::Result<()> {
    unless_gone(call(bus, ROOT, SERVICE, "DeactivateConnection", active).await)
}

/// What is over already needs no end.
pub(super) fn unless_gone(done: zbus::Result<()>) -> zbus::Result<()> {
    match done {
        Err(zbus::Error::MethodError(name, ..))
            if [".ConnectionNotActive", ".UnknownObject", ".UnknownMethod"].iter().any(|end| name.ends_with(end)) =>
        {
            Ok(())
        }
        done => done,
    }
}
