//! The fingerprint reader as fprintd knows it. Whose finger it is, is PAM's to find out and not known here.

use futures_lite::StreamExt;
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

/// Something about the reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Its name.
    Name(String),
    /// Whether a finger is on it. Not every reader says so.
    Touched(bool),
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
