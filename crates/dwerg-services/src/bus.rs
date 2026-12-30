//! The two buses, with one connection to each for the whole shell.

use std::{
    iter,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use zbus::{Connection, connection::Builder, fdo::RequestNameFlags};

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

/// One of its own to the machine's, for what has to be somebody else there: BlueZ takes one agent from each.
pub(crate) async fn another_to_system() -> zbus::Result<Connection> {
    Builder::system()?.method_timeout(PATIENCE).build().await
}

/// One of its own that waits for as long as an answer takes: somebody types a password, or a firmware is written.
pub(crate) async fn patient_to_system() -> zbus::Result<Connection> {
    Builder::system()?.build().await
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

/// Has a name come to this connection when whoever has it ends, or at once when nobody does. Nobody can take it after that.
/// What is asked by the name can come before this returns, so everything that answers has to be there already.
pub(crate) async fn wait_for(bus: &Connection, name: &str) -> zbus::Result<()> {
    // The default takes the name from its owner, lets the next one take it from here, and does not wait.
    let flags = iter::empty::<RequestNameFlags>().collect();
    bus.request_name_with_flags(name, flags).await.map(drop)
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
pub fn name_of(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        zbus::Error::FDO(error) => zbus::DBusError::name(&**error).to_string(),
        zbus::Error::InputOutput(error) => error.kind().to_string(),
        _ => "it does not say what is wrong".into(),
    }
}
