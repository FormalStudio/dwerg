//! What says that somebody can see where the user is, and whether the machine says itself that it is seen or heard. The
//! camera and the microphone are in [`Sound`](crate::audio::Sound), as PipeWire has both.

use std::{fs, path::Path};

use futures_lite::{StreamExt, future::or};
use zbus::{
    fdo::{DBusProxy, PropertiesProxy},
    names::InterfaceName,
    proxy::{Builder, CacheProperties},
};

const GEOCLUE: &str = "org.freedesktop.GeoClue2";
const MANAGER: &str = "org.freedesktop.GeoClue2.Manager";
const PATH: &str = "/org/freedesktop/GeoClue2/Manager";

/// Where the kernel lists the displays.
pub const DISPLAYS: &str = "/sys/class/drm";

/// Tells `hear` whether an app is told where the machine is, now and with every change. It never starts what tells them. It
/// returns when the bus has gone.
pub async fn follow_location(mut hear: impl FnMut(bool)) -> zbus::Result<()> {
    enum Told {
        Owner(bool),
        Used(Option<bool>),
    }
    let bus = crate::bus::system().await?;
    let manager: PropertiesProxy<'_> =
        Builder::new(&bus).destination(GEOCLUE)?.path(PATH)?.cache_properties(CacheProperties::No).build().await?;
    let mut owners = manager.inner().receive_owner_changed().await?;
    let mut changes = manager.receive_properties_changed().await?;
    let is_used = async || {
        let used = manager.get(InterfaceName::from_static_str_unchecked(MANAGER), "InUse").await;
        used.is_ok_and(|used| bool::try_from(used).unwrap_or_default())
    };
    let mut last = DBusProxy::new(&bus).await?.name_has_owner(GEOCLUE.try_into()?).await? && is_used().await;
    hear(last);
    loop {
        let owner = async { owners.next().await.map(|owner| Told::Owner(owner.is_some())) };
        let change = async {
            let change = changes.next().await?;
            let used =
                change.args().ok().and_then(|change| bool::try_from(change.changed_properties().get("InUse")?).ok());
            Some(Told::Used(used))
        };
        let now = match or(owner, change).await {
            Some(Told::Owner(is_there)) => is_there && is_used().await,
            Some(Told::Used(used)) => used.unwrap_or(last),
            None => return Ok(()),
        };
        if std::mem::replace(&mut last, now) != now {
            hear(now);
        }
    }
}

/// Whether the kernel draws a light into the picture of the built-in display while the camera or the microphone is used, as
/// it does on a MacBook. `displays` is [`DISPLAYS`].
pub fn has_own_light(displays: &Path) -> bool {
    let all = fs::read_dir(displays).into_iter().flatten().flatten();
    all.filter(|display| display.file_name().to_string_lossy().ends_with("-eDP-1"))
        .any(|display| display.path().join("capture_indicator").exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_light_of_the_built_in_display_counts() {
        let displays = tempfile::tempdir().unwrap();
        let has = |display: &str| fs::create_dir_all(displays.path().join(display)).unwrap();
        has("card1-eDP-1");
        has("card1-DP-1/capture_indicator");
        assert!(!has_own_light(displays.path()));
        has("card1-eDP-1/capture_indicator");
        assert!(has_own_light(displays.path()));
        assert!(!has_own_light(&displays.path().join("nothing")));
    }
}
