//! Inspect an active link and edit its saved NetworkManager profile without reconnecting it.
use super::{ACTIVE, DEVICE, PROFILE, SAVED, SETTINGS, Settings, WIRELESS, call, properties, value};
use crate::hotspot::{Hotspot, Protection};
use fs_dbus::{Props, prop};
use fs_network::{Device, WifiNetwork};
use std::net::{IpAddr, Ipv6Addr};
use zbus::{Connection, zvariant::OwnedObjectPath};

const WIFI: &str = "802-11-wireless";
const WIRED: &str = "802-3-ethernet";
const SECURITY: &str = "802-11-wireless-security";
const ETHERNET: &str = "org.freedesktop.NetworkManager.Device.Wired";

/// One interface or a network on it, including saved networks outside radio range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// One row of the wireless scan.
    Wifi(Box<WifiNetwork>),
    /// The Ethernet port, even when unplugged.
    Wired(Device),
}

impl Target {
    fn path(&self) -> &OwnedObjectPath {
        match self {
            Self::Wifi(n) => &n.device,
            Self::Wired(d) => &d.path,
        }
    }
    fn section(&self) -> &'static str {
        match self {
            Self::Wifi(_) => WIFI,
            Self::Wired(_) => WIRED,
        }
    }
    fn matches(&self, all: &Settings) -> bool {
        let Some(connection) = all.get("connection") else { return false };
        if prop::<String>(connection, "type").as_deref() != Some(self.section()) {
            return false;
        }
        match self {
            Self::Wifi(n) => all.get(WIFI).is_some_and(|wifi| {
                prop::<Vec<u8>>(wifi, "ssid").as_deref() == Some(n.ssid.as_bytes())
                    && prop::<String>(wifi, "mode").as_deref() != Some("ap")
            }),
            Self::Wired(d) => prop::<String>(connection, "interface-name").is_none_or(|name| name == d.interface),
        }
    }
}

/// NetworkManager address assignment.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Assignment {
    /// Router advertisements or DHCP.
    #[default]
    Auto,
    /// Static addresses.
    Manual,
    /// Local segment only.
    LinkLocal,
    /// Disable this family.
    Off,
    /// Leave IPv6 configuration to the kernel.
    Ignore,
    /// DHCPv6 only.
    Dhcp,
    /// Share a connection with peers.
    Shared,
}

impl Assignment {
    fn method(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
            Self::LinkLocal => "link-local",
            Self::Off => "disabled",
            Self::Ignore => "ignore",
            Self::Dhcp => "dhcp",
            Self::Shared => "shared",
        }
    }

    /// Whether a list of name servers can accompany this method.
    pub fn allows_dns(self) -> bool {
        matches!(self, Self::Auto | Self::Manual | Self::Dhcp)
    }
}

/// The field whose input cannot be saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// Missing address, wrong family or invalid prefix.
    Address,
    /// Invalid gateway.
    Router,
    /// Invalid name server.
    Dns,
}

/// Settings for one address family.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Ip {
    /// Assignment in the saved profile.
    pub method: Assignment,
    /// Addresses with their prefix lengths.
    pub addresses: Vec<String>,
    /// Default route, if any.
    pub router: String,
    /// Servers in priority order.
    pub dns: Vec<String>,
}

impl Ip {
    fn read(props: &Props, active: bool, v6: bool) -> Self {
        let key = |saved, live| if active { live } else { saved };
        let addresses = prop::<Vec<Props>>(props, key("address-data", "AddressData"))
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| {
                Some(format!("{}/{}", prop::<String>(entry, "address")?, prop::<u32>(entry, "prefix")?))
            })
            .collect();
        let router = prop(props, key("gateway", "Gateway")).unwrap_or_default();
        let dns: Vec<String> = if active {
            prop::<Vec<Props>>(props, "NameserverData")
                .unwrap_or_default()
                .iter()
                .filter_map(|item| prop(item, "address"))
                .collect()
        } else {
            prop(props, "dns-data").unwrap_or_default()
        };
        let dns = if !dns.is_empty() {
            dns
        } else if v6 {
            prop::<Vec<Vec<u8>>>(props, key("dns", "Nameservers"))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|bytes| <[u8; 16]>::try_from(bytes).ok().map(|b| Ipv6Addr::from(b).to_string()))
                .collect()
        } else {
            prop::<Vec<u32>>(props, key("dns", "Nameservers"))
                .unwrap_or_default()
                .into_iter()
                .map(|n| std::net::Ipv4Addr::from(n.to_ne_bytes()).to_string())
                .collect()
        };
        let method = match prop::<String>(props, "method").as_deref() {
            Some("manual") => Assignment::Manual,
            Some("link-local") => Assignment::LinkLocal,
            Some("disabled") => Assignment::Off,
            Some("ignore") => Assignment::Ignore,
            Some("dhcp") => Assignment::Dhcp,
            Some("shared") => Assignment::Shared,
            _ => Assignment::Auto,
        };
        Self { method, addresses, router, dns }
    }

    /// NetworkManager canonicalizes addresses and removes duplicate servers on Update.
    pub fn normalized(mut self, v6: bool) -> Result<Self, Invalid> {
        if matches!(self.method, Assignment::Ignore | Assignment::Off | Assignment::LinkLocal) {
            return Ok(Self { method: self.method, ..Self::default() });
        }
        let parse = |text: &str| text.parse::<IpAddr>().ok().filter(|ip| ip.is_ipv6() == v6);
        if self.method == Assignment::Manual && self.addresses.is_empty() {
            return Err(Invalid::Address);
        }
        let mut addresses = Vec::new();
        for cidr in self.addresses {
            let (ip, prefix) = cidr.split_once('/').ok_or(Invalid::Address)?;
            let ip = parse(ip).ok_or(Invalid::Address)?;
            let prefix = prefix
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=if v6 { 128 } else { 32 }).contains(n))
                .ok_or(Invalid::Address)?;
            let address = format!("{ip}/{prefix}");
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        self.addresses = addresses;
        if !self.router.is_empty() {
            if self.addresses.is_empty() {
                return Err(Invalid::Router);
            }
            self.router = parse(&self.router).ok_or(Invalid::Router)?.to_string();
        }
        let mut dns = Vec::new();
        for server in self.dns {
            let (address, name) = server.split_once('#').map_or((server.as_str(), None), |(ip, name)| (ip, Some(name)));
            let mut ip = parse(address).ok_or(Invalid::Dns)?.to_string();
            if let Some(name) = name {
                let host = name.strip_suffix('.').unwrap_or(name);
                if !super::enterprise::is_host_name(host) {
                    return Err(Invalid::Dns);
                }
                ip.push('#');
                ip.push_str(name);
            }
            if !dns.contains(&ip) {
                dns.push(ip);
            }
        }
        self.dns = dns;
        Ok(self)
    }

    fn write(self, props: &mut Props, v6: bool) -> zbus::Result<()> {
        let before = Self::read(props, false, v6);
        props.insert("method".into(), value(self.method.method())?);
        if before.addresses != self.addresses || before.router != self.router || before.method != self.method {
            // The deprecated addresses tuple takes precedence over address-data and gateway on D-Bus.
            props.remove("addresses");
            props.remove("gateway");
            props.remove("address-data");
            if !self.router.is_empty() {
                props.insert("gateway".into(), value(self.router.as_str())?);
            }
            if !self.addresses.is_empty() {
                let mut entries = Vec::new();
                for cidr in &self.addresses {
                    let Some((address, prefix)) = cidr.split_once('/') else { unreachable!() };
                    entries.push(Props::from([
                        ("address".into(), value(address)?),
                        ("prefix".into(), value(prefix.parse::<u32>().unwrap_or_default())?),
                    ]));
                }
                props.insert("address-data".into(), value(entries)?);
            }
        }
        if self.dns != before.dns || before.method != self.method || !self.method.allows_dns() {
            props.remove("dns");
            props.remove("dns-data");
            props.insert("ignore-auto-dns".into(), value(!self.dns.is_empty())?);
            if !self.dns.is_empty() {
                props.insert("dns-data".into(), value(self.dns.clone())?);
            }
        }
        Ok(())
    }
}

/// Changes are scoped to one setting so that an old editor cannot replace unrelated settings.
#[derive(Clone)]
pub enum Change {
    /// Activate this profile when available.
    Auto(bool),
    /// Mark the connection as metered or unmetered.
    Metered(bool),
    /// Stable per-profile MAC or permanent hardware MAC.
    Private(bool),
    /// IPv4 assignment and name servers.
    V4(Ip),
    /// IPv6 assignment and name servers.
    V6(Ip),
}

/// The profile is pinned by object path and UUID across reads and writes.
#[derive(Clone)]
pub struct Profile {
    path: OwnedObjectPath,
    uuid: Option<String>,
    section: &'static str,
    /// Whether NetworkManager activates this profile by itself.
    pub auto: bool,
    guessed_metered: bool,
    /// Effective data limit, including the active device estimate.
    pub metered: bool,
    /// This profile requests a generated MAC.
    pub private: bool,
    /// Static IPv4 settings.
    pub v4: Ip,
    /// Static IPv6 settings.
    pub v6: Ip,
    /// Personal Wi-Fi authentication type, for sharing.
    pub protection: Option<Protection>,
    /// Wired or wireless 802.1X.
    pub enterprise: bool,
}
impl Profile {
    fn from(path: OwnedObjectPath, all: &Settings, section: &'static str, guessed_metered: bool) -> Self {
        let connection = &all["connection"];
        let policy = all.get(section).and_then(|props| prop::<String>(props, "assigned-mac-address"));
        let ip = |key: &str, v6| all.get(key).map(|p| Ip::read(p, false, v6)).unwrap_or_default();
        let protection = match all.get(SECURITY).and_then(|p| prop::<String>(p, "key-mgmt")).as_deref() {
            Some("wpa-psk") => Some(Protection::Wpa2),
            Some("sae") => Some(Protection::Wpa3),
            _ => None,
        };
        Self {
            path,
            uuid: prop(connection, "uuid"),
            section,
            auto: prop(connection, "autoconnect").unwrap_or(true),
            guessed_metered,
            metered: match prop::<i32>(connection, "metered") {
                Some(1) => true,
                Some(2) => false,
                _ => guessed_metered,
            },
            private: matches!(policy.as_deref(), Some("stable" | "stable-ssid" | "random")),
            v4: ip("ipv4", false),
            v6: ip("ipv6", true),
            protection,
            enterprise: all.contains_key("802-1x"),
        }
    }
    /// A reused object path may identify another saved connection.
    pub fn same_profile(&self, other: &Self) -> bool {
        self.path == other.path && self.uuid == other.uuid
    }

    async fn settings(&self, bus: &Connection) -> zbus::Result<Settings> {
        let all: Settings = call(bus, &self.path, PROFILE, "GetSettings", &()).await?;
        if !all.get("connection").is_some_and(|c| {
            prop::<String>(c, "uuid") == self.uuid && prop::<String>(c, "type").as_deref() == Some(self.section)
        }) {
            return Err(zbus::Error::Failure("Profile changed".into()));
        }
        Ok(all)
    }
    /// Read back the saved settings after Update, leaving secrets with NetworkManager.
    pub async fn change(&self, bus: &Connection, change: &Change) -> zbus::Result<Self> {
        let mut all = self.settings(bus).await?;
        match change {
            Change::Auto(on) => {
                all.entry("connection".into()).or_default().insert("autoconnect".into(), value(*on)?);
            }
            Change::Metered(on) => {
                all.entry("connection".into())
                    .or_default()
                    .insert("metered".into(), value(if *on { 1_i32 } else { 2 })?);
            }
            Change::Private(on) => {
                let props = all.entry(self.section.into()).or_default();
                props.remove("cloned-mac-address");
                props.remove("mac-address-randomization");
                props.insert("assigned-mac-address".into(), value(if *on { "stable" } else { "permanent" })?);
            }
            Change::V4(ip) | Change::V6(ip) => {
                let v6 = matches!(change, Change::V6(_));
                let ip = ip.clone().normalized(v6).map_err(|_| zbus::Error::Failure("Invalid IP settings".into()))?;
                ip.write(all.entry(if v6 { "ipv6" } else { "ipv4" }.into()).or_default(), v6)?;
            }
        }
        call::<()>(bus, &self.path, PROFILE, "Update", &all).await?;
        self.refresh(bus).await
    }
    /// The same profile after a refused change.
    pub async fn refresh(&self, bus: &Connection) -> zbus::Result<Self> {
        Ok(Self::from(self.path.clone(), &self.settings(bus).await?, self.section, self.guessed_metered))
    }
    /// Delete only the profile shown.
    pub async fn forget(&self, bus: &Connection) -> zbus::Result<()> {
        self.settings(bus).await?;
        call(bus, &self.path, PROFILE, "Delete", &()).await
    }
    /// Request the password only when the user opens the sharing control.
    pub async fn share(&self, bus: &Connection) -> zbus::Result<Option<Hotspot>> {
        let Some(protection) = self.protection else { return Ok(None) };
        let all = self.settings(bus).await?;
        let Some(name) =
            all.get(WIFI).and_then(|p| prop::<Vec<u8>>(p, "ssid")).and_then(|bytes| String::from_utf8(bytes).ok())
        else {
            return Ok(None);
        };
        let secrets: Settings = call(bus, &self.path, PROFILE, "GetSecrets", &SECURITY).await?;
        Ok(secrets
            .get(SECURITY)
            .and_then(|p| prop::<String>(p, "psk"))
            .filter(|p| !p.is_empty())
            .map(|password| Hotspot { name, password: password.into(), protection }))
    }
}

/// Active addresses and rates are never borrowed from another network using the same port.
#[derive(Default)]
pub struct Details {
    /// Absent when a port has no saved connection.
    pub profile: Option<Profile>,
    /// Permanent hardware address when available.
    pub hardware: Option<String>,
    /// Address currently used for traffic.
    pub current: Option<String>,
    /// Negotiated rate in megabits per second.
    pub speed: Option<f64>,
    /// Assigned IPv4 addresses.
    pub v4: Ip,
    /// Assigned IPv6 addresses.
    pub v6: Ip,
    /// Whether this profile is active on the selected interface.
    pub connected: bool,
}

async fn live(bus: &Connection, device: &Props, v6: bool) -> Ip {
    let (key, iface) = if v6 {
        ("Ip6Config", "org.freedesktop.NetworkManager.IP6Config")
    } else {
        ("Ip4Config", "org.freedesktop.NetworkManager.IP4Config")
    };
    if let Some(path) = prop::<OwnedObjectPath>(device, key).filter(|p| p.as_str() != "/")
        && let Ok(props) = properties(bus, &path, iface).await
    {
        return Ip::read(&props, true, v6);
    }
    Ip::default()
}

/// Prefer the active profile. An unplugged port can only edit a profile matched by NetworkManager or bound to it.
pub async fn read(bus: &Connection, target: &Target) -> zbus::Result<Details> {
    read_profile(bus, target, None).await
}

/// Keep the editor on its saved profile even if the device disconnects.
pub async fn read_profile(bus: &Connection, target: &Target, pinned: Option<&Profile>) -> zbus::Result<Details> {
    let device = properties(bus, target.path(), DEVICE).await?;
    let wireless = matches!(target, Target::Wifi(_));
    let kind = properties(bus, target.path(), if wireless { WIRELESS } else { ETHERNET }).await.unwrap_or_default();
    let mut details =
        Details { hardware: prop(&kind, "PermHwAddress").or_else(|| prop(&device, "HwAddress")), ..Default::default() };
    let active = if let Some(path) = prop::<OwnedObjectPath>(&device, "ActiveConnection").filter(|p| p.as_str() != "/")
    {
        prop::<OwnedObjectPath>(&properties(bus, &path, ACTIVE).await?, "Connection")
    } else {
        None
    };
    let allowed = prop::<Vec<OwnedObjectPath>>(&device, "AvailableConnections").unwrap_or_default();
    let mut paths: Vec<OwnedObjectPath> = call(bus, SETTINGS, SAVED, "ListConnections", &()).await?;
    if let Some(profile) = pinned {
        paths.retain(|path| *path == profile.path);
    }
    paths.sort_by_key(|p| (Some(p) != active.as_ref(), !allowed.contains(p)));
    let mut fallback = None;
    for path in paths {
        let all = match call::<Settings>(bus, &path, PROFILE, "GetSettings", &()).await {
            Ok(all) => all,
            Err(error) if pinned.is_some() => return Err(error),
            Err(_) => continue,
        };
        if !target.matches(&all) {
            continue;
        }
        let connected = Some(&path) == active.as_ref();
        if !connected
            && pinned.is_none()
            && let Target::Wired(d) = target
            && !allowed.contains(&path)
            && prop::<String>(&all["connection"], "interface-name").as_deref() != Some(&d.interface)
        {
            continue;
        }
        if !connected
            && let Target::Wifi(n) = target
            && !dwerg_setup::wifi::fits(&all, &n.ssid, n.security)
        {
            // A saved network can be out of range, or the access point may have changed security.
            fallback.get_or_insert_with(|| Profile::from(path, &all, target.section(), false));
            continue;
        }
        details.connected = connected;
        details.profile = Some(Profile::from(
            path,
            &all,
            target.section(),
            connected && matches!(prop::<u32>(&device, "Metered"), Some(1 | 3)),
        ));
        break;
    }
    details.profile = details.profile.or(fallback);
    if details.profile.is_none() {
        details.connected = match target {
            Target::Wired(_) => true,
            Target::Wifi(n) => {
                if let Some(ap) = prop::<OwnedObjectPath>(&kind, "ActiveAccessPoint").filter(|p| p.as_str() != "/")
                    && let Ok(access) = properties(bus, &ap, "org.freedesktop.NetworkManager.AccessPoint").await
                {
                    prop::<Vec<u8>>(&access, "Ssid").as_deref() == Some(n.ssid.as_bytes())
                } else {
                    false
                }
            }
        };
    }
    details.connected &= prop::<u32>(&device, "State") == Some(100);
    if details.connected {
        details.current = prop(&device, "HwAddress").or_else(|| prop(&kind, "HwAddress"));
        details.speed = if wireless {
            prop::<u32>(&kind, "Bitrate").map(|n| f64::from(n) / 1000.)
        } else {
            prop::<u32>(&kind, "Speed").map(f64::from)
        };
        details.v4 = live(bus, &device, false).await;
        details.v6 = live(bus, &device, true).await;
    }
    Ok(details)
}

#[test]
fn dns_names_are_part_of_the_server_identity() {
    let servers =
        |entries: &[&str]| Ip { dns: entries.iter().map(|s| (*s).into()).collect(), ..Ip::default() }.normalized(false);
    let Ok(ip) = servers(&["1.1.1.1#name", "1.1.1.1#other", "1.1.1.1#name"]) else { unreachable!() };
    assert_eq!(ip.dns, ["1.1.1.1#name", "1.1.1.1#other"]);
    for bad in ["1.1.1.1#", "1.1.1.1#host#extra", "1.1.1.1#bad name", "::1#name"] {
        assert!(matches!(servers(&[bad]), Err(Invalid::Dns)));
    }
}
