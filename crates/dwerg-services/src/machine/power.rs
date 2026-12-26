//! The battery, the light behind the keys and the power profile, as UPower and power-profiles-daemon have them.

use std::time::Duration;

use fs_upower::{DeviceState, PowerProfiles, Snapshot, UPower};
pub use fs_upower::{Profile, ProfilesState};
use futures_lite::StreamExt;
use zbus::{Connection, Proxy, proxy::CacheProperties};

use crate::bus;

/// The batteries of this machine as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// In percent.
    pub charge: u8,
    /// What it does.
    pub flow: Flow,
}

/// What a battery does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// The machine runs on it, for so long still when that is known.
    Out(Option<Duration>),
    /// It is charged, and full after so long when that is known.
    In(Option<Duration>),
    /// It is plugged in and not charged any further.
    Rests,
    /// It is full.
    Full,
}

fn battery(of: &Snapshot) -> Option<Battery> {
    let display = Some(&of.display).filter(|display| display.is_present && display.is_laptop_battery())?;
    // The estimates change with every reading, and are shown to the minute.
    let minutes = |time: Option<Duration>| time.map(|time| Duration::from_secs(time.as_secs() / 60 * 60));
    let flow = match display.state {
        DeviceState::Charging => Flow::In(minutes(display.time_to_full)),
        DeviceState::FullyCharged => Flow::Full,
        DeviceState::PendingCharge => Flow::Rests,
        _ if of.on_battery => Flow::Out(minutes(display.time_to_empty)),
        _ => Flow::Rests,
    };
    Some(Battery { charge: display.percentage.rounded().clamp(0, 100) as u8, flow })
}

/// Tells of the battery now and each time that it is another one, until the bus ends. Nothing is what a machine without one
/// has, or one without UPower.
pub async fn follow_battery(bus: &Connection, mut hear: impl FnMut(Option<Battery>)) -> zbus::Result<()> {
    bus::start(bus, "org.freedesktop.UPower").await;
    let mut changes = std::pin::pin!(UPower::connect(bus).await?.changes());
    let mut told = None;
    while let Some(now) = changes.next().await {
        let now = now.as_ref().and_then(battery);
        if told != Some(now) {
            told = Some(now);
            hear(now);
        }
    }
    Ok(())
}

/// The same for the profiles, of which there are none without their daemon.
pub async fn follow_profiles(bus: &Connection, mut hear: impl FnMut(Option<ProfilesState>)) -> zbus::Result<()> {
    bus::start(bus, "org.freedesktop.UPower.PowerProfiles").await;
    let mut changes = std::pin::pin!(PowerProfiles::connect(bus).await?.changes());
    while let Some(now) = changes.next().await {
        hear(now);
    }
    Ok(())
}

/// How bright the light behind the keys is, in its own steps from 0 for off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    /// Now.
    pub now: u32,
    /// At most.
    pub most: u32,
}

impl Keys {
    /// A twentieth further, or one step where there are few.
    pub fn step(self, up: bool) -> u32 {
        let step = (self.most / 20).max(1);
        if up { self.now.saturating_add(step).min(self.most) } else { self.now.saturating_sub(step) }
    }

    /// The same from 0 to 1.
    pub fn share(self) -> f64 {
        f64::from(self.now) / f64::from(self.most.max(1))
    }
}

async fn keys(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    let light = zbus::proxy::Builder::new(bus).destination("org.freedesktop.UPower")?;
    let light = light.path("/org/freedesktop/UPower/KbdBacklight")?.interface("org.freedesktop.UPower.KbdBacklight")?;
    light.cache_properties(CacheProperties::No).build().await
}

/// Tells of the light behind the keys now and each time that it changes, until the bus ends. Nothing without one.
pub async fn follow_keys(bus: &Connection, mut hear: impl FnMut(Option<Keys>)) -> zbus::Result<()> {
    bus::start(bus, "org.freedesktop.UPower").await;
    let light = keys(bus).await?;
    let mut changes = light.receive_signal("BrightnessChanged").await?;
    let ask = async |what: &str| light.call::<_, _, i32>(what, &()).await.map(|it| u32::try_from(it).unwrap_or(0));
    let most = match ask("GetMaxBrightness").await {
        Ok(most) if most > 0 => most,
        Ok(_) | Err(zbus::Error::MethodError(..)) => return Ok(()),
        Err(error) => return Err(error),
    };
    hear(Some(Keys { now: ask("GetBrightness").await?.min(most), most }));
    while let Some(change) = changes.next().await {
        let now: i32 = change.body().deserialize()?;
        hear(Some(Keys { now: u32::try_from(now).unwrap_or(0).min(most), most }));
    }
    Ok(())
}

/// Makes the light behind the keys this bright.
pub async fn set_keys(bus: &Connection, to: u32) -> zbus::Result<()> {
    keys(bus).await?.call("SetBrightness", &(i32::try_from(to).unwrap_or(i32::MAX),)).await
}

/// Has the machine run by this profile.
pub async fn set_profile(bus: &Connection, to: Profile) -> zbus::Result<()> {
    PowerProfiles::connect(bus).await?.set_active(to).await
}
