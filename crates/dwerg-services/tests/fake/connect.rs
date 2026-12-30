//! What NetworkManager has beside the networks to join: whether the internet is there, profiles that are added, and an
//! access point.

use super::*;

/// The secrets of a profile, which NetworkManager gives nobody who only asks for the profile.
const SECRETS: [&str; 4] = ["psk", "wep-key0", "password", "private-key-password"];

fn copy(all: &Settings, is: impl Fn(&str) -> bool) -> Settings {
    let part = |of: &Props| {
        let part = of.iter().filter(|(key, _)| is(key));
        part.map(|(key, it)| (key.clone(), it.try_clone().unwrap())).collect::<Props>()
    };
    all.iter().map(|(name, of)| (name.clone(), part(of))).collect()
}

pub(super) fn without_secrets(all: &Settings) -> Settings {
    copy(all, |key| !SECRETS.contains(&key))
}

fn secrets(all: &Settings) -> Settings {
    let mut secrets = copy(all, |key| SECRETS.contains(&key));
    secrets.retain(|_, of| !of.is_empty());
    secrets
}

/// Another profile takes the place of one, and has its secrets where it has none itself.
pub(super) fn update(all: &mut BTreeMap<String, Settings>, at: &str, mut new: Settings) {
    canonical(&mut new);
    if let Some(before) = all.get(at).filter(|_| secrets(&new).is_empty()) {
        for (name, of) in secrets(before) {
            new.entry(name).or_default().extend(of);
        }
    }
    all.insert(at.to_owned(), new);
}

/// NetworkManager's flag of a profile that is only there while it is in use.
const VOLATILE: u32 = 4;

/// What the device runs is over once it begins something else.
pub(super) fn replaces(state: &mut State, device: &str) {
    let before = state.table.get(device).and_then(|it| it.get(DEVICE)?.get("ActiveConnection"));
    if let Some(before) = before.map(|it| <&ObjectPath>::try_from(it).unwrap().to_string()) {
        let gone = state.table.remove(&before);
        forget_volatile(state, gone);
    }
}

/// Such a profile goes with its connection.
pub(super) fn forget_volatile(state: &mut State, gone: Option<BTreeMap<String, Props>>) {
    let of = gone.as_ref().and_then(|gone| gone.get(ACTIVATED)?.get("Connection"));
    let Some(of) = of.map(|of| <&ObjectPath>::try_from(of).unwrap().to_string()) else { return };
    let flags = state.table.get(&of).and_then(|it| it.get(SAVED)?.get("Flags"));
    if flags.is_some_and(|flags| u32::try_from(flags).unwrap() & VOLATILE != 0) {
        state.settings.remove(&of);
        state.table.remove(&of);
    }
}

/// `NM_DEVICE_STATE_REASON_SSID_NOT_FOUND`.
pub(super) const NOT_FOUND: u32 = 53;

/// Whether a connection needs newer security than the access points of its name have.
pub(super) fn is_unheard(state: &State, active: &str) -> bool {
    let profile = || {
        let of = state.table.get(active)?.get(ACTIVATED)?.get("Connection")?;
        state.settings.get(<&ObjectPath>::try_from(of).unwrap().as_str())
    };
    let Some(profile) = profile() else { return false };
    let Some(security) = profile.get("802-11-wireless-security") else { return false };
    let protocols = security.get("proto").map(|it| Vec::<String>::try_from(it.try_clone().unwrap()).unwrap());
    let allows = |one: &str| protocols.as_ref().is_none_or(|all| all.is_empty() || all.iter().any(|it| it == one));
    let is_heard = |point: &Props| {
        let flags = |name| point.get(name).map_or(0, |flags| u32::try_from(flags).unwrap());
        match <&str>::try_from(&security["key-mgmt"]).unwrap() {
            "sae" => flags("RsnFlags") & 0x400 != 0,
            "wpa-psk" => {
                allows("rsn") && flags("RsnFlags") & 0x500 != 0 || allows("wpa") && flags("WpaFlags") & 0x100 != 0
            }
            "wpa-eap" => {
                allows("rsn") && flags("RsnFlags") & 0x200 != 0 || allows("wpa") && flags("WpaFlags") & 0x200 != 0
            }
            _ => true,
        }
    };
    let ssid = profile["802-11-wireless"].get("ssid");
    let mut points = state.table.values().filter_map(|of| of.get(POINT)).filter(|of| of.get("Ssid") == ssid).peekable();
    points.peek().is_some() && !points.any(is_heard)
}

impl Fake {
    /// The wireless device can do this, in NetworkManager's bits: 0x40 is an access point.
    pub fn wifi_can(&self, bits: u32) {
        self.put(WIFI, WIRELESS, props([("WirelessCapabilities", value(bits))]));
    }

    /// The internet is this far, by NetworkManager's number, through the connection of this number, or through none.
    pub fn reaches(&self, connectivity: u32, through: Option<(u32, &str)>) {
        let at = through.map_or_else(|| "/".to_owned(), |(number, _)| format!("{ACTIVE}/{number}"));
        if let Some((_, name)) = through {
            self.put(&at, ACTIVATED, props([("Id", value(name))]));
        }
        let new = [
            ("Connectivity", value(connectivity)),
            ("ConnectivityCheckUri", value("http://check.example.org/")),
            ("PrimaryConnection", value(path(&at).into_inner())),
        ];
        self.put(NETWORK, MANAGER, props(new));
    }

    /// All that is saved, with the secrets.
    pub fn saved(&self) -> Vec<Settings> {
        self.state.lock().unwrap().settings.values().map(|all| copy(all, |_| true)).collect()
    }

    /// Somebody else saves a network with a password.
    pub fn saves(&self, name: &str) {
        self.save(name, "802-11-wireless", Some((name, 0x100)));
    }

    /// A network is saved with this password. Gives the path of its profile.
    pub fn saves_with(&self, name: &str, password: &str) -> String {
        self.saves(name);
        let mut state = self.state.lock().unwrap();
        let at = format!("{NETWORK}/Settings/{}", state.next);
        let all = state.settings.get_mut(&at).unwrap();
        all.get_mut("802-11-wireless-security").unwrap().insert("psk".into(), value(password));
        at
    }

    /// What is saved at this path has this `key-mgmt` now, or no security.
    pub fn secures(&self, at: &str, management: Option<&str>) {
        let mut state = self.state.lock().unwrap();
        let all = state.settings.get_mut(at).unwrap();
        let Some(management) = management else {
            all.remove("802-11-wireless-security");
            return;
        };
        let security = all.entry("802-11-wireless-security".into()).or_default();
        security.insert("key-mgmt".into(), value(management));
    }

    /// What is saved at this path may use these of `wpa` and `rsn`.
    pub fn protects(&self, at: &str, protocols: &[&str]) {
        let mut state = self.state.lock().unwrap();
        let security = state.settings.get_mut(at).unwrap().get_mut("802-11-wireless-security").unwrap();
        security.insert("proto".into(), value(protocols.to_vec()));
    }

    /// The access point at this path has the first WPA now, with the same numbers as [`network`](Self::network).
    pub fn ages(&self, path: &str, security: u32) {
        self.put(path, POINT, props([("RsnFlags", value(0_u32)), ("WpaFlags", value(security))]));
    }

    /// The access point at this path has WEP now.
    pub fn weakens(&self, path: &str) {
        self.put(path, POINT, props([("RsnFlags", value(0_u32)), ("Flags", value(1_u32))]));
    }

    /// The profile that the wireless device runs.
    pub fn runs(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        let active = <&ObjectPath>::try_from(&state.table[WIFI][DEVICE]["ActiveConnection"]).unwrap();
        let of = state.table.get(active.as_str())?.get(ACTIVATED)?.get("Connection")?;
        Some(<&ObjectPath>::try_from(of).unwrap().to_string())
    }

    /// What is saved at this path, with the secrets.
    pub fn profile(&self, at: &str) -> Option<Settings> {
        self.state.lock().unwrap().settings.get(at).map(|all| copy(all, |_| true))
    }

    /// The wireless device runs what somebody else has asked for, in place of what it was about to.
    pub fn is_taken(&self) {
        let other = format!("{ACTIVE}/{}", self.number());
        self.put(&other, ACTIVATED, props([("State", value(2_u32))]));
        let before = {
            let state = self.state.lock().unwrap();
            <&ObjectPath>::try_from(&state.table[WIFI][DEVICE]["ActiveConnection"]).unwrap().to_string()
        };
        block_on(end(&self.bus, &self.state, &before));
        let new = [("State", value(100_u32)), ("ActiveConnection", value(path(&other).into_inner()))];
        self.put(WIFI, DEVICE, props(new));
        for state in [(40_u32, 30_u32, 0_u32), (100, 40, 0)] {
            block_on(tell(&self.bus, WIFI, DEVICE, "StateChanged", &state));
        }
    }

    /// The wireless device says that it runs nothing any more.
    pub fn is_left(&self) {
        block_on(tell(&self.bus, WIFI, DEVICE, "StateChanged", &(30_u32, 100_u32, 0_u32)));
    }
}

pub(super) async fn answer(
    bus: &Connection,
    state: &Arc<Mutex<State>>,
    message: &Message,
    at: &str,
    member: &str,
) -> bool {
    let (header, body) = (message.header(), message.body());
    match member {
        "AddConnection" => {
            let new: Settings = body.deserialize().unwrap();
            let of = {
                let mut state = state.lock().unwrap();
                state.next += 1;
                let of = format!("{NETWORK}/Settings/{}", state.next);
                state.settings.insert(of.clone(), new);
                of
            };
            put(bus, state, &of, SAVED, props([("Unsaved", value(false))])).await;
            bus.reply(&header, &path(&of)).await.unwrap();
        }
        "AddAndActivateConnection2" => {
            type New = (Settings, OwnedObjectPath, OwnedObjectPath, Props);
            let (new, device, _, options): New = body.deserialize().unwrap();
            let secret = new.get("802-11-wireless-security").and_then(|of| of.get("psk"));
            let secret = secret.and_then(|it| <&str>::try_from(it).ok()).unwrap_or_default();
            let ssid = Vec::<u8>::try_from(new["802-11-wireless"]["ssid"].try_clone().unwrap()).unwrap();
            let asked = format!("join {} {secret}", String::from_utf8(ssid).unwrap()).trim_end().to_owned();
            let is_volatile = <&str>::try_from(&options["persist"]).unwrap() == "volatile";
            let of = {
                let mut state = state.lock().unwrap();
                state.asked.send(asked).unwrap_or_default();
                state.next += 1;
                let of = format!("{NETWORK}/Settings/{}", state.next);
                state.settings.insert(of.clone(), new);
                of
            };
            let flags = if is_volatile { VOLATILE } else { 0 };
            put(bus, state, &of, SAVED, props([("Unsaved", value(is_volatile)), ("Flags", value(flags))])).await;
            let active = begin(bus, state, &of, device.as_str()).await;
            bus.reply(&header, &(path(&of), path(&active), Props::new())).await.unwrap();
            if !state.lock().unwrap().is_deaf {
                go_on(bus, state, &active, device.as_str()).await;
            }
        }
        "GetSecrets" => {
            let all = state.lock().unwrap().settings.get(at).map(secrets).unwrap_or_default();
            bus.reply(&header, &all).await.unwrap();
        }
        "CheckConnectivity" => {
            state.lock().unwrap().asked.send("check".into()).unwrap_or_default();
            bus.reply(&header, &4_u32).await.unwrap();
            put(bus, state, NETWORK, MANAGER, props([("Connectivity", value(4_u32))])).await;
        }
        _ => return false,
    }
    true
}

/// NetworkManager keeps each address the way inet_ntop writes it.
fn canonical(all: &mut Settings) {
    let plain = |text: String| text.parse::<std::net::IpAddr>().map(|ip| ip.to_string()).unwrap_or(text);
    for family in ["ipv4", "ipv6"] {
        let Some(props) = all.get_mut(family) else { continue };
        if let Some(entries) = props.get("address-data").map(|it| it.try_clone().unwrap()) {
            let mut entries = Vec::<Props>::try_from(entries).unwrap();
            for entry in &mut entries {
                let address = String::try_from(entry["address"].try_clone().unwrap()).unwrap();
                entry.insert("address".into(), value(plain(address)));
            }
            props.insert("address-data".into(), value(entries));
        }
        if let Some(servers) = props.get("dns-data").map(|it| it.try_clone().unwrap()) {
            let servers = Vec::<String>::try_from(servers).unwrap();
            props.insert("dns-data".into(), value(servers.into_iter().map(plain).collect::<Vec<_>>()));
        }
    }
}

/// NetworkManager refuses name servers for a family that is off.
pub(super) fn is_refused(all: &Settings) -> bool {
    ["ipv4", "ipv6"].iter().filter_map(|family| all.get(*family)).any(|props| {
        let method = props.get("method").map(|it| String::try_from(it.try_clone().unwrap()).unwrap());
        method.as_deref() == Some("disabled") && props.contains_key("dns-data")
    })
}

impl Fake {
    pub fn has_method(&self, at: &str, family: &str, method: &str) {
        let mut state = self.state.lock().unwrap();
        state.settings.get_mut(at).unwrap().entry(family.into()).or_default().insert("method".into(), value(method));
    }
}
