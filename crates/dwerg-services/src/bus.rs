//! The two buses, with one connection to each for the whole shell.

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use zbus::{Connection, connection::Builder};

/// How long somebody on a bus may take, which is the limit that D-Bus itself has.
const PATIENCE: Duration = Duration::from_secs(25);

type Kept = Mutex<Option<Connection>>;

/// The user's.
pub async fn session() -> zbus::Result<Connection> {
    static BUS: Kept = Mutex::new(None);
    kept(&BUS, Builder::session).await
}

/// The machine's.
pub async fn system() -> zbus::Result<Connection> {
    static BUS: Kept = Mutex::new(None);
    kept(&BUS, Builder::system).await
}

/// The connection there is for as long as it holds, and then another one.
async fn kept(bus: &Kept, new: fn() -> zbus::Result<Builder<'static>>) -> zbus::Result<Connection> {
    let kept = || bus.lock().unwrap_or_else(PoisonError::into_inner);
    let there = kept().clone();
    if let Some(bus) = there {
        // Only a call says that the bus has gone.
        let answers = async { zbus::fdo::DBusProxy::new(&bus).await?.get_id().await };
        if answers.await.is_ok() {
            return Ok(bus);
        }
        *kept() = None;
    }
    let new = new()?.method_timeout(PATIENCE).build().await?;
    Ok(kept().get_or_insert(new).clone())
}

/// Has the bus start a service that nobody has asked for yet. Without one there is nobody to follow, which is no mistake.
pub(crate) async fn start(bus: &Connection, name: &str) {
    let started = async {
        let bus = zbus::fdo::DBusProxy::new(bus).await?;
        bus.start_service_by_name(name.try_into()?, 0).await?;
        zbus::Result::Ok(())
    };
    if let Err(error) = started.await {
        tracing::debug!("{name} is not started: {}", name_of(&error));
    }
}

/// What may be written down of an error. The rest is somebody's text, which can have the name of a network in it.
pub(crate) fn name_of(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        zbus::Error::FDO(error) => zbus::DBusError::name(&**error).to_string(),
        zbus::Error::InputOutput(error) => error.kind().to_string(),
        _ => "it does not say what is wrong".into(),
    }
}
