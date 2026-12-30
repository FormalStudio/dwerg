//! The colour profiles that colord has for the displays. It is only asked while it runs: without anybody who has given a
//! display a profile there is nothing to ask for.

use std::{collections::HashMap, path::PathBuf};

use futures_lite::{StreamExt, future, stream};
use zbus::{Connection, Proxy, proxy::CacheProperties, zvariant::OwnedObjectPath};

use crate::bus;

const COLORD: &str = "org.freedesktop.ColorManager";
const DEVICE: &str = "org.freedesktop.ColorManager.Device";

/// A display, by what its monitor and its connector say.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Display {
    /// The maker.
    pub maker: String,
    /// The model.
    pub model: String,
    /// The serial number, or nothing.
    pub serial: String,
    /// The connector, like `DP-1`.
    pub connector: String,
}

impl Display {
    /// The name under which GNOME has it there too, so that what the user has chosen in one desktop counts in the other.
    fn id(&self) -> String {
        let parts = [&self.maker, &self.model, &self.serial].into_iter().filter(|part| !part.is_empty());
        let id = parts.fold("xrandr".to_owned(), |id, part| id + "-" + part);
        if id == "xrandr" { format!("{id}-{}", self.connector) } else { id }
    }
}

async fn at(bus: &Connection, path: OwnedObjectPath, interface: &'static str) -> zbus::Result<Proxy<'static>> {
    let proxy = zbus::proxy::Builder::<Proxy<'static>>::new(bus).destination(COLORD)?.path(path)?;
    proxy.interface(interface)?.cache_properties(CacheProperties::No).build().await
}

/// What colord has for a display, which it is told of when it does not know it.
async fn device(manager: &Proxy<'_>, display: &Display) -> zbus::Result<OwnedObjectPath> {
    let id = display.id();
    if let Ok(found) = manager.call("FindDeviceById", &(&*id,)).await {
        return Ok(found);
    }
    let props = HashMap::from([
        ("Kind", "display"),
        ("Mode", "physical"),
        ("Colorspace", "rgb"),
        ("Vendor", &*display.maker),
        ("Model", &*display.model),
        ("Serial", &*display.serial),
        ("XRANDR_name", &*display.connector),
    ]);
    // It is forgotten with our connection, and what was chosen for it is not.
    manager.call("CreateDevice", &(&*id, "temp", props)).await
}

/// The file of the profile that comes first there.
async fn profile(bus: &Connection, device: &Proxy<'_>) -> zbus::Result<Option<PathBuf>> {
    let all: Vec<OwnedObjectPath> = device.get_property("Profiles").await?;
    let Some(first) = all.into_iter().next() else { return Ok(None) };
    let file: String = at(bus, first, "org.freedesktop.ColorManager.Profile").await?.get_property("Filename").await?;
    Ok(Some(file).filter(|file| !file.is_empty()).map(PathBuf::from))
}

/// Tells of the profile that each display has there, now and each time that it is another one, by its place in the list.
/// Until the bus ends.
pub async fn follow(
    bus: &Connection,
    displays: &[Display],
    mut hear: impl FnMut(usize, Option<PathBuf>),
) -> zbus::Result<()> {
    let manager = at(bus, OwnedObjectPath::try_from("/org/freedesktop/ColorManager")?, COLORD).await?;
    let mut comes = manager.receive_owner_changed().await?.map(|owner| owner.is_some());
    let mut is_there = zbus::fdo::DBusProxy::new(bus).await?.name_has_owner(COLORD.try_into()?).await?;
    let mut told = vec![None; displays.len()];
    loop {
        if is_there {
            let mut devices = Vec::new();
            for (index, display) in displays.iter().enumerate() {
                match device(&manager, display).await {
                    Ok(path) => devices.push((index, at(bus, path, DEVICE).await?)),
                    Err(error) => tracing::debug!("colord knows no such display: {}", bus::name_of(&error)),
                }
            }
            let mut changes = stream::pending::<usize>().boxed();
            for (index, device) in &devices {
                let index = *index;
                let of = device.receive_signal("Changed").await?.map(move |_| index);
                changes = stream::or(changes, of).boxed();
            }
            let mut next = devices.iter().map(|(index, _)| *index).collect::<Vec<_>>();
            loop {
                for index in next.drain(..) {
                    let Some((_, device)) = devices.iter().find(|(of, _)| *of == index) else { continue };
                    let now = profile(bus, device).await.unwrap_or_default();
                    if told[index] != now {
                        told[index].clone_from(&now);
                        hear(index, now);
                    }
                }
                let changed = async { changes.next().await.map(Ok) };
                match future::or(changed, async { comes.next().await.map(Err) }).await {
                    Some(Ok(index)) => next.push(index),
                    Some(Err(again)) => {
                        is_there = again;
                        break;
                    }
                    None => return Ok(()),
                }
            }
        } else {
            // What it has said counts until it says something else: it can end when it has nothing to do.
            match comes.next().await {
                Some(again) => is_there = again,
                None => return Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_has_the_name_that_gnome_gives_it() {
        let display = |maker: &str, model: &str, serial: &str| Display {
            maker: maker.into(),
            model: model.into(),
            serial: serial.into(),
            connector: "DP-1".into(),
        };
        assert_eq!(display("Dell Inc.", "U2720Q", "ABC").id(), "xrandr-Dell Inc.-U2720Q-ABC");
        assert_eq!(display("Dell Inc.", "U2720Q", "").id(), "xrandr-Dell Inc.-U2720Q");
        assert_eq!(display("", "", "").id(), "xrandr-DP-1");
    }
}
