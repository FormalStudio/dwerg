//! Joining a wireless network through NetworkManager: what is in reach, what each network asks for, and how far a join is.
//! An installer has no session yet, so whoever asks needs the system's bus only.
//!
//! The name of a network says where somebody is. It is in no error here and goes into no log.

pub mod activation;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Poll, Waker},
    time::Duration,
};

use activation::{NotBegun, ROOT, SERVICE, call, unless_gone};
use fs_network::NetworkManager;
pub use fs_network::{ConnectionState, DeviceKind, Security, SignalStrength, WifiNetwork};
use futures_lite::{Stream, StreamExt};
use zbus::{
    Connection, MessageStream,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";
const SAVED: &str = "org.freedesktop.NetworkManager.Settings";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const WIFI: &str = "802-11-wireless";
const SECURITY: &str = "802-11-wireless-security";
const EAP: &str = "802-1x";
/// `NM_SETTINGS_CONNECTION_FLAG_VOLATILE`.
const VOLATILE: u32 = 4;
/// How long a join takes at most.
const PATIENCE: Duration = Duration::from_secs(60);

/// A profile as NetworkManager has it.
type Settings = HashMap<String, Props>;
type Props = HashMap<String, OwnedValue>;

/// The wireless networks now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InReach {
    /// Whether the machine has a device for them that NetworkManager runs.
    pub has_device: bool,
    /// Whether that is on.
    pub is_on: bool,
    /// Those that are heard: the one in use first, then those that are known, each by how strong it is.
    pub networks: Vec<WifiNetwork>,
}

/// What a network asks for before it can be joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asks {
    /// Nothing: it is open, or known already.
    Nothing,
    /// A password.
    Password,
    /// A name with a password, or a certificate, which takes a profile of its own.
    Identity,
}

/// How far a join is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The device gets ready.
    Preparing,
    /// The network checks the password.
    Authenticating,
    /// The machine asks for an address.
    Addressing,
    /// It is looked at whether the internet can be reached.
    Checking,
}

impl Step {
    /// By `NMDeviceState`.
    fn of(state: u32) -> Option<Self> {
        match state {
            40 => Some(Self::Preparing),
            50 | 60 => Some(Self::Authenticating),
            70 => Some(Self::Addressing),
            80 | 90 => Some(Self::Checking),
            _ => None,
        }
    }
}

/// Why a network was not joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JoinError {
    /// It asks for a password, and none was given.
    #[error("the network needs a password")]
    NeedsPassword,
    /// The password is wrong.
    #[error("the password is wrong")]
    WrongPassword,
    /// It asks for a name or a certificate.
    #[error("the network needs a name or a certificate")]
    NeedsIdentity,
    /// It is not heard any more.
    #[error("the network is not in reach")]
    OutOfReach,
    /// The machine has no wireless device.
    #[error("the machine has no wireless device")]
    NoDevice,
    /// The network gave no address.
    #[error("the network gives no address")]
    NoAddress,
    /// Nothing came of it in time.
    #[error("the network does not answer in time")]
    Timeout,
    /// The profile that it was to be joined by is for something else now.
    #[error("the profile of the network has changed")]
    Changed,
    /// The user may not do this.
    #[error("the user may not join a network")]
    Refused,
    /// Anything else.
    #[error("the network could not be joined")]
    Other,
}

impl JoinError {
    /// By `NMDeviceStateReason`. A network does not say that a password is wrong: it asks again, or says nothing.
    fn of(why: u32, has_password: bool) -> Self {
        match why {
            7 | 11 if has_password => Self::WrongPassword,
            7 => Self::NeedsPassword,
            11 => Self::Timeout,
            53 => Self::OutOfReach,
            5 | 15..=17 => Self::NoAddress,
            _ => {
                tracing::warn!("a wireless network is not joined: {why}");
                Self::Other
            }
        }
    }
}

impl From<zbus::Error> for JoinError {
    fn from(error: zbus::Error) -> Self {
        let zbus::Error::MethodError(name, ..) = error else { return Self::Other };
        if name.ends_with(".PermissionDenied") || name.ends_with(".AccessDenied") {
            return Self::Refused;
        }
        tracing::warn!("a wireless network is not joined: {name}");
        Self::Other
    }
}

/// What a network asks for.
pub fn asks(network: &WifiNetwork) -> Asks {
    match () {
        () if network.known || !network.security.is_secured() => Asks::Nothing,
        () if network.security.is_enterprise() => Asks::Identity,
        () => Asks::Password,
    }
}

/// What a network with security of before WPA2 is called, since a lock alone says too much of it.
pub fn outdated(security: Security) -> Option<&'static str> {
    match security {
        Security::WpaPsk | Security::WpaEap => Some("WPA"),
        Security::Wep => Some("WEP"),
        _ => None,
    }
}

/// Whether a password for it can be one: WPA takes from 8 to 63 characters, or the key itself in 64 digits. WEP takes 5 or
/// 13 characters of ASCII, or the key itself in 10 or 26 digits.
pub fn can_be_password(security: Security, password: &str) -> bool {
    let is_key = password.bytes().all(|it| it.is_ascii_hexdigit());
    match security {
        Security::Wep => match password.len() {
            5 | 13 => password.is_ascii(),
            10 | 26 => is_key,
            _ => false,
        },
        Security::Sae => !password.is_empty(),
        _ => (8..=63).contains(&password.len()) || password.len() == 64 && is_key,
    }
}

/// What a join has begun.
#[derive(Clone)]
struct Begun {
    active: OwnedObjectPath,
    /// The profile that was made for it, for good or to try something.
    made: Option<OwnedObjectPath>,
}

/// Where a join goes.
struct To<'a> {
    device: OwnedObjectPath,
    name: &'a str,
    security: Security,
    /// Whether the device has to ask for it by its name, since it does not say that itself.
    is_hidden: bool,
}

#[derive(Clone, Default)]
enum Attempt {
    /// There is nothing to take back.
    #[default]
    None,
    /// NetworkManager has not answered yet. The answer is waited for even when the join is not, since only it says what
    /// there is to take back.
    Asked,
    Begun(Begun),
    Refused(JoinError),
}

/// The last join, which can have been dropped on its way.
#[derive(Default)]
struct Last {
    /// Which one it is.
    number: u64,
    attempt: Attempt,
    /// Who waits for NetworkManager's answer.
    waits: Vec<Waker>,
}

/// The wireless networks of the machine.
#[derive(Clone)]
pub struct Wifi {
    bus: Connection,
    manager: NetworkManager,
    owner: Option<String>,
    last: Arc<Mutex<Last>>,
}

fn lock(last: &Mutex<Last>) -> MutexGuard<'_, Last> {
    last.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Wifi {
    /// `owner` is the user that a joined network is saved for. Without one it is for everybody, which root may do only.
    pub async fn new(bus: &Connection, owner: Option<String>) -> zbus::Result<Self> {
        let manager = NetworkManager::connect(bus, owner.clone()).await?;
        Ok(Self { bus: bus.clone(), manager, owner, last: Arc::default() })
    }

    /// The networks now and each time that they change. Nothing is a machine without NetworkManager.
    pub fn changes(&self) -> impl Stream<Item = Option<InReach>> + use<> {
        self.manager.changes().map(|now| {
            now.map(|now| InReach {
                has_device: now.devices.iter().any(|device| device.kind == DeviceKind::Wifi && device.managed()),
                is_on: now.wifi_enabled,
                networks: now.networks.into_iter().filter(|network| network.visible).collect(),
            })
        })
    }

    /// Looks for networks. What is found comes with the [`changes`](Self::changes).
    pub async fn scan(&self) -> zbus::Result<()> {
        self.manager.request_scan().await
    }

    /// Turns the device on or off.
    pub async fn turn(&self, on: bool) -> zbus::Result<()> {
        self.manager.set_wifi_enabled(on).await
    }

    /// Joins a network, with this password or with what is known of it, and says how far it is. One that was not known and
    /// is not joined is not saved either, and what is saved of another changes only once it is joined. It ends another
    /// join that is on its way, and [`stop`](Self::stop) ends this one after it was dropped.
    ///
    /// Anybody can give an access point the name of this network. One with other security than `network` has is not it.
    pub async fn join(
        &self,
        network: &WifiNetwork,
        password: Option<&str>,
        tell: impl FnMut(Step),
    ) -> Result<(), JoinError> {
        match asks(network) {
            Asks::Identity => return Err(JoinError::NeedsIdentity),
            Asks::Password if password.is_none() => return Err(JoinError::NeedsPassword),
            _ => {}
        }
        self.stop().await.ok();
        let device = self.heard(&network.ssid, Some(network.security)).await?;
        let to = To { device, name: &network.ssid, security: network.security, is_hidden: false };
        self.join_to(to, password, tell).await
    }

    /// Joins a network that does not say its name, and so is in no list, as [`join`](Self::join) does. One of 802.1X needs a
    /// profile that is saved already.
    pub async fn join_hidden(
        &self,
        name: &str,
        security: Security,
        password: Option<&str>,
        tell: impl FnMut(Step),
    ) -> Result<(), JoinError> {
        self.stop().await.ok();
        let device = self.device(name).await?;
        self.join_to(To { device, name, security, is_hidden: true }, password, tell).await
    }

    /// Joins by a profile that is saved, as [`join`](Self::join) does, whatever else is saved for the same network. Another
    /// program can have changed it since, so it has to be for a network of this name with this security, and for no weaker one.
    pub async fn join_saved(
        &self,
        profile: &OwnedObjectPath,
        name: &str,
        security: Security,
        tell: impl FnMut(Step),
    ) -> Result<(), JoinError> {
        self.stop().await.ok();
        let device = self.device(name).await?;
        let mut states = activation::states(&self.bus, &device).await?;
        // The last thing before NetworkManager is asked: what is changed later is not seen.
        if !fits(&call(&self.bus, profile, PROFILE, "GetSettings", &()).await?, name, security) {
            return Err(JoinError::Changed);
        }
        let number = self.activate(profile.clone(), device);
        let joined = self.ends(number, &mut states, false, tell).await;
        self.is_over(number);
        joined
    }

    /// The device that hears a network, or any where none does.
    async fn device(&self, name: &str) -> Result<OwnedObjectPath, JoinError> {
        match self.heard(name, None).await {
            Err(JoinError::OutOfReach) => {
                let mut devices = self.manager.snapshot().await?.devices.into_iter();
                let device = devices.find(|device| device.kind == DeviceKind::Wifi && device.managed());
                Ok(device.ok_or(JoinError::NoDevice)?.path)
            }
            heard => heard,
        }
    }

    async fn join_to(&self, network: To<'_>, password: Option<&str>, tell: impl FnMut(Step)) -> Result<(), JoinError> {
        let mut states = activation::states(&self.bus, &network.device).await?;
        let (number, tried) = self.begin(&network, password).await?;
        let joined = self.ends(number, &mut states, password.is_some(), tell).await;
        if let (Ok(()), Some(profile)) = (joined, tried)
            && let Err(error) = self.keep(&profile, &network, password).await
        {
            // The network is joined all the same, until it is left.
            tracing::warn!("what a network was joined with is not saved: {}", JoinError::from(error));
        }
        self.is_over(number);
        joined
    }

    /// Follows a join to its end, and takes it back where that is none.
    async fn ends(
        &self,
        number: u64,
        states: &mut MessageStream,
        has_password: bool,
        mut tell: impl FnMut(Step),
    ) -> Result<(), JoinError> {
        // Without one somebody has stopped it.
        let begun = self.answered(number).await?.ok_or(JoinError::Other)?;
        let mut last = None;
        let tells = |state| {
            let step = Step::of(state);
            if step.is_some() && step != last {
                last = step;
                step.map(&mut tell);
            }
        };
        let joined = activation::follow(&self.bus, &begun.active, states, PATIENCE, tells).await;
        if joined.is_err() {
            undo(&self.bus, &begun).await.ok();
        }
        joined.map_err(|error| match error {
            NotBegun::Failed(why) => JoinError::of(why, has_password),
            NotBegun::Timeout => JoinError::Timeout,
            NotBegun::Bus(error) => error.into(),
        })
    }

    /// The device that hears a network with this security, or with any, or that has it saved and does not hear it.
    async fn heard(&self, name: &str, security: Option<Security>) -> Result<OwnedObjectPath, JoinError> {
        let now = self.manager.snapshot().await?;
        let devices = now.devices.iter().filter(|device| device.kind == DeviceKind::Wifi && device.managed());
        let devices: Vec<_> = devices.map(|device| &device.path).collect();
        if devices.is_empty() {
            return Err(JoinError::NoDevice);
        }
        for network in now.networks.iter().filter(|it| it.ssid == name && devices.contains(&&it.device)) {
            let is_it = match security {
                // There is one entry for each name, with the security of the strongest access point.
                Some(security) if network.visible && network.security != security => {
                    self.has_point(&network.device, name, security).await?
                }
                _ => true,
            };
            if is_it {
                return Ok(network.device.clone());
            }
        }
        Err(JoinError::OutOfReach)
    }

    /// Whether a device hears an access point of this name with this security.
    async fn has_point(&self, device: &OwnedObjectPath, name: &str, security: Security) -> zbus::Result<bool> {
        for point in call::<Vec<OwnedObjectPath>>(&self.bus, device, WIRELESS, "GetAllAccessPoints", &()).await? {
            // One can go while the others are looked at.
            let Ok(all) = call::<Props>(&self.bus, &point, PROPERTIES, "GetAll", &POINT).await else { continue };
            let ssid = all.get("Ssid").and_then(|ssid| Vec::<u8>::try_from(ssid.try_clone().ok()?).ok());
            if ssid.is_some_and(|ssid| String::from_utf8_lossy(&ssid) == name) && security_of(&all) == security {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What is saved of a network, to join it with this password or as it is.
    ///
    /// NetworkManager's `wpa-psk` and `wpa-eap` are for WPA2 and WPA3, and for WPA too where the profile does not say
    /// otherwise, which few do. One that can end on less than the network has is only used as it is, and only for a network
    /// that is heard. Who asks for WPA2 or WPA3 by name, or gives a password for it, gets that or nothing.
    async fn saved(
        &self,
        network: &To<'_>,
        password: Option<&str>,
    ) -> zbus::Result<Option<(OwnedObjectPath, Settings)>> {
        let is_as_it_is = !network.is_hidden && password.is_none();
        let mut wider = None;
        for path in call::<Vec<OwnedObjectPath>>(&self.bus, SETTINGS, SAVED, "ListConnections", &()).await? {
            // Another user's cannot be read.
            let Ok(all) = call::<Settings>(&self.bus, &path, PROFILE, "GetSettings", &()).await else { continue };
            let is_it = fits(&all, network.name, network.security);
            let is_wider = is_as_it_is && wider.is_none() && allows(&all, network.name, network.security);
            if !(is_it || is_wider) || is_temporary(&self.bus, &path).await {
                continue;
            }
            if is_it {
                return Ok(Some((path, all)));
            }
            wider = Some((path, all));
        }
        Ok(wider)
    }

    /// Has NetworkManager begin, by what is saved or by a new profile. Gives the number of the attempt, and the profile that
    /// what was tried goes into once it has worked.
    async fn begin(
        &self,
        network: &To<'_>,
        password: Option<&str>,
    ) -> Result<(u64, Option<OwnedObjectPath>), JoinError> {
        // Whoever gives a password does not expect a network that everybody can listen to.
        if password.is_some() && !network.security.is_secured() {
            return Err(JoinError::Other);
        }
        // And 802.1X has no password without a name.
        if password.is_some() && network.security.is_enterprise() {
            return Err(JoinError::NeedsIdentity);
        }
        let Some((path, mut all)) = self.saved(network, password).await? else {
            if network.security.is_enterprise() {
                return Err(JoinError::NeedsIdentity);
            }
            if network.security.is_secured() && password.is_none() {
                return Err(JoinError::NeedsPassword);
            }
            let new = self.profile(network, password)?;
            return Ok((self.add(new, network.device.clone(), "disk"), None));
        };
        let hidden = all.get(WIFI).and_then(|of| bool::try_from(of.get("hidden")?).ok());
        let hides = network.is_hidden && hidden != Some(true);
        if password.is_none() && !hides {
            return Ok((self.activate(path, network.device.clone()), None));
        }
        if password.is_none() {
            for setting in [SECURITY, EAP] {
                if !all.contains_key(setting) {
                    continue;
                }
                let secrets = call::<Settings>(&self.bus, &path, PROFILE, "GetSecrets", &setting).await;
                for (name, of) in secrets.unwrap_or_default() {
                    all.entry(name).or_default().extend(of);
                }
            }
        }
        change(&mut all, network.is_hidden, password)?;
        self.make_own(&mut all)?;
        Ok((self.add(all, network.device.clone(), "volatile"), Some(path)))
    }

    /// Makes another profile of what is saved, which only the owner may use. Its secrets go into no keyring.
    fn make_own(&self, all: &mut Settings) -> zbus::Result<()> {
        let uuid = std::fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(zbus::Error::from)?;
        let connection = all.entry("connection".into()).or_default();
        connection.insert("uuid".into(), own(uuid.trim())?);
        if let Some(owner) = &self.owner {
            connection.insert("permissions".into(), own(vec![format!("user:{owner}:")])?);
        }
        for of in all.values_mut() {
            let flags: Vec<_> =
                // The four keys of WEP have the same flags.
                of.keys().map(|key| format!("{}-flags", key.trim_end_matches(|it: char| it.is_ascii_digit()))).collect();
            for key in flags {
                if let Some(flags) = of.get_mut(&key) {
                    *flags = own(0_u32)?;
                }
            }
        }
        Ok(())
    }

    /// Writes what a network was joined with into the profile that is saved for it.
    async fn keep(&self, profile: &OwnedObjectPath, network: &To<'_>, password: Option<&str>) -> zbus::Result<()> {
        // It can have changed since, and be for another network now.
        let mut all = call::<Settings>(&self.bus, profile, PROFILE, "GetSettings", &()).await?;
        if !fits(&all, network.name, network.security) {
            tracing::warn!("what a network was joined with is not saved: its profile is for another one now");
            return Ok(());
        }
        change(&mut all, network.is_hidden, password)?;
        call(&self.bus, profile, PROFILE, "Update", &all).await
    }

    fn activate(&self, profile: OwnedObjectPath, device: OwnedObjectPath) -> u64 {
        let bus = self.bus.clone();
        self.ask(async move {
            let any = ObjectPath::from_static_str_unchecked("/");
            let active = call(&bus, ROOT, SERVICE, "ActivateConnection", &(profile, device, any)).await?;
            Ok(Begun { active, made: None })
        })
    }

    /// `persist` is NetworkManager's: `volatile` is a profile that is on no disk and goes with its connection.
    fn add(&self, profile: Settings, device: OwnedObjectPath, persist: &'static str) -> u64 {
        let bus = self.bus.clone();
        self.ask(async move {
            let any = ObjectPath::from_static_str_unchecked("/");
            let new = (profile, device, any, HashMap::from([("persist", Value::from(persist))]));
            let begun = call(&bus, ROOT, SERVICE, "AddAndActivateConnection2", &new).await?;
            let (made, active, _): (OwnedObjectPath, OwnedObjectPath, Props) = begun;
            Ok(Begun { active, made: Some(made) })
        })
    }

    /// Asks NetworkManager, and keeps what it answers.
    fn ask(&self, asks: impl Future<Output = zbus::Result<Begun>> + Send + 'static) -> u64 {
        let number = {
            let mut last = lock(&self.last);
            last.number += 1;
            last.attempt = Attempt::Asked;
            last.number
        };
        let (bus, last) = (self.bus.clone(), self.last.clone());
        let answers = async move {
            let answer = asks.await;
            let waits = {
                let mut last = lock(&last);
                (last.number == number).then(|| {
                    last.attempt = match &answer {
                        Ok(begun) => Attempt::Begun(begun.clone()),
                        Err(error) => Attempt::Refused(error.clone().into()),
                    };
                    std::mem::take(&mut last.waits)
                })
            };
            match (waits, answer) {
                (Some(waits), _) => waits.into_iter().for_each(Waker::wake),
                // Another join has begun at the same time, and nobody else knows of this one.
                (None, Ok(begun)) => _ = undo(&bus, &begun).await,
                (None, Err(_)) => {}
            }
        };
        self.bus.executor().spawn(answers, "joins a wireless network").detach();
        number
    }

    /// What the last join has begun, once NetworkManager has said so, or nothing where that is not the one of this number.
    async fn answered(&self, number: u64) -> Result<Option<Begun>, JoinError> {
        std::future::poll_fn(|cx| {
            let mut last = lock(&self.last);
            if last.number != number {
                return Poll::Ready(Ok(None));
            }
            match &last.attempt {
                Attempt::Asked => {}
                Attempt::Begun(begun) => return Poll::Ready(Ok(Some(begun.clone()))),
                Attempt::Refused(why) => return Poll::Ready(Err(*why)),
                Attempt::None => return Poll::Ready(Ok(None)),
            }
            if !last.waits.iter().any(|it| it.will_wake(cx.waker())) {
                last.waits.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await
    }

    fn is_over(&self, number: u64) {
        let mut last = lock(&self.last);
        if last.number == number {
            last.attempt = Attempt::None;
        }
    }

    /// A profile for a network that has none, which only the owner may use and change.
    fn profile(&self, network: &To<'_>, password: Option<&str>) -> zbus::Result<Settings> {
        let mut connection = HashMap::from([("id".into(), own(network.name)?), ("type".into(), own(WIFI)?)]);
        if let Some(owner) = &self.owner {
            connection.insert("permissions".into(), own(vec![format!("user:{owner}:")])?);
        }
        let wifi = HashMap::from([("ssid".into(), own(network.name.as_bytes())?)]);
        let mut all = Settings::from([("connection".into(), connection), (WIFI.into(), wifi)]);
        let management = match network.security {
            Security::Owe => Some("owe"),
            Security::Sae => Some("sae"),
            Security::Wep => Some("none"),
            _ => password.map(|_| "wpa-psk"),
        };
        if let Some(management) = management {
            let mut security = HashMap::from([("key-mgmt".into(), own(management)?)]);
            if network.security == Security::Wpa2Psk {
                security.insert("proto".into(), own(vec!["rsn"])?);
            }
            all.insert(SECURITY.into(), security);
        }
        change(&mut all, network.is_hidden, password)?;
        Ok(all)
    }

    /// Gives up on a [`join`](Self::join) that was dropped. It takes back what that has begun and the profile that it has
    /// made, and nothing that anybody else has saved for the same network.
    pub async fn stop(&self) -> zbus::Result<()> {
        let number = lock(&self.last).number;
        let done = match self.answered(number).await {
            Ok(Some(begun)) => undo(&self.bus, &begun).await,
            Ok(None) | Err(_) => Ok(()),
        };
        self.is_over(number);
        done
    }
}

/// Whether a profile goes with its connection, as the one does that a password was tried with. Once that has worked, the
/// profile that it was tried for has all of it.
pub async fn is_temporary(bus: &Connection, profile: &OwnedObjectPath) -> bool {
    let about = call::<Props>(bus, profile, PROPERTIES, "GetAll", &PROFILE).await;
    let flags = about.ok().and_then(|about| u32::try_from(about.get("Flags")?).ok());
    flags.unwrap_or_default() & VOLATILE != 0
}

/// The security of an access point by its `NM80211ApFlags` and `NM80211ApSecurityFlags`, in the classes of fs-network.
fn security_of(point: &Props) -> Security {
    let flags = |name| point.get(name).and_then(|flags| u32::try_from(flags).ok()).unwrap_or_default();
    let (wpa, rsn) = (flags("WpaFlags"), flags("RsnFlags"));
    match () {
        () if rsn & 0x2000 != 0 => Security::Wpa3SuiteB192,
        () if rsn & 0x200 != 0 => Security::Wpa2Eap,
        () if wpa & 0x200 != 0 => Security::WpaEap,
        () if rsn & 0x400 != 0 => Security::Sae,
        () if rsn & 0x100 != 0 => Security::Wpa2Psk,
        () if wpa & 0x100 != 0 => Security::WpaPsk,
        () if rsn & 0x1800 != 0 => Security::Owe,
        () if flags("Flags") & 1 != 0 => Security::Wep,
        () => Security::Open,
    }
}

fn own<'a>(value: impl Into<Value<'a>>) -> zbus::Result<OwnedValue> {
    Ok(value.into().try_to_owned()?)
}

/// The name of a profile's network.
fn name_of(all: &Settings) -> Option<String> {
    let ssid = Vec::<u8>::try_from(all.get(WIFI)?.get("ssid")?.try_clone().ok()?).ok()?;
    Some(String::from_utf8_lossy(&ssid).into_owned())
}

fn management(all: &Settings) -> Option<&str> {
    <&str>::try_from(all.get(SECURITY)?.get("key-mgmt")?).ok()
}

/// What a profile of WPA may use: `wpa`, and `rsn` for WPA2 and later. NetworkManager takes none for both.
fn protocols(all: &Settings) -> Vec<String> {
    let said = || Vec::<String>::try_from(all.get(SECURITY)?.get("proto")?.try_clone().ok()?).ok();
    let said = said().unwrap_or_default();
    if said.is_empty() { vec!["wpa".into(), "rsn".into()] } else { said }
}

/// Whether a profile can join the network of this name with this security, though it can join a weaker one of that name.
fn allows(all: &Settings, name: &str, security: Security) -> bool {
    let wider = match security {
        Security::Wpa2Psk | Security::Sae => "wpa-psk",
        Security::Wpa2Eap => "wpa-eap",
        _ => return false,
    };
    management(all) == Some(wider)
        && protocols(all).iter().any(|it| it == "rsn")
        && name_of(all).is_some_and(|it| it == name)
}

/// Whether a profile is for the network of this name with this security, and for no weaker one. NetworkManager takes a
/// profile without security for any open network of its name.
pub fn fits(all: &HashMap<String, HashMap<String, OwnedValue>>, name: &str, security: Security) -> bool {
    let management = management(all);
    let is_as_secure = match security {
        Security::Open => management.is_none(),
        Security::Owe => management == Some("owe"),
        Security::Wep => management == Some("none"),
        Security::WpaPsk => management == Some("wpa-psk") && protocols(all).iter().any(|it| it == "wpa"),
        Security::Wpa2Psk => management == Some("wpa-psk") && protocols(all).iter().all(|it| it == "rsn"),
        Security::Sae => management == Some("sae"),
        Security::WpaEap => management == Some("wpa-eap") && protocols(all).iter().any(|it| it == "wpa"),
        Security::Wpa2Eap => management == Some("wpa-eap") && protocols(all).iter().all(|it| it == "rsn"),
        Security::Wpa3SuiteB192 => management == Some("wpa-eap-suite-b-192"),
        Security::Unknown => false,
    };
    is_as_secure && name_of(all).is_some_and(|it| it == name)
}

/// Changes a profile to what a network is joined with.
fn change(all: &mut Settings, is_hidden: bool, password: Option<&str>) -> zbus::Result<()> {
    if is_hidden {
        all.entry(WIFI.into()).or_default().insert("hidden".into(), own(true)?);
    }
    if let Some(password) = password {
        let security = all.entry(SECURITY.into()).or_default();
        if security.get("key-mgmt").is_some_and(|it| <&str>::try_from(it).is_ok_and(|it| it == "none")) {
            security.insert("wep-key0".into(), own(password)?);
            // `NM_WEP_KEY_TYPE_KEY`: characters or digits, by how many there are.
            security.insert("wep-key-type".into(), own(1_u32)?);
            security.insert("wep-tx-keyidx".into(), own(0_u32)?);
        } else {
            security.insert("psk".into(), own(password)?);
        }
    }
    Ok(())
}

async fn undo(bus: &Connection, begun: &Begun) -> zbus::Result<()> {
    match &begun.made {
        // It ends with its profile.
        Some(made) => unless_gone(call(bus, made, PROFILE, "Delete", &()).await),
        None => activation::end(bus, &begun.active).await,
    }
}
