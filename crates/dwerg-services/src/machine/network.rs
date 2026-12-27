//! The networks that the machine can be on, by NetworkManager. The name of a network says where somebody is, and so neither
//! that nor an error that can hold it goes into a log: [`Failure`] says what may.

use std::{collections::HashMap, time::Duration};

use fs_dbus::{Watched, watch};
use fs_network::ConnectError;
pub use fs_network::{
    ConnectionState, Device, DeviceKind, Link, NetworkManager, Security, SignalStrength, Snapshot, WifiNetwork,
};
use futures_lite::StreamExt;
use zbus::{
    Connection, MatchRule, Message,
    message::Type,
    proxy,
    proxy::CacheProperties,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";

/// Why a network was not joined, or a device not paired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// It wants a password, and there is none for it.
    Password,
    /// The password was wrong.
    WrongPassword,
    /// It wants a name as well as a password, or a certificate.
    Enterprise,
    /// The code of a device was wrong, or the device said no.
    WrongCode,
    /// The user has ended it, here or on the device. There is nothing to say.
    Ended,
    /// Something else.
    Other,
}

/// Joins a network by its name: with this password, or with what is known of it.
pub async fn join(bus: &Connection, network: &WifiNetwork, password: Option<&str>) -> Result<(), Failure> {
    if !network.known && network.security.is_enterprise() {
        return Err(Failure::Enterprise);
    }
    let joined = async {
        // What is saved belongs to this user, who may save nothing for all without an administrator's password.
        let manager = NetworkManager::connect(bus, std::env::var("USER").ok()).await?;
        match password {
            Some(password) => manager.connect_psk(&network.ssid, password).await,
            None => manager.connect_saved(&network.ssid).await,
        }
    };
    joined.await.map_err(|error| match error {
        ConnectError::SecretsRequired => Failure::Password,
        ConnectError::WrongPassword => Failure::WrongPassword,
        ConnectError::Failed(why) => {
            tracing::warn!("a wireless network is not joined: {why:?}");
            Failure::Other
        }
        ConnectError::Timeout => {
            tracing::warn!("a wireless network is not joined in time");
            Failure::Other
        }
        _ => Failure::Other,
    })
}

/// Turns the wireless network on or off.
pub async fn set_wireless(bus: &Connection, on: bool) -> zbus::Result<()> {
    NetworkManager::connect(bus, None).await?.set_wifi_enabled(on).await
}

/// Has every wireless device look for networks.
pub async fn scan(bus: &Connection) -> zbus::Result<()> {
    NetworkManager::connect(bus, None).await?.request_scan().await
}

/// Leaves a network that is in use.
pub async fn leave(bus: &Connection, network: &WifiNetwork) -> zbus::Result<()> {
    NetworkManager::connect(bus, None).await?.disconnect(&network.ssid).await.map(drop)
}

/// Forgets what is saved of a network. NetworkManager leaves it by that where it is in use.
pub async fn forget(bus: &Connection, network: &WifiNetwork) -> zbus::Result<()> {
    NetworkManager::connect(bus, None).await?.forget(&network.ssid).await.map(drop)
}

/// Has a wired device join what it is plugged into, or leave it.
pub async fn use_wired(bus: &Connection, device: &str, on: bool) -> zbus::Result<()> {
    let manager = NetworkManager::connect(bus, None).await?;
    if on { manager.connect_wired(device).await } else { manager.disconnect_wired(device).await }
}

/// Whether a password for it can be one: WPA takes from 8 to 63 characters, or the key itself in 64 digits.
pub fn can_be_password(security: Security, password: &str) -> bool {
    match security {
        Security::Wep => matches!(password.len(), 5 | 10 | 13 | 26),
        Security::Sae => !password.is_empty(),
        _ => {
            (8..=63).contains(&password.len())
                || password.len() == 64 && password.bytes().all(|it| it.is_ascii_hexdigit())
        }
    }
}

/// Tells of the devices and the networks in reach now and each time that they change. Nothing is what a machine without
/// NetworkManager has.
pub async fn follow(bus: &Connection, mut hear: impl FnMut(Option<Snapshot>)) -> zbus::Result<()> {
    let mut changes = std::pin::pin!(NetworkManager::connect(bus, None).await?.changes());
    while let Some(now) = changes.next().await {
        hear(now);
    }
    Ok(())
}

/// A private network that the user has set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tunnel {
    /// What NetworkManager has for it.
    pub path: OwnedObjectPath,
    /// The user's name for it.
    pub name: String,
    /// Whether it is in use.
    pub state: ConnectionState,
    /// What ends it, while it is.
    active: Option<OwnedObjectPath>,
}

#[proxy(
    interface = "org.freedesktop.NetworkManager",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager",
    gen_blocking = false
)]
trait Manager {
    fn activate_connection(
        &self,
        connection: &ObjectPath<'_>,
        device: &ObjectPath<'_>,
        object: &ObjectPath<'_>,
    ) -> zbus::Result<OwnedObjectPath>;
    fn deactivate_connection(&self, active: &ObjectPath<'_>) -> zbus::Result<()>;
    #[zbus(property)]
    fn active_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

#[proxy(
    interface = "org.freedesktop.NetworkManager.Settings",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager/Settings",
    gen_blocking = false
)]
trait Saved {
    fn list_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

#[proxy(
    interface = "org.freedesktop.NetworkManager.Settings.Connection",
    default_service = "org.freedesktop.NetworkManager",
    gen_blocking = false
)]
trait Profile {
    fn get_settings(&self) -> zbus::Result<Settings>;
}

#[proxy(
    interface = "org.freedesktop.NetworkManager.Connection.Active",
    default_service = "org.freedesktop.NetworkManager",
    gen_blocking = false
)]
trait Active {
    #[zbus(property)]
    fn connection(&self) -> zbus::Result<OwnedObjectPath>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
}

/// The kinds of a profile that are tunnels.
const TUNNELS: [&str; 2] = ["vpn", "wireguard"];

/// Tells of the user's tunnels now and each time that they change, by their names.
pub async fn follow_tunnels(bus: &Connection, mut hear: impl FnMut(Vec<Tunnel>)) -> zbus::Result<()> {
    let mut changes = std::pin::pin!(watch(bus.clone(), Tunnels(bus.clone())));
    while let Some(now) = changes.next().await {
        hear(now.unwrap_or_default());
    }
    Ok(())
}

/// Has one begin or end.
pub async fn use_tunnel(bus: &Connection, tunnel: &Tunnel, on: bool) -> zbus::Result<()> {
    let manager = ManagerProxy::new(bus).await?;
    match (&tunnel.active, on) {
        (None, true) => {
            let any = ObjectPath::try_from("/")?;
            manager.activate_connection(&tunnel.path, &any, &any).await.map(drop)
        }
        (Some(active), false) => manager.deactivate_connection(active).await,
        _ => Ok(()),
    }
}

struct Tunnels(Connection);

impl Tunnels {
    async fn name(&self, path: &OwnedObjectPath) -> zbus::Result<Option<String>> {
        let profile = ProfileProxy::builder(&self.0).path(path)?.cache_properties(CacheProperties::No).build().await?;
        let mut settings = profile.get_settings().await?;
        let mut text = |name| String::try_from(settings.get_mut("connection")?.remove(name)?).ok();
        let is_one = text("type").is_some_and(|kind| TUNNELS.contains(&&*kind));
        Ok(if is_one { text("id") } else { None })
    }

    async fn active(&self) -> zbus::Result<HashMap<OwnedObjectPath, (OwnedObjectPath, ConnectionState)>> {
        let manager = ManagerProxy::builder(&self.0).cache_properties(CacheProperties::No).build().await?;
        let mut all = HashMap::new();
        for path in manager.active_connections().await? {
            let active =
                ActiveProxy::builder(&self.0).path(&path)?.cache_properties(CacheProperties::No).build().await?;
            // One can end while the others are asked.
            let (Ok(of), Ok(state)) = (active.connection().await, active.state().await) else { continue };
            let state = match state {
                1 => ConnectionState::Connecting,
                2 => ConnectionState::Connected,
                3 => ConnectionState::Disconnecting,
                _ => continue,
            };
            all.insert(of, (path, state));
        }
        Ok(all)
    }
}

impl Watched for Tunnels {
    type State = Vec<Tunnel>;
    type View = Vec<Tunnel>;
    const SERVICE: &'static str = SERVICE;
    const QUIET: Duration = Duration::from_millis(50);

    fn rule(&self) -> zbus::Result<MatchRule<'static>> {
        Ok(MatchRule::builder().msg_type(Type::Signal).sender(SERVICE)?.path_namespace(ROOT)?.build())
    }

    async fn read(&self) -> zbus::Result<Vec<Tunnel>> {
        let saved = SavedProxy::builder(&self.0).cache_properties(CacheProperties::No).build().await?;
        let mut all = Vec::new();
        let mut active = self.active().await?;
        for path in saved.list_connections().await? {
            // Another user's cannot be read.
            let Ok(Some(name)) = self.name(&path).await else { continue };
            let (active, state) = active.remove(&path).unzip();
            all.push(Tunnel { path, name, state: state.unwrap_or(ConnectionState::Disconnected), active });
        }
        all.sort_by_key(|tunnel| tunnel.name.to_lowercase());
        Ok(all)
    }

    /// Every scan tells of each access point, and no tunnel is another one for that.
    fn apply(&self, _: &mut Vec<Tunnel>, signal: &Message) -> bool {
        let header = signal.header();
        let of = header.path().and_then(|path| path.strip_prefix(ROOT)).unwrap_or_default();
        !(of.is_empty() || of.starts_with("/Settings") || of.starts_with("/ActiveConnection"))
    }

    fn view(&self, state: &Vec<Tunnel>) -> Vec<Tunnel> {
        state.clone()
    }
}
