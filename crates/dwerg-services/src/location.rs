//! Where the machine is, by GeoClue, and the time zone there.

use std::path::Path;

use futures_lite::{StreamExt, future};
use zbus::{Connection, Proxy, proxy::CacheProperties, zvariant::OwnedObjectPath};

use crate::bus;

const GEOCLUE: &str = "org.freedesktop.GeoClue2";

/// What GeoClue knows us by. `packaging/geoclue` allows it, so that no program has to ask the user.
const ID: &str = "dwerg";

/// GeoClue's number for a city, which is as much as the sun and a time zone need.
const CITY: u32 = 4;

/// How many metres it is until it tells of another place.
const FAR: u32 = 20_000;

/// Where the system has its zone.
pub const ZONE: &str = "/etc/localtime";

/// Where the zones are.
pub const ZONES: &str = "/usr/share/zoneinfo";

/// Somewhere on the earth, in degrees to the north and to the east.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// From -90 to 90.
    pub latitude: f64,
    /// From -180 to 180.
    pub longitude: f64,
}

/// Tells of where the machine is now and each time that it is somewhere else, until GeoClue ends. An error where
/// nobody can say it, or may.
pub async fn follow(bus: &Connection, mut hear: impl FnMut(Place)) -> zbus::Result<()> {
    let of = async |path: OwnedObjectPath, interface: &'static str| {
        let proxy = zbus::proxy::Builder::<Proxy<'static>>::new(bus).destination(GEOCLUE)?.path(path)?;
        proxy.interface(interface)?.cache_properties(CacheProperties::No).build().await
    };
    let manager = OwnedObjectPath::try_from("/org/freedesktop/GeoClue2/Manager")?;
    let manager = of(manager, "org.freedesktop.GeoClue2.Manager").await?;
    let client: OwnedObjectPath = manager.call("CreateClient", &()).await?;
    let client = Client { manager, client: of(client, "org.freedesktop.GeoClue2.Client").await? };
    client.client.set_property("DesktopId", ID).await?;
    client.client.set_property("RequestedAccuracyLevel", CITY).await?;
    client.client.set_property("DistanceThreshold", FAR).await?;
    let mut moves = client.client.receive_signal("LocationUpdated").await?;
    client.client.call::<_, _, ()>("Start", &()).await?;
    let mut leaves = client.manager.receive_owner_changed().await?;
    let mut next = async || future::or(async { moves.next().await }, async { leaves.next().await.and(None) }).await;
    // A new one knows of no client of the old one's.
    while let Some(moved) = next().await {
        let (_, to): (OwnedObjectPath, OwnedObjectPath) = moved.body().deserialize()?;
        let place = of(to, "org.freedesktop.GeoClue2.Location").await?;
        let (latitude, longitude) = (place.get_property("Latitude").await?, place.get_property("Longitude").await?);
        hear(Place { latitude, longitude });
    }
    Ok(())
}

/// GeoClue uses the network for as long as one is there, so it goes also when nobody waits for the end of [`follow`].
struct Client {
    manager: Proxy<'static>,
    client: Proxy<'static>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let (manager, path) = (self.manager.clone(), self.client.path().to_owned());
        blocking::unblock(move || {
            if let Err(error) = async_io::block_on(manager.call::<_, _, ()>("DeleteClient", &(path,))) {
                tracing::debug!("GeoClue keeps looking: {}", bus::name_of(&error));
            }
        })
        .detach();
    }
}

/// The time zone of a place, by its name. This reads files.
///
/// The one place that knows who works that out.
pub fn zone_at(place: Place) -> Option<String> {
    let place = dwerg_setup::Place { latitude: place.latitude as f32, longitude: place.longitude as f32 };
    let zones = dwerg_setup::Zones::read().inspect_err(|error| tracing::warn!(%error, "no list of time zones")).ok()?;
    zones.at(place).map(|zone| zone.name.clone())
}

/// About where the machine is by its time zone, for as long as nobody knows it better: the city that the zone is named
/// after. `zone` is a link like [`ZONE`], and `zones` a folder like [`ZONES`].
pub fn place_of_zone(zone: &Path, zones: &Path) -> Option<Place> {
    let target = std::fs::read_link(zone).ok()?;
    let name = target.to_str()?.split_once("zoneinfo/")?.1;
    let zones = dwerg_setup::Zones::read_from(zones).ok()?;
    let place = zones.named(name)?.place;
    Some(Place { latitude: place.latitude.into(), longitude: place.longitude.into() })
}

/// Sets the machine's time zone, unless it is this one. Says whether it was another one.
pub async fn set_zone(bus: &Connection, zone: &str) -> zbus::Result<bool> {
    let name = "org.freedesktop.timedate1";
    let clock = zbus::proxy::Builder::<Proxy<'_>>::new(bus).destination(name)?.path("/org/freedesktop/timedate1")?;
    let clock = clock.interface(name)?.cache_properties(CacheProperties::No).build().await?;
    if clock.get_property::<String>("Timezone").await? == zone {
        return Ok(false);
    }
    // Nobody has asked for this now, so polkit is not to ask the user for a password.
    clock.call::<_, _, ()>("SetTimezone", &(zone, false)).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_says_about_where_the_machine_is() {
        let folder = tempfile::tempdir().unwrap();
        let link = |to: &str| {
            let file = folder.path().join(to.replace('/', "-"));
            std::os::unix::fs::symlink(to, &file).unwrap();
            place_of_zone(&file, Path::new(ZONES))
        };
        let place = link("../usr/share/zoneinfo/Europe/Madrid").unwrap();
        assert!((place.latitude - 40.4).abs() < 0.1 && (place.longitude + 3.7).abs() < 0.1, "{place:?}");
        assert_eq!(link("/usr/share/zoneinfo/Etc/UTC"), None);
        assert_eq!(link("/somewhere/else"), None);
        assert_eq!(place_of_zone(&folder.path().join("nothing"), Path::new(ZONES)), None);
    }

    #[test]
    fn the_zone_of_a_place_is_that_of_its_country() {
        let zone = |latitude, longitude| zone_at(Place { latitude, longitude });
        assert_eq!(zone(42.24, -8.72).as_deref(), Some("Europe/Madrid"), "Vigo, which is nearer to Lisbon");
        assert_eq!(zone(28.12, -15.44).as_deref(), Some("Atlantic/Canary"));
        assert_eq!(zone(40.71, -74.01).as_deref(), Some("America/New_York"));
    }
}
