//! Whether the machine runs on battery.

use zbus::proxy::{Builder, CacheProperties};

/// Asks UPower. Where there is none, the machine has no battery.
pub async fn is_used() -> bool {
    let answers = async {
        let name = "org.freedesktop.UPower";
        let upower = Builder::<zbus::Proxy<'_>>::new(&crate::bus::system().await?)
            .destination(name)?
            .path("/org/freedesktop/UPower")?
            .interface(name)?
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        upower.get_property("OnBattery").await
    };
    answers.await.unwrap_or_default()
}
