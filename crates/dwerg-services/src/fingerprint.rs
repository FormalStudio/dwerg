//! The fingerprint reader as fprintd knows it. Whose finger it is, is PAM's to find out and not known here.

use std::time::Duration;

use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::{
    Proxy,
    fdo::PropertiesProxy,
    names::InterfaceName,
    proxy::{Builder, CacheProperties},
    zvariant::OwnedObjectPath,
};

const FPRINTD: &str = "net.reactivated.Fprint";
const MANAGER: &str = "net.reactivated.Fprint.Manager";
const DEVICE: &str = "net.reactivated.Fprint.Device";
const PATH: &str = "/net/reactivated/Fprint/Manager";
const TOUCHED: &str = "finger-present";
/// How fprintd says that it knows no finger of a user.
const NONE: &str = "net.reactivated.Fprint.Error.NoEnrolledPrints";

/// Something about the reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Its name.
    Name(String),
    /// Whether a finger is on it. Not every reader says so.
    Touched(bool),
}

/// The name of the reader that PAM uses, when it knows a finger of this user. It fails where there is no reader, and is
/// nothing when that is not known after so long.
pub async fn of_user(patience: Duration) -> Option<zbus::Result<Option<String>>> {
    let late = async {
        Timer::after(patience).await;
        None
    };
    future::or(async { Some(find().await) }, late).await
}

async fn find() -> zbus::Result<Option<String>> {
    let bus = crate::bus::system().await?;
    let manager = Proxy::new(&bus, FPRINTD, PATH, MANAGER).await?;
    let path: OwnedObjectPath = manager.call("GetDefaultDevice", &()).await?;
    let device: Proxy<'_> = Builder::new(&bus).destination(FPRINTD)?.path(path)?.interface(DEVICE)?.build().await?;
    // Without a name it is the caller, and nobody is asked who they are for that.
    match device.call::<_, _, Vec<String>>("ListEnrolledFingers", &"").await {
        Ok(fingers) if !fingers.is_empty() => Ok(Some(device.get_property("name").await?)),
        Ok(_) => Ok(None),
        Err(zbus::Error::MethodError(error, ..)) if error.as_str() == NONE => Ok(None),
        Err(error) => Err(error),
    }
}

/// Tells `hear` the name of the reader that PAM uses, and each time that a finger comes or goes. It fails where there is no
/// reader, and returns when the bus has gone.
pub async fn follow(mut hear: impl FnMut(Heard)) -> zbus::Result<()> {
    let bus = crate::bus::system().await?;
    let manager = Proxy::new(&bus, FPRINTD, PATH, MANAGER).await?;
    let path: OwnedObjectPath = manager.call("GetDefaultDevice", &()).await?;
    let device: PropertiesProxy<'_> =
        Builder::new(&bus).destination(FPRINTD)?.path(path)?.cache_properties(CacheProperties::No).build().await?;
    let mut changes = device.receive_properties_changed().await?;
    let name = device.get(InterfaceName::from_static_str_unchecked(DEVICE), "name").await?;
    hear(Heard::Name(name.try_into()?));
    while let Some(change) = changes.next().await {
        let touched =
            change.args().ok().and_then(|change| bool::try_from(change.changed_properties().get(TOUCHED)?).ok());
        touched.into_iter().for_each(|touched| hear(Heard::Touched(touched)));
    }
    Ok(())
}
