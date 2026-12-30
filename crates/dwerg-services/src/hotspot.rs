//! The machine as an access point: NetworkManager shares its connection with whoever joins, by one profile that is kept
//! from one time to the next.

use std::{io, time::Duration};

use async_io::Timer;
use dwerg_setup::wifi::activation::{self, NotBegun};
use fs_dbus::{Props, prop};
use futures_lite::{StreamExt, future};
use zbus::{Connection, MatchRule, message::Type, zvariant::OwnedObjectPath};
use zeroize::Zeroizing;

use crate::bus::{self, Again, owners};
use crate::network::{
    ACTIVE, DEVICE, PROFILE, ROOT, SAVED, SERVICE, SETTINGS, Settings, WIRELESS, call, is_refused, nothing, owner,
    properties, uuid, value,
};

mod stations;

/// The name of the profile, which says whose it is.
const PROFILE_NAME: &str = "Dwerg Hotspot";
const WIFI: &str = "802-11-wireless";
const SECURITY: &str = "802-11-wireless-security";
/// `NM_802_11_DEVICE_CAP_AP`.
const CAN_BE_ONE: u32 = 0x40;
/// How long [`start`] should wait: a card takes some seconds to change to it.
pub const PATIENCE: Duration = Duration::from_secs(45);
/// How often the clients are counted while somebody looks at them.
const COUNTED: Duration = Duration::from_secs(5);

/// How the password is proven.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protection {
    /// WPA2, which every device knows.
    #[default]
    Wpa2,
    /// WPA3, which older devices cannot join.
    Wpa3,
}

/// An access point to be.
#[derive(Clone, PartialEq, Eq)]
pub struct Hotspot {
    /// The name of its network.
    pub name: String,
    /// From 8 to 63 letters, digits and signs.
    pub password: Zeroizing<String>,
    /// How that is proven.
    pub protection: Protection,
}

impl std::fmt::Debug for Hotspot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hotspot").field("protection", &self.protection).finish_non_exhaustive()
    }
}

/// One that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    /// The name of its network.
    pub name: String,
    /// The wireless device that it is on.
    pub interface: String,
    /// How many devices have joined it. Nothing is a card that does not say.
    pub clients: Option<usize>,
}

/// Why there is no access point.
#[derive(Debug, thiserror::Error)]
pub enum HotspotError {
    /// The machine has no wireless device that NetworkManager runs.
    #[error("the machine has no wireless device")]
    NoWifi,
    /// The wireless device is off.
    #[error("the wireless device is off")]
    Off,
    /// The card can only join networks.
    #[error("the wireless card cannot be an access point")]
    NoAccessPoint,
    /// A name has from 1 to 32 bytes.
    #[error("the name is not valid")]
    Name,
    /// A password has from 8 to 63 letters, digits and signs.
    #[error("the password is not valid")]
    Password,
    /// The connection could not be shared, as without `dnsmasq`.
    #[error("the connection could not be shared")]
    Sharing,
    /// The user may not do this.
    #[error("the user may not share the connection")]
    Refused,
    /// It did not begin, for NetworkManager's reason.
    #[error("the access point did not begin ({0})")]
    Failed(u32),
    /// Nothing came of it in time.
    #[error("the access point did not begin in time")]
    Timeout,
    /// Anything else that the bus says.
    #[error("NetworkManager did not take it")]
    Bus(#[source] zbus::Error),
}

impl From<zbus::Error> for HotspotError {
    fn from(error: zbus::Error) -> Self {
        if is_refused(&error) { Self::Refused } else { Self::Bus(error) }
    }
}

struct Device {
    path: OwnedObjectPath,
    interface: String,
    /// The profile that it runs now, and what runs it.
    active: Option<OwnedObjectPath>,
}

/// The wireless devices that NetworkManager runs, and whether each can be an access point.
async fn devices(bus: &Connection) -> zbus::Result<Vec<(Device, bool)>> {
    let mut all = Vec::new();
    for path in call::<Vec<OwnedObjectPath>>(bus, ROOT, SERVICE, "GetDevices", &()).await? {
        // It can go meanwhile.
        let Ok(device) = properties(bus, &path, DEVICE).await else { continue };
        let is_run = prop::<u32>(&device, "State").is_some_and(|state| state > 10);
        if prop::<u32>(&device, "DeviceType") != Some(2) || !is_run {
            continue;
        }
        let wireless = properties(bus, &path, WIRELESS).await.unwrap_or_default();
        let can = prop::<u32>(&wireless, "WirelessCapabilities").unwrap_or_default() & CAN_BE_ONE != 0;
        let active = prop::<OwnedObjectPath>(&device, "ActiveConnection").filter(|path| path.as_str() != "/");
        all.push((Device { path, interface: prop(&device, "Interface").unwrap_or_default(), active }, can));
    }
    Ok(all)
}

async fn device(bus: &Connection) -> Result<Device, HotspotError> {
    let all = devices(bus).await?;
    if all.is_empty() {
        return Err(HotspotError::NoWifi);
    }
    let (device, _) = all.into_iter().find(|(_, can)| *can).ok_or(HotspotError::NoAccessPoint)?;
    let is_on = prop::<bool>(&properties(bus, ROOT, SERVICE).await?, "WirelessEnabled").unwrap_or_default();
    if is_on { Ok(device) } else { Err(HotspotError::Off) }
}

/// Whether the machine can be an access point now, for whoever offers it.
pub async fn check(bus: &Connection) -> Result<(), HotspotError> {
    device(bus).await.map(drop)
}

/// The profile of it, if there was one before.
async fn profile(bus: &Connection) -> zbus::Result<Option<(OwnedObjectPath, Settings)>> {
    for path in call::<Vec<OwnedObjectPath>>(bus, SETTINGS, SAVED, "ListConnections", &()).await? {
        // Another user's cannot be read.
        let Ok(all) = call::<Settings>(bus, &path, PROFILE, "GetSettings", &()).await else { continue };
        let text = |setting: &str, key: &str| all.get(setting).and_then(|of| prop::<String>(of, key));
        if text("connection", "id").as_deref() == Some(PROFILE_NAME) && text(WIFI, "mode").as_deref() == Some("ap") {
            return Ok(Some((path, all)));
        }
    }
    Ok(None)
}

/// The one of the last time, with its password where NetworkManager gives that.
pub async fn last(bus: &Connection) -> zbus::Result<Option<Hotspot>> {
    let Some((path, all)) = profile(bus).await? else { return Ok(None) };
    let secrets = call::<Settings>(bus, &path, PROFILE, "GetSecrets", &SECURITY).await.unwrap_or_default();
    let password = secrets.get(SECURITY).and_then(|of| prop::<String>(of, "psk")).unwrap_or_default();
    let management = all.get(SECURITY).and_then(|of| prop::<String>(of, "key-mgmt"));
    Ok(Some(Hotspot {
        name: name(&all),
        password: password.into(),
        protection: if management.as_deref() == Some("sae") { Protection::Wpa3 } else { Protection::Wpa2 },
    }))
}

fn name(all: &Settings) -> String {
    let ssid = all.get(WIFI).and_then(|of| prop::<Vec<u8>>(of, "ssid")).unwrap_or_default();
    String::from_utf8_lossy(&ssid).into_owned()
}

impl Hotspot {
    /// Whether it can be one.
    pub fn check(&self) -> Result<(), HotspotError> {
        let is_plain = self.password.bytes().all(|it| it == b' ' || it.is_ascii_graphic());
        match () {
            () if !(1..=32).contains(&self.name.len()) => Err(HotspotError::Name),
            () if !(8..=63).contains(&self.password.len()) || !is_plain => Err(HotspotError::Password),
            () => Ok(()),
        }
    }

    fn settings(&self, uuid: String) -> zbus::Result<Settings> {
        let of = |all: Vec<(&str, _)>| all.into_iter().map(|(key, value)| (key.to_owned(), value)).collect::<Props>();
        let mut connection = of(vec![
            ("id", value(PROFILE_NAME)?),
            ("uuid", value(uuid)?),
            ("type", value(WIFI)?),
            ("autoconnect", value(false)?),
        ]);
        if let Some(owner) = owner() {
            connection.insert("permissions".into(), value(vec![format!("user:{owner}:")])?);
        }
        let mut security = of(vec![
            ("proto", value(vec!["rsn"])?),
            ("pairwise", value(vec!["ccmp"])?),
            ("group", value(vec!["ccmp"])?),
            ("psk", value(self.password.as_str())?),
        ]);
        match self.protection {
            Protection::Wpa2 => _ = security.insert("key-mgmt".into(), value("wpa-psk")?),
            Protection::Wpa3 => {
                security.insert("key-mgmt".into(), value("sae")?);
                // WPA3 is not without protected frames.
                security.insert("pmf".into(), value(3_i32)?);
            }
        }
        Ok(Settings::from([
            ("connection".into(), connection),
            (WIFI.into(), of(vec![("ssid", value(self.name.as_bytes())?), ("mode", value("ap")?)])),
            (SECURITY.into(), security),
            ("ipv4".into(), of(vec![("method", value("shared")?)])),
            ("ipv6".into(), of(vec![("method", value("ignore")?)])),
        ]))
    }
}

/// Begins one, and returns once devices can join it. What the wireless device was joined to ends by that. One that has not
/// begun within `patience`, which is [`PATIENCE`], does not begin later either.
pub async fn start(bus: &Connection, hotspot: &Hotspot, patience: Duration) -> Result<(), HotspotError> {
    hotspot.check()?;
    let device = device(bus).await?;
    let path = match profile(bus).await? {
        Some((path, all)) => {
            let known = all.get("connection").and_then(|of| prop::<String>(of, "uuid"));
            let settings = hotspot.settings(known.map_or_else(uuid, Ok)?)?;
            call::<()>(bus, &path, PROFILE, "Update", &settings).await?;
            path
        }
        None => call(bus, SETTINGS, SAVED, "AddConnection", &hotspot.settings(uuid()?)?).await?,
    };
    let mut states = activation::states(bus, &device.path).await?;
    let active = (&path, &device.path, nothing());
    let active: OwnedObjectPath = call(bus, ROOT, SERVICE, "ActivateConnection", &active).await?;
    let begun = activation::follow(bus, &active, &mut states, patience, |_| ()).await;
    if begun.is_err() {
        activation::end(bus, &active).await.ok();
    }
    begun.map_err(|error| match error {
        NotBegun::Failed(18 | 19) => HotspotError::Sharing,
        NotBegun::Failed(why) => HotspotError::Failed(why),
        NotBegun::Timeout => HotspotError::Timeout,
        NotBegun::Bus(error) => error.into(),
    })
}

/// The one that runs, with the profile's active connection.
async fn running(bus: &Connection) -> zbus::Result<Option<(OwnedObjectPath, Running)>> {
    for (device, _) in devices(bus).await? {
        let Some(active) = device.active else { continue };
        let Ok(of) = properties(bus, &active, ACTIVE).await else { continue };
        let Some(saved) = prop::<OwnedObjectPath>(&of, "Connection") else { continue };
        let Ok(all) = call::<Settings>(bus, &saved, PROFILE, "GetSettings", &()).await else { continue };
        let is_one = all.get(WIFI).and_then(|of| prop::<String>(of, "mode")).as_deref() == Some("ap");
        if is_one && prop::<u32>(&of, "State") == Some(2) {
            return Ok(Some((active, Running { name: name(&all), interface: device.interface, clients: None })));
        }
    }
    Ok(None)
}

/// Ends the one that runs, whoever has begun it.
pub async fn stop(bus: &Connection) -> Result<(), HotspotError> {
    let Some((active, _)) = running(bus).await? else { return Ok(()) };
    Ok(call::<()>(bus, ROOT, SERVICE, "DeactivateConnection", &active).await?)
}

/// How many devices have joined the access point of a wireless device, by the kernel.
pub fn clients(interface: &str) -> io::Result<usize> {
    stations::count(interface)
}

/// Tells of the one that runs now, each time that it changes, and of how many have joined it. `count` is [`clients`]. It
/// wakes up now and then while one runs, so whoever shows it drops this when they do not.
pub async fn follow(
    bus: &Connection,
    count: impl Fn(&str) -> io::Result<usize> + Clone + Send + 'static,
    mut hear: impl FnMut(Option<Running>),
) -> zbus::Result<()> {
    // Those of the devices and those of what they run: either can be the last to say that it is there.
    let states = MatchRule::builder().msg_type(Type::Signal).sender(SERVICE)?.member("StateChanged")?.build();
    let mut changes = bus::hear(bus, [states, owners(SERVICE)?], Again::when(|_| true)).await?;
    let mut told = None;
    loop {
        // Without NetworkManager there is none.
        let mut now = running(bus).await.unwrap_or_default().map(|(_, running)| running);
        loop {
            if let Some(running) = &mut now {
                let (count, interface) = (count.clone(), running.interface.clone());
                running.clients = blocking::unblock(move || count(&interface)).await.ok();
            }
            if told.as_ref() != Some(&now) {
                told = Some(now.clone());
                hear(now.clone());
            }
            let changed = async { changes.next().await.map(|()| true) };
            let counts = async {
                match now {
                    Some(_) => Timer::after(COUNTED).await,
                    None => future::pending().await,
                };
                Some(false)
            };
            match future::or(changed, counts).await {
                None => return Ok(()),
                Some(true) => break,
                Some(false) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::bus::tests::{answer, flooded};
    use zbus::zvariant::Value;

    #[test]
    fn many_devices_that_change_hold_up_no_answer() {
        let at = |path: &'static str| OwnedObjectPath::try_from(path).unwrap();
        let answers = |call: &zbus::Message| {
            let (header, body) = (call.header(), call.body());
            match header.member().unwrap().as_str() {
                "GetDevices" => answer(call, &vec![at("/device")]),
                "GetSettings" => {
                    let wifi = HashMap::from([("mode", Value::from("ap")), ("ssid", Value::from(b"Boat".to_vec()))]);
                    answer(call, &HashMap::from([(WIFI, wifi)]))
                }
                _ => {
                    let of = body.deserialize::<&str>().unwrap();
                    let about = match of {
                        DEVICE => vec![
                            ("State", Value::from(100_u32)),
                            ("DeviceType", Value::from(2_u32)),
                            ("Interface", Value::from("wlan0")),
                            ("ActiveConnection", Value::from(at("/active").into_inner())),
                        ],
                        ACTIVE => vec![
                            ("Connection", Value::from(at("/profile").into_inner())),
                            ("State", Value::from(2_u32)),
                        ],
                        _ => Vec::new(),
                    };
                    answer(call, &about.into_iter().collect::<HashMap<_, _>>())
                }
            }
        };
        flooded(SERVICE, [ROOT, DEVICE, "StateChanged"], &(100_u32, 90_u32, 0_u32), answers, async |bus| {
            let (tells, told) = async_channel::unbounded();
            let follows = follow(bus, |_| Ok(0), |now| _ = tells.try_send(now));
            let now = future::or(async { follows.await.ok().and(None) }, async { told.recv().await.ok() }).await;
            let is = Running { name: "Boat".into(), interface: "wlan0".into(), clients: Some(0) };
            assert_eq!(now, Some(Some(is)));
        });
    }
}
