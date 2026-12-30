//! NetworkManager's secret agent: it asks for the passwords of Wi-Fi, of 802.1X, of a broadband line and of a VPN, and keeps
//! those that are the user's own in the keyring. Those that belong to the whole system NetworkManager keeps itself.
//!
//! They have the attributes that GNOME's have in the keyring, so what was saved there is found here and the other way round.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_channel::Sender;
use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::{
    Connection, MatchRule, MessageStream,
    fdo::DBusProxy,
    interface,
    message::{Header, Type},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};
use zeroize::Zeroizing;

use super::{Asker, CANCEL, Check, Field, Kind, PASSWORD, Question, leaves, polkit::AGAIN};
use crate::{
    bus::name_of,
    keyring::{self, Entry},
    machine::network::Security,
};

const NETWORK_MANAGER: &str = "org.freedesktop.NetworkManager";
const MANAGER: &str = "org.freedesktop.NetworkManager.AgentManager";
const MANAGER_PATH: &str = "/org/freedesktop/NetworkManager/AgentManager";
const PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
/// Who we are to it. Each of a user's agents has another one.
const IDENTIFIER: &str = "org.dwerg.Shell";
/// It may give the words of a VPN's server among the hints.
const VPN_HINTS: u32 = 1;
/// NetworkManager waits no longer for an answer.
const PATIENCE: Duration = Duration::from_secs(120);

/// `NMSecretAgentGetSecretsFlags`.
const ALLOW_INTERACTION: u32 = 1;
const REQUEST_NEW: u32 = 2;
/// `NMSettingSecretFlags`.
const AGENT_OWNED: u32 = 1;
const NOT_SAVED: u32 = 2;
const NOT_REQUIRED: u32 = 4;

const SCHEMA: &str = "org.freedesktop.NetworkManager.Connection";
const VPN: &str = "vpn";
const WIFI: &str = "802-11-wireless-security";
const ENTERPRISE: &str = "802-1x";
/// Before a hint that is the server's text.
const MESSAGE: &str = "x-vpn-message:";

const CONNECT: &str = "Connect";
const SAVE: &str = "Save Password";

type Setting = HashMap<String, OwnedValue>;
type Settings = HashMap<String, Setting>;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.NetworkManager.SecretAgent")]
enum Failed {
    NotAuthorized(String),
    InvalidConnection(String),
    UserCanceled(String),
    AgentCanceled(String),
    NoSecrets(String),
}

/// A secret of a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Wanted {
    key: String,
    label: String,
    flags: u32,
}

impl Wanted {
    fn new(key: &str, flags: u32) -> Self {
        Self { key: key.into(), label: label(key), flags }
    }

    /// Whether it is ours to keep.
    fn is_kept(&self) -> bool {
        self.flags & AGENT_OWNED != 0 && self.flags & NOT_SAVED == 0
    }
}

/// What a secret is called for the user.
fn label(key: &str) -> String {
    match key {
        "psk" | "password" | "leap-password" => PASSWORD.into(),
        "private-key-password" | "phase2-private-key-password" => "Private Key Password".into(),
        "private-key" => "Private Key".into(),
        "pin" => "PIN".into(),
        "cert-pass" => "Certificate Password".into(),
        "http-proxy-password" => "Proxy Password".into(),
        "Xauth password" => PASSWORD.into(),
        "IPSec secret" => "Group Password".into(),
        _ if key.starts_with("wep-key") => "Key".into(),
        _ => key.into(),
    }
}

fn text<'a>(of: &'a Setting, name: &str) -> &'a str {
    of.get(name).and_then(|value| value.try_into().ok()).unwrap_or_default()
}

fn number(of: &Setting, name: &str) -> u32 {
    of.get(name).and_then(|value| value.try_into().ok()).unwrap_or_default()
}

/// The words of a VPN's plugin, which it has under a name of its own in its setting.
fn words(of: &Setting, name: &str) -> HashMap<String, String> {
    let words = of.get(name).and_then(|value| value.try_clone().ok());
    words.and_then(|words| words.try_into().ok()).unwrap_or_default()
}

/// How a secret is kept. All four keys of WEP have one word for that.
fn flags(of: &Setting, key: &str) -> u32 {
    let key = if key.starts_with("wep-key") { "wep-key" } else { key };
    number(of, &format!("{key}-flags"))
}

/// The secrets that a setting needs.
fn wanted(setting: &Setting, name: &str, hints: &[String]) -> Vec<Wanted> {
    let hinted = hints.iter().filter(|hint| !hint.starts_with("x-"));
    let of = |keys: &[&str]| keys.iter().map(|key| Wanted::new(key, flags(setting, key))).collect::<Vec<_>>();
    let all = match name {
        VPN => {
            let data = words(setting, "data");
            let flags = |key: &str| data.get(&format!("{key}-flags")).and_then(|flags| flags.parse().ok());
            let mut keys: Vec<&str> = hinted.map(String::as_str).collect();
            if keys.is_empty() {
                keys = data.keys().filter_map(|key| key.strip_suffix("-flags")).collect();
                keys.sort_unstable();
            }
            if keys.is_empty() {
                keys.push("password");
            }
            keys.into_iter().map(|key| Wanted::new(key, flags(key).unwrap_or_default())).collect()
        }
        WIFI => match text(setting, "key-mgmt") {
            "none" => {
                let key = format!("wep-key{}", number(setting, "wep-tx-keyidx"));
                of(&[&key])
            }
            "ieee8021x" => of(&["leap-password"]),
            _ => of(&["psk"]),
        },
        ENTERPRISE => {
            let known = ["password", "private-key-password", "phase2-private-key-password", "pin"];
            let hinted: Vec<_> = known.into_iter().filter(|key| hints.iter().any(|hint| hint == key)).collect();
            let methods = setting.get("eap").and_then(|value| value.try_clone().ok());
            let methods: Vec<String> = methods.and_then(|methods| methods.try_into().ok()).unwrap_or_default();
            match &*hinted {
                [] if methods.first().is_some_and(|method| method == "tls") => of(&["private-key-password"]),
                [] => of(&["password"]),
                hinted => of(hinted),
            }
        }
        "pppoe" | "cdma" => of(&["password"]),
        "gsm" => {
            let hinted: Vec<_> = ["pin", "password"].into_iter().filter(|key| hints.iter().any(|h| h == key)).collect();
            of(if hinted.is_empty() { &["password"] } else { &hinted })
        }
        "wireguard" => of(&["private-key"]),
        _ => Vec::new(),
    };
    all.into_iter().filter(|wanted| wanted.flags & NOT_REQUIRED == 0).collect()
}

/// Who somebody is for a network that has a name and a password for each.
fn user(setting: &Setting, name: &str) -> Option<String> {
    let user = match name {
        ENTERPRISE => text(setting, "identity").to_owned(),
        "pppoe" | "gsm" | "cdma" => text(setting, "username").to_owned(),
        VPN => {
            let data = words(setting, "data");
            ["username", "user", "Xauth username"].iter().find_map(|key| data.get(*key).cloned()).unwrap_or_default()
        }
        _ => String::new(),
    };
    Some(user).filter(|user| !user.is_empty())
}

/// What NetworkManager is given.
fn answer(name: &str, secrets: Vec<(String, Zeroizing<String>)>) -> Settings {
    // The bus has them in its own memory after this.
    let setting = if name == VPN {
        let secrets: HashMap<String, String> =
            secrets.into_iter().map(|(key, secret)| (key, (*secret).clone())).collect();
        OwnedValue::try_from(Value::from(secrets))
            .ok()
            .map(|secrets| ("secrets".to_owned(), secrets))
            .into_iter()
            .collect()
    } else {
        let value = |(key, secret): (String, Zeroizing<String>)| {
            Some((key, OwnedValue::try_from(Value::from(secret.as_str())).ok()?))
        };
        secrets.into_iter().filter_map(value).collect()
    };
    HashMap::from([(name.to_owned(), setting)])
}

/// A connection, by which its secrets are found in the keyring.
#[derive(Clone)]
struct Of {
    uuid: String,
    /// Its name for the user.
    name: String,
}

impl Of {
    fn read(settings: &Settings) -> Result<Self, Failed> {
        let connection = settings.get("connection");
        let read = |name| connection.map(|connection| text(connection, name)).unwrap_or_default().to_owned();
        let of = Self { uuid: read("uuid"), name: read("id") };
        if of.uuid.is_empty() { Err(Failed::InvalidConnection("it has no uuid".into())) } else { Ok(of) }
    }

    async fn load(&self, bus: &Connection, setting: &str, key: &str, opens: bool) -> Option<Zeroizing<String>> {
        let attributes = self.attributes(setting, key);
        let entry = Entry { schema: SCHEMA, attributes: &attributes, label: "" };
        let loaded = async {
            if opens && !keyring::open(bus, &entry).await? {
                return Ok(None);
            }
            keyring::load(bus, &entry).await
        };
        let loaded: zbus::Result<_> = loaded.await;
        let loaded = loaded.unwrap_or_else(|error| {
            tracing::debug!("the keyring has no secret of a network: {}", name_of(&error));
            None
        });
        loaded.map(Zeroizing::new)
    }

    async fn save(&self, bus: &Connection, setting: &str, key: &str, secret: &str) {
        let label = format!("Network secret for {}/{setting}/{key}", self.name);
        let attributes = self.attributes(setting, key);
        let entry = Entry { schema: SCHEMA, attributes: &attributes, label: &label };
        if let Err(error) = keyring::save(bus, &entry, secret).await {
            tracing::warn!("the secret of a network is not kept: {}", name_of(&error));
        }
    }

    fn attributes<'a>(&'a self, setting: &'a str, key: &'a str) -> [(&'static str, &'a str); 3] {
        [("connection-uuid", &self.uuid), ("setting-name", setting), ("setting-key", key)]
    }
}

/// A request and what ends it.
type Asks = Arc<Mutex<Vec<(OwnedObjectPath, String, Sender<()>)>>>;

struct Agent {
    /// The user's bus, with the keyring.
    session: Connection,
    asker: Asker,
    asks: Asks,
}

/// Ends the requests that fit.
fn cancel(asks: &Asks, fits: impl Fn(&OwnedObjectPath, &str) -> bool) {
    let asks = asks.lock().unwrap_or_else(PoisonError::into_inner);
    for (.., ends) in asks.iter().filter(|(path, setting, _)| fits(path, setting)) {
        ends.try_send(()).ok();
    }
}

impl Agent {
    async fn secrets(&self, all: &Settings, name: &str, hints: &[String], flags: u32) -> Result<Settings, Failed> {
        let of = Of::read(all)?;
        let nothing = Setting::new();
        let setting = all.get(name).unwrap_or(&nothing);
        let wanted = wanted(setting, name, hints);
        let asks = flags & ALLOW_INTERACTION != 0;
        if wanted.is_empty() {
            return Err(Failed::NoSecrets("it needs none that is known".into()));
        }
        if flags & REQUEST_NEW == 0 && wanted.iter().all(Wanted::is_kept) {
            let mut kept = Vec::new();
            for Wanted { key, .. } in &wanted {
                let Some(secret) = of.load(&self.session, name, key, asks).await else { break };
                kept.push((key.clone(), secret));
            }
            if kept.len() == wanted.len() {
                return Ok(answer(name, kept));
            }
        }
        if !asks {
            return Err(Failed::NoSecrets("the user may not be asked".into()));
        }
        let kept = wanted.iter().any(Wanted::is_kept);
        let mut prompt = question(&of, setting, name, hints, &wanted, kept);
        let ssid = all.get("802-11-wireless").and_then(|wireless| {
            let bytes: Vec<u8> = wireless.get("ssid")?.try_clone().ok()?.try_into().ok()?;
            String::from_utf8(bytes).ok()
        });
        prompt.about = Some(super::About::Network {
            name: of.name.clone(),
            ssid: ssid.or_else(|| (name == WIFI).then(|| of.name.clone())),
            security: match (name, text(setting, "key-mgmt")) {
                (WIFI, "wpa-psk") => Some(Security::WpaPsk),
                (WIFI, "sae") => Some(Security::Sae),
                (WIFI, "none") => Some(Security::Wep),
                _ => None,
            },
            identity: user(setting, name),
            enterprise: name == ENTERPRISE,
            retry: flags & REQUEST_NEW != 0,
        });
        let mut asked = self.asker.ask(prompt);
        let Some(mut said) = asked.answer().await else {
            return Err(Failed::UserCanceled("the user does not say".into()));
        };
        let secrets: Vec<_> = wanted.iter().enumerate().map(|(at, of)| (of.key.clone(), said.take(at))).collect();
        if kept && said.is_on(0) {
            let mine = secrets.iter().zip(&wanted).filter(|(_, wanted)| wanted.is_kept());
            let mine: Vec<_> = mine.map(|(secret, _)| secret.clone()).collect();
            let (session, name) = (self.session.clone(), name.to_owned());
            // The keyring can ask for its own password first, and the network is not to wait for that.
            let save = async move {
                for (key, secret) in mine {
                    of.save(&session, &name, &key, &secret).await;
                }
            };
            self.session.executor().spawn(save, "saves the secrets of a network").detach();
        }
        Ok(answer(name, secrets))
    }

    async fn is_network_manager(&self, bus: &Connection, header: &Header<'_>) -> Result<(), Failed> {
        let owner = async {
            let owner = DBusProxy::new(bus).await?.get_name_owner(NETWORK_MANAGER.try_into()?).await?;
            zbus::Result::Ok(owner)
        };
        match owner.await {
            Ok(owner) if header.sender().is_some_and(|sender| *sender == *owner) => Ok(()),
            _ => Err(Failed::NotAuthorized("this is for NetworkManager".into())),
        }
    }
}

fn question(of: &Of, setting: &Setting, name: &str, hints: &[String], wanted: &[Wanted], kept: bool) -> Question {
    let is_vpn = name == VPN || name == "wireguard";
    let field = |wanted: &Wanted| Field { label: wanted.label.clone(), hidden: true, ..Field::default() };
    let message = match user(setting, name) {
        Some(user) => format!("{} needs the password of {user}.", of.name),
        None => format!("{} needs a password.", of.name),
    };
    Question {
        kind: if is_vpn { Kind::Vpn } else { Kind::Network },
        title: if is_vpn { "VPN Password" } else { "Network Password" }.into(),
        message,
        note: hints.iter().find_map(|hint| hint.strip_prefix(MESSAGE)).map(str::to_owned),
        fields: wanted.iter().map(field).collect(),
        checks: kept.then(|| Check { label: SAVE.into(), on: true }).into_iter().collect(),
        choices: vec![CONNECT.into()],
        cancel: Some(CANCEL.into()),
        timeout: Some(PATIENCE),
        ..Question::default()
    }
}

/// The secrets in a connection that are ours to keep.
fn own(settings: &Settings) -> Vec<(String, String, Zeroizing<String>)> {
    let mut own = Vec::new();
    for (name, setting) in settings {
        let secrets = if name == VPN {
            words(setting, "secrets")
        } else {
            let known = ["psk", "leap-password", "password", "private-key-password", "phase2-private-key-password"];
            let known = known.into_iter().chain(["pin", "private-key", "wep-key0", "wep-key1", "wep-key2", "wep-key3"]);
            known.map(|key| (key.to_owned(), text(setting, key).to_owned())).collect()
        };
        let data = words(setting, "data");
        for (key, secret) in secrets.into_iter().filter(|(_, secret)| !secret.is_empty()) {
            let of_vpn = || data.get(&format!("{key}-flags")).and_then(|flags| flags.parse().ok()).unwrap_or_default();
            let flags = if name == VPN { of_vpn() } else { flags(setting, &key) };
            if Wanted::new(&key, flags).is_kept() {
                own.push((name.clone(), key, secret.into()));
            }
        }
    }
    own
}

#[interface(name = "org.freedesktop.NetworkManager.SecretAgent")]
impl Agent {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    async fn get_secrets(
        &self,
        connection: Settings,
        connection_path: OwnedObjectPath,
        setting_name: String,
        hints: Vec<String>,
        flags: u32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<Settings, Failed> {
        self.is_network_manager(bus, &header).await?;
        let (ends, ended) = async_channel::bounded(1);
        // Of two for the same the new one counts.
        cancel(&self.asks, |path, setting| *path == connection_path && setting == setting_name);
        let of = (connection_path, setting_name.clone(), ends.clone());
        self.asks.lock().unwrap_or_else(PoisonError::into_inner).push(of);
        let canceled = || Err(Failed::AgentCanceled("NetworkManager does not ask any more".into()));
        let ended = async { ended.recv().await.map_or_else(|_| canceled(), |()| canceled()) };
        let left = async {
            match header.sender() {
                Some(sender) => leaves(bus, sender).await,
                None => future::pending().await,
            }
            canceled()
        };
        let secrets = self.secrets(&connection, &setting_name, &hints, flags);
        let secrets = future::or(ended, future::or(secrets, left)).await;
        self.asks.lock().unwrap_or_else(PoisonError::into_inner).retain(|(.., other)| !other.same_channel(&ends));
        secrets
    }

    async fn cancel_get_secrets(
        &self,
        connection_path: OwnedObjectPath,
        setting_name: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_network_manager(bus, &header).await?;
        cancel(&self.asks, |path, setting| *path == connection_path && setting == setting_name);
        Ok(())
    }

    async fn save_secrets(
        &self,
        connection: Settings,
        _connection_path: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_network_manager(bus, &header).await?;
        let of = Of::read(&connection)?;
        for (setting, key, secret) in own(&connection) {
            of.save(&self.session, &setting, &key, &secret).await;
        }
        Ok(())
    }

    async fn delete_secrets(
        &self,
        connection: Settings,
        _connection_path: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), Failed> {
        self.is_network_manager(bus, &header).await?;
        let of = Of::read(&connection)?;
        let entry = Entry { schema: SCHEMA, attributes: &[("connection-uuid", &of.uuid)], label: "" };
        if let Err(error) = keyring::forget(&self.session, &entry).await {
            tracing::warn!("the secrets of a network that is gone are still kept: {}", name_of(&error));
        }
        Ok(())
    }
}

/// Is the agent of this user for every NetworkManager that comes, for as long as the system's bus is there. `session` is the
/// user's own, where the keyring is.
pub async fn serve(system: &Connection, session: &Connection, asker: &Asker) -> zbus::Result<()> {
    let asks = Asks::default();
    let agent = Agent { session: session.clone(), asker: asker.clone(), asks: asks.clone() };
    system.object_server().at(PATH, agent).await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, NETWORK_MANAGER)?
        .build();
    let mut owners = MessageStream::for_match_rule(rule, system, None).await?;
    if DBusProxy::new(system).await?.name_has_owner(NETWORK_MANAGER.try_into()?).await? {
        register(system).await;
    }
    while let Some(change) = owners.next().await {
        let (_, old, new): (String, String, String) = change?.body().deserialize()?;
        if !old.is_empty() {
            cancel(&asks, |_, _| true);
        }
        if !new.is_empty() {
            register(system).await;
        }
    }
    Ok(())
}

/// NetworkManager can have its name before it takes agents.
async fn register(bus: &Connection) {
    let mut waits = AGAIN.iter();
    loop {
        let method = "RegisterWithCapabilities";
        let body = &(IDENTIFIER, VPN_HINTS);
        let Err(error) = bus.call_method(Some(NETWORK_MANAGER), MANAGER_PATH, Some(MANAGER), method, body).await else {
            return;
        };
        let Some(wait) = waits.next() else {
            return tracing::warn!("NetworkManager asks somebody else for passwords: {}", name_of(&error));
        };
        Timer::after(*wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(all: &[(&str, Value<'_>)]) -> Setting {
        all.iter().map(|(name, value)| ((*name).to_owned(), value.try_to_owned().unwrap())).collect()
    }

    #[test]
    fn each_kind_of_network_wants_its_own_secrets() {
        let keys = |of: &[(&str, Value<'_>)], name: &str, hints: &[&str]| {
            let hints: Vec<_> = hints.iter().map(|hint| (*hint).to_owned()).collect();
            wanted(&setting(of), name, &hints).into_iter().map(|wanted| (wanted.key, wanted.flags)).collect::<Vec<_>>()
        };
        let one = |key: &str, flags| vec![(key.to_owned(), flags)];
        let management = |of: &'static str| ("key-mgmt", Value::from(of));
        assert_eq!(keys(&[management("sae"), ("psk-flags", 1u32.into())], WIFI, &["psk"]), one("psk", 1));
        let wep = [management("none"), ("wep-tx-keyidx", 2u32.into()), ("wep-key-flags", 1u32.into())];
        assert_eq!(keys(&wep, WIFI, &[]), one("wep-key2", 1));
        assert_eq!(keys(&[("eap", vec!["tls"].into())], ENTERPRISE, &[]), one("private-key-password", 0));
        assert_eq!(keys(&[("eap", vec!["peap"].into())], ENTERPRISE, &[]), one("password", 0));
        assert_eq!(keys(&[("eap", vec!["peap"].into())], ENTERPRISE, &["pin", "identity"]), one("pin", 0));
        assert_eq!(keys(&[("password-flags", 4u32.into())], ENTERPRISE, &[]), []);
        let data = HashMap::from([("password-flags", "1"), ("cert-pass-flags", "4"), ("remote", "example.org")]);
        assert_eq!(keys(&[("data", data.clone().into())], VPN, &["x-vpn-message:Hello"]), one("password", 1));
        assert_eq!(keys(&[("data", data.into())], VPN, &["otp"]), one("otp", 0));
        assert_eq!(keys(&[], "bridge", &[]), []);
    }
}
