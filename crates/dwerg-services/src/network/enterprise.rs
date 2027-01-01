//! Profiles of 802.1X: wireless networks where each user has a name and a password, or a certificate. NetworkManager keeps
//! them, and their secrets as [`Keeps`] says. Nothing of them is in a file of Dwerg's.

use std::{
    ffi::OsStr,
    fmt,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use dwerg_setup::wifi::{Security, fits, is_temporary};
use fs_dbus::{Props, prop};
use zbus::{Connection, zvariant::OwnedObjectPath};
use zeroize::Zeroizing;

use super::{PROFILE, SAVED, SETTINGS, Settings, call, is_refused, owner, uuid, value};

const CONNECTION: &str = "connection";
const WIFI: &str = "802-11-wireless";
const SECURITY: &str = "802-11-wireless-security";
const EAP: &str = "802-1x";
/// What a path of a file has before it, and a zero behind it.
const FILE: &str = "file://";
/// The secret of a key that has none.
const NOT_REQUIRED: u32 = 4;

/// What proves to the network who the user is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    /// PEAP, with a password by MSCHAPv2.
    Peap,
    /// Tunnelled TLS, with a password.
    Ttls(Inner),
    /// A certificate of the user's own.
    Tls {
        /// The file that it is in.
        certificate: PathBuf,
        /// The file of its private key. It can be the same one.
        key: PathBuf,
    },
}

/// How the password goes through the tunnel of [`Method::Ttls`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Inner {
    /// As it is.
    #[default]
    Pap,
    /// CHAP.
    Chap,
    /// MSCHAP.
    Mschap,
    /// MSCHAPv2.
    Mschapv2,
}

impl Inner {
    const ALL: [(Self, &str); 4] =
        [(Self::Pap, "pap"), (Self::Chap, "chap"), (Self::Mschap, "mschap"), (Self::Mschapv2, "mschapv2")];

    fn name(self) -> &'static str {
        Self::ALL.iter().find(|(inner, _)| *inner == self).map_or("pap", |(_, name)| name)
    }
}

/// How the user knows that it is the real network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Authority {
    /// The certificate that has signed the network's own is in this file.
    File(PathBuf),
    /// Any authority that the system trusts. Anybody can have a certificate of one, so this needs [`Enterprise::server`].
    System,
    /// The user has said that it is not to be looked at. Anybody can then say to be the network and hear the password.
    Unchecked,
}

/// Who keeps the secret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keeps {
    /// The user's keyring, by the secret agent of the session.
    #[default]
    Keyring,
    /// NetworkManager, in a file that only root can read. The network is there before anybody has logged in.
    NetworkManager,
    /// Nobody: the user is asked each time.
    Nobody,
}

impl Keeps {
    /// `NMSettingSecretFlags`.
    fn flags(self) -> u32 {
        match self {
            Self::NetworkManager => 0,
            Self::Keyring => 1,
            Self::Nobody => 2,
        }
    }

    fn of(flags: u32) -> Self {
        match flags {
            flags if flags & 2 != 0 => Self::Nobody,
            flags if flags & 1 != 0 => Self::Keyring,
            _ => Self::NetworkManager,
        }
    }
}

/// A network of 802.1X.
#[derive(Clone, PartialEq, Eq)]
pub struct Enterprise {
    /// The name of the network.
    pub network: String,
    /// Who the user is to it.
    pub identity: String,
    /// Who anybody can hear that they are, or nothing for the same.
    pub anonymous: String,
    /// What proves that.
    pub method: Method,
    /// What proves that it is the network.
    pub authority: Authority,
    /// The domain that the name of the network's server has to be in, or several with a `;` between them. Nothing is any,
    /// which [`Authority::System`] does not take.
    pub server: String,
    /// The password, or that of the private key. Nothing leaves the one that is kept, and [`read`] never has it.
    pub secret: Option<Zeroizing<String>>,
    /// Who keeps it.
    pub keeps: Keeps,
    /// Whether the network does not say its name, so that the device has to ask for it.
    pub hidden: bool,
}

impl fmt::Debug for Enterprise {
    /// Without what says who or where somebody is.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut all = f.debug_struct("Enterprise");
        all.field("keeps", &self.keeps).field("has_secret", &self.secret.is_some()).finish_non_exhaustive()
    }
}

/// Why a profile was not read or saved.
#[derive(Debug, thiserror::Error)]
pub enum EnterpriseError {
    /// The name of the network is empty or longer than one can be.
    #[error("the network has no valid name")]
    Network,
    /// It does not say who the user is.
    #[error("the profile has no identity")]
    Identity,
    /// The domain of the server is not one, or is missing where any authority of the system is trusted.
    #[error("the profile has no valid domain of the server")]
    Server,
    /// A certificate or a key is not there, or has no whole path.
    #[error("a file of the profile cannot be read")]
    File(PathBuf),
    /// The profile has a method or a kind of certificate that is not here. It is not changed.
    #[error("the profile has something that is not known here")]
    Unknown,
    /// The user may not change it.
    #[error("the user may not change the profile")]
    Refused,
    /// Anything else that NetworkManager says.
    #[error("NetworkManager did not take the profile")]
    Bus(#[source] zbus::Error),
}

impl From<zbus::Error> for EnterpriseError {
    fn from(error: zbus::Error) -> Self {
        if is_refused(&error) { Self::Refused } else { Self::Bus(error) }
    }
}

/// A profile that is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// What NetworkManager has for it.
    pub path: OwnedObjectPath,
    /// The name of its network.
    pub network: String,
}

fn file(path: &Path) -> Vec<u8> {
    [FILE.as_bytes(), path.as_os_str().as_bytes(), &[0]].concat()
}

/// The file that a certificate is in. NetworkManager can have the certificate itself there, or one of a smart card.
fn path_of(of: &Props, key: &str) -> Result<Option<PathBuf>, EnterpriseError> {
    let Some(bytes) = prop::<Vec<u8>>(of, key).filter(|bytes| !bytes.is_empty()) else { return Ok(None) };
    let path = bytes.strip_prefix(FILE.as_bytes()).and_then(|path| path.strip_suffix(&[0]));
    path.map(|path| Some(std::ffi::OsString::from_vec(path.to_vec()).into())).ok_or(EnterpriseError::Unknown)
}

/// Whether it is a domain that somebody can own. All of `org` is in the domain `org`.
fn is_domain(name: &str) -> bool {
    name.contains('.') && is_host_name(name)
}

pub(super) fn is_host_name(name: &str) -> bool {
    let is_part = |part: &str| {
        let is_plain = part.bytes().all(|it| it.is_ascii_alphanumeric() || it == b'-');
        (1..=63).contains(&part.len()) && is_plain && !part.starts_with('-') && !part.ends_with('-')
    };
    name.len() <= 253 && name.split('.').all(is_part)
}

/// Every key of the setting that [`Enterprise`] says. The others of a profile stay as they are.
const SAID: [&str; 17] = [
    "eap",
    "identity",
    "anonymous-identity",
    "phase2-auth",
    "phase2-autheap",
    "ca-cert",
    "ca-cert-password",
    "ca-path",
    "system-ca-certs",
    "domain-suffix-match",
    "client-cert",
    "private-key",
    "password",
    "password-flags",
    "password-raw",
    "private-key-password",
    "private-key-password-flags",
];

impl Enterprise {
    fn check(&self) -> Result<(), EnterpriseError> {
        if !(1..=32).contains(&self.network.len()) {
            return Err(EnterpriseError::Network);
        }
        if self.identity.trim().is_empty() {
            return Err(EnterpriseError::Identity);
        }
        if self.server.is_empty() && self.authority == Authority::System
            || !self.server.is_empty() && !self.server.split(';').all(is_domain)
        {
            return Err(EnterpriseError::Server);
        }
        let mut files: Vec<&PathBuf> = Vec::new();
        if let Authority::File(authority) = &self.authority {
            files.push(authority);
        }
        if let Method::Tls { certificate, key } = &self.method {
            files.extend([certificate, key]);
        }
        match files.into_iter().find(|file| !file.is_absolute() || !file.is_file()) {
            Some(file) => Err(EnterpriseError::File(file.clone())),
            None => Ok(()),
        }
    }

    /// Its keys of 802.1X.
    fn setting(&self) -> zbus::Result<Props> {
        let mut all = Props::new();
        let mut put = |key: &str, value| all.insert(key.to_owned(), value);
        put("identity", value(&*self.identity)?);
        if !self.anonymous.is_empty() {
            put("anonymous-identity", value(&*self.anonymous)?);
        }
        if !self.server.is_empty() {
            put("domain-suffix-match", value(&*self.server)?);
        }
        match &self.authority {
            Authority::File(path) => _ = put("ca-cert", value(file(path))?),
            Authority::System => _ = put("system-ca-certs", value(true)?),
            Authority::Unchecked => {}
        }
        let (eap, inner, secret) = match &self.method {
            Method::Peap => ("peap", Some(Inner::Mschapv2), "password"),
            Method::Ttls(inner) => ("ttls", Some(*inner), "password"),
            Method::Tls { certificate, key } => {
                put("client-cert", value(file(certificate))?);
                put("private-key", value(file(key))?);
                ("tls", None, "private-key-password")
            }
        };
        put("eap", value(vec![eap])?);
        if let Some(inner) = inner {
            put("phase2-auth", value(inner.name())?);
        }
        let has_none =
            matches!(self.method, Method::Tls { .. }) && self.secret.as_ref().is_some_and(|it| it.is_empty());
        put(&format!("{secret}-flags"), value(if has_none { NOT_REQUIRED } else { self.keeps.flags() })?);
        if let Some(it) = self.secret.as_ref().filter(|it| !it.is_empty() && self.keeps != Keeps::Nobody) {
            put(secret, value(it.as_str())?);
        }
        Ok(all)
    }

    /// Writes it into a profile, which can be a new one.
    fn write(&self, all: &mut Settings, security: Security, is_new: bool) -> zbus::Result<()> {
        let connection = all.entry(CONNECTION.into()).or_default();
        connection.insert("type".into(), value(WIFI)?);
        connection.insert("id".into(), value(&*self.network)?);
        let wifi = all.entry(WIFI.into()).or_default();
        wifi.insert("ssid".into(), value(self.network.as_bytes())?);
        wifi.insert("hidden".into(), value(self.hidden)?);
        // NetworkManager itself asks for all else that 192 bits need.
        let management = if security == Security::Wpa3SuiteB192 { "wpa-eap-suite-b-192" } else { "wpa-eap" };
        let protects = all.entry(SECURITY.into()).or_default();
        protects.insert("key-mgmt".into(), value(management)?);
        match security {
            // Without it `wpa-eap` is for WPA too.
            Security::Wpa2Eap if is_new => _ = protects.insert("proto".into(), value(vec!["rsn"])?),
            Security::WpaEap => _ = protects.remove("proto"),
            _ => {}
        }
        let eap = all.entry(EAP.into()).or_default();
        eap.retain(|key, _| !SAID.contains(&&**key));
        eap.extend(self.setting()?);
        Ok(())
    }

    fn of(all: &Settings) -> Result<Self, EnterpriseError> {
        let (Some(eap), Some(wifi)) = (all.get(EAP), all.get(WIFI)) else { return Err(EnterpriseError::Unknown) };
        let text = |key: &str| prop::<String>(eap, key).unwrap_or_default();
        let methods = prop::<Vec<String>>(eap, "eap").unwrap_or_default();
        let inner = [text("phase2-auth"), text("phase2-autheap")].into_iter().find(|inner| !inner.is_empty());
        let method = match (methods.first().map(String::as_str), inner.as_deref()) {
            (Some("peap"), None | Some("mschapv2")) => Method::Peap,
            (Some("ttls"), Some(name)) => {
                // One that is EAP again is another one than that of the same name.
                let is_plain = text("phase2-autheap").is_empty();
                let inner = Inner::ALL.iter().find(|(_, own)| is_plain && *own == name);
                Method::Ttls(inner.ok_or(EnterpriseError::Unknown)?.0)
            }
            (Some("tls"), _) => match (path_of(eap, "client-cert")?, path_of(eap, "private-key")?) {
                (Some(certificate), Some(key)) => Method::Tls { certificate, key },
                (None, Some(key)) => Method::Tls { certificate: key.clone(), key },
                _ => return Err(EnterpriseError::Unknown),
            },
            _ => return Err(EnterpriseError::Unknown),
        };
        if !text("ca-path").is_empty() {
            return Err(EnterpriseError::Unknown);
        }
        let authority = match path_of(eap, "ca-cert")? {
            Some(path) => Authority::File(path),
            None if prop(eap, "system-ca-certs").unwrap_or_default() => Authority::System,
            None => Authority::Unchecked,
        };
        let secret = if matches!(method, Method::Tls { .. }) { "private-key-password-flags" } else { "password-flags" };
        let ssid = prop::<Vec<u8>>(wifi, "ssid").unwrap_or_default();
        Ok(Self {
            network: OsStr::from_bytes(&ssid).to_string_lossy().into_owned(),
            identity: text("identity"),
            anonymous: text("anonymous-identity"),
            method,
            authority,
            server: text("domain-suffix-match"),
            secret: None,
            keeps: Keeps::of(prop(eap, secret).unwrap_or_default()),
            hidden: prop(wifi, "hidden").unwrap_or_default(),
        })
    }
}

/// The profiles of 802.1X that are saved and that the user can see, by the names of their networks.
pub async fn profiles(bus: &Connection) -> zbus::Result<Vec<Profile>> {
    let mut all = Vec::new();
    for path in call::<Vec<OwnedObjectPath>>(bus, SETTINGS, SAVED, "ListConnections", &()).await? {
        // Another user's cannot be read.
        let Ok(settings) = call::<Settings>(bus, &path, PROFILE, "GetSettings", &()).await else { continue };
        let Some(wifi) = settings.get(WIFI).filter(|_| settings.contains_key(EAP)) else { continue };
        if is_temporary(bus, &path).await {
            continue;
        }
        let ssid = prop::<Vec<u8>>(wifi, "ssid").unwrap_or_default();
        all.push(Profile { path, network: String::from_utf8_lossy(&ssid).into_owned() });
    }
    all.sort_by_key(|profile| profile.network.to_lowercase());
    Ok(all)
}

/// What a profile says, without its secret.
pub async fn read(bus: &Connection, profile: &OwnedObjectPath) -> Result<Enterprise, EnterpriseError> {
    Enterprise::of(&call::<Settings>(bus, profile, PROFILE, "GetSettings", &()).await?)
}

/// Saves a profile, in the place of another one or as a new one that is the user's own. `security` is what the network has.
/// A new profile for WPA2 joins nothing weaker, and one that was saved keeps what it may join. To join it is [`join`](crate::machine::network::join) without a password.
pub async fn save(
    bus: &Connection,
    what: &Enterprise,
    security: Security,
    profile: Option<&OwnedObjectPath>,
) -> Result<OwnedObjectPath, EnterpriseError> {
    what.check()?;
    if let Some(profile) = profile {
        let mut all = call::<Settings>(bus, profile, PROFILE, "GetSettings", &()).await?;
        // What is there and not known here would be lost.
        Enterprise::of(&all)?;
        what.write(&mut all, security, false)?;
        // NetworkManager keeps the secrets that it has where none is given.
        call::<()>(bus, profile, PROFILE, "Update", &all).await?;
        return Ok(profile.clone());
    }
    let mut all = Settings::new();
    let connection = all.entry(CONNECTION.into()).or_default();
    connection.insert("uuid".into(), value(uuid()?)?);
    if let Some(owner) = owner() {
        connection.insert("permissions".into(), value(vec![format!("user:{owner}:")])?);
    }
    what.write(&mut all, security, true)?;
    Ok(call(bus, SETTINGS, SAVED, "AddConnection", &all).await?)
}

/// Saves a profile again that a join has made and that did not work, for the next try. Another program can have changed it
/// since: one that is not for this network with this security any more, or that is gone, stays as it is, and there is a new
/// one.
pub async fn save_again(
    bus: &Connection,
    what: &Enterprise,
    security: Security,
    made: &OwnedObjectPath,
) -> Result<OwnedObjectPath, EnterpriseError> {
    let all = call::<Settings>(bus, made, PROFILE, "GetSettings", &()).await;
    let is_it = all.is_ok_and(|all| fits(&all, &what.network, security));
    save(bus, what, security, is_it.then_some(made)).await
}
