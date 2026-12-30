//! What NetworkManager has beside the networks to join: the page that a network wants signed in on, and the profiles of
//! 802.1X. The name of a network says where somebody is, and so it is in what the user sees and in no log.

pub mod connection;
mod enterprise;

use std::{collections::HashMap, time::Duration};

use async_io::Timer;
use fs_dbus::{Props, Watched, prop, watch};
use futures_lite::{StreamExt, future};
use serde::de::DeserializeOwned;
use zbus::{
    Connection, MatchRule,
    message::Type,
    zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Type as Signature, Value},
};

pub use enterprise::{
    Authority, Enterprise, EnterpriseError, Inner, Keeps, Method, Profile, profiles, read, save, save_again,
};

use crate::{
    bus::name_of,
    notify::{self, Notification, Press, Presses, Shown},
};

pub(crate) const SERVICE: &str = "org.freedesktop.NetworkManager";
pub(crate) const ROOT: &str = "/org/freedesktop/NetworkManager";
pub(crate) const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";
pub(crate) const SAVED: &str = "org.freedesktop.NetworkManager.Settings";
pub(crate) const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
pub(crate) const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
pub(crate) const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
pub(crate) const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";

/// A profile as NetworkManager has it.
pub(crate) type Settings = HashMap<String, Props>;

/// Asks NetworkManager for something.
pub(crate) async fn call<T: DeserializeOwned + Signature>(
    bus: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl serde::Serialize + DynamicType),
) -> zbus::Result<T> {
    bus.call_method(Some(SERVICE), path, Some(interface), method, body).await?.body().deserialize()
}

/// The properties of one of its objects.
pub(crate) async fn properties(bus: &Connection, path: &str, interface: &str) -> zbus::Result<Props> {
    call(bus, path, "org.freedesktop.DBus.Properties", "GetAll", &interface).await
}

/// A value that no file descriptor is in, which is the only one that cannot be had this way.
pub(crate) fn value<'a>(value: impl Into<Value<'a>>) -> zbus::Result<OwnedValue> {
    Ok(value.into().try_to_owned()?)
}

/// `NMConnectivityState`.
const PORTAL: u32 = 2;
const FULL: u32 = 4;

/// How often it is looked at whether the user has signed in, after they have gone there. NetworkManager itself looks every
/// few minutes.
const AGAIN: Duration = Duration::from_secs(5);
/// For how long.
const TRIES: u32 = 120;

const ICON: &str = "network-wireless-acquiring-symbolic";
const SIGN_IN: [&str; 2] = ["sign-in", "Sign In"];

/// How far the machine gets.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reach {
    connectivity: u32,
    /// The connection that everything goes through.
    through: Option<OwnedObjectPath>,
    /// The name of its network, or its own where that has none.
    name: String,
    /// What NetworkManager asks for to find out, which such a network answers with its own page.
    checks: String,
}

struct Reaches(Connection);

impl Watched for Reaches {
    type State = Reach;
    type View = Reach;
    const SERVICE: &'static str = SERVICE;
    const QUIET: Duration = Duration::from_millis(50);

    fn rule(&self) -> zbus::Result<MatchRule<'static>> {
        Ok(MatchRule::builder().msg_type(Type::Signal).sender(SERVICE)?.path(ROOT)?.build())
    }

    async fn read(&self) -> zbus::Result<Reach> {
        let root = properties(&self.0, ROOT, SERVICE).await?;
        let through = prop::<OwnedObjectPath>(&root, "PrimaryConnection").filter(|path| path.as_str() != "/");
        // It can end meanwhile, and there is a signal of that.
        let active = match &through {
            Some(path) => properties(&self.0, path, ACTIVE).await.unwrap_or_default(),
            None => Props::new(),
        };
        let connectivity = prop::<u32>(&root, "Connectivity").unwrap_or_default();
        // The user can have given the profile another name than the network has.
        let network = match prop::<OwnedObjectPath>(&active, "Connection").filter(|_| connectivity == PORTAL) {
            Some(profile) => {
                let all = call::<Settings>(&self.0, &profile, PROFILE, "GetSettings", &()).await.unwrap_or_default();
                all.get("802-11-wireless").and_then(|of| prop::<Vec<u8>>(of, "ssid"))
            }
            None => None,
        };
        let network = network.map(|ssid| String::from_utf8_lossy(&ssid).into_owned());
        Ok(Reach {
            connectivity,
            through,
            name: network.or_else(|| prop(&active, "Id")).unwrap_or_default(),
            checks: prop(&root, "ConnectivityCheckUri").unwrap_or_default(),
        })
    }

    fn view(&self, state: &Reach) -> Reach {
        state.clone()
    }
}

/// A network that the user was told to sign in on.
struct Told {
    through: OwnedObjectPath,
    /// Its notification, or 0 once it is away.
    notice: Shown,
    checks: String,
}

/// The page to sign in on: only what a browser asks a network for.
fn page(checks: &str) -> Option<String> {
    let url = url::Url::parse(checks).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.into())
}

/// A network that wants to be signed in on.
#[derive(Clone, PartialEq, Eq)]
pub struct SignIn {
    /// Its name.
    pub network: String,
    /// What a browser opens to get to its page.
    pub page: String,
}

impl std::fmt::Debug for SignIn {
    /// Without where somebody is.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

/// Tells of the network that wants to be signed in on, now and each time that it changes, or of none. NetworkManager looks
/// every few seconds while there is one, so whoever shows it drops this when they do not. It returns when the bus has gone.
pub async fn follow_sign_in(system: &Connection, mut hear: impl FnMut(Option<SignIn>)) -> zbus::Result<()> {
    let mut reaches = std::pin::pin!(watch(system.clone(), Reaches(system.clone())));
    let mut told: Option<Option<SignIn>> = None;
    loop {
        let reach = async { Some(reaches.next().await) };
        let again = async {
            if !matches!(told, Some(Some(_))) {
                return future::pending().await;
            }
            Timer::after(AGAIN).await;
            None
        };
        let happened = future::or(reach, again).await;
        match happened {
            None => _ = call::<u32>(system, ROOT, SERVICE, "CheckConnectivity", &()).await,
            Some(None) => return Ok(()),
            Some(Some(reach)) => {
                let reach = reach.filter(|reach| reach.connectivity == PORTAL && reach.through.is_some());
                let now = reach.and_then(|reach| Some(SignIn { page: page(&reach.checks)?, network: reach.name }));
                if told.as_ref() != Some(&now) {
                    told = Some(now.clone());
                    hear(now);
                }
            }
        }
    }
}

/// Opens the page of a network in the user's browser. `token` lets that come to the front, and can be empty.
pub async fn open_sign_in(user: &Connection, what: &SignIn, token: &str) -> zbus::Result<()> {
    open(user, &what.page, token).await
}

/// Tells the user once of each connection that wants to be signed in on, with a button that opens its page in the browser,
/// until the internet is there. It returns when a bus has gone.
pub async fn tell(system: &Connection, user: &Connection) -> zbus::Result<()> {
    let mut presses = Presses::new(user).await?;
    let mut reaches = std::pin::pin!(watch(system.clone(), Reaches(system.clone())));
    let mut told: Option<Told> = None;
    // How often it is still looked at whether the user has signed in.
    let mut tries = 0;
    // What nobody could be told of yet, as before there is anybody who shows notifications.
    let mut untold: Option<Reach> = None;
    enum Happened {
        Reaches(Option<Reach>),
        Pressed(Press),
        Again,
    }
    loop {
        let reach = async { reaches.next().await.map(Happened::Reaches) };
        let press = async { presses.next().await.map(Happened::Pressed) };
        let again = async {
            if tries == 0 && untold.is_none() {
                return future::pending().await;
            }
            Timer::after(AGAIN).await;
            Some(untold.clone().map_or(Happened::Again, |reach| Happened::Reaches(Some(reach))))
        };
        let happened = future::or(reach, future::or(press, again)).await;
        match happened {
            None => return Ok(()),
            Some(Happened::Reaches(reach)) => {
                untold = None;
                let through = reach.as_ref().and_then(|reach| reach.through.as_ref());
                let is_over = reach.as_ref().is_some_and(|reach| reach.connectivity == FULL);
                if let Some(of) = &mut told
                    && (is_over || through != Some(&of.through))
                {
                    tries = 0;
                    notify::close(user, &std::mem::take(&mut of.notice)).await;
                }
                if told.as_ref().is_some_and(|of| through != Some(&of.through)) {
                    told = None;
                }
                if let Some(reach) = reach
                    && let Reach { connectivity: PORTAL, through: Some(through), name, checks } = &reach
                    && told.is_none()
                    && let Some(checks) = page(checks)
                {
                    let title =
                        if name.is_empty() { "Sign in to the Network".into() } else { format!("Sign in to {name}") };
                    let body = "The internet is there once you have.";
                    let buttons = &[["default", SIGN_IN[1]], SIGN_IN];
                    let what = Notification {
                        icon: ICON,
                        title: &title,
                        body,
                        buttons,
                        stays: true,
                        ..Notification::default()
                    };
                    match notify::show(user, what).await {
                        shown if shown.is_none() => untold = Some(reach),
                        notice => told = Some(Told { through: through.clone(), notice, checks }),
                    }
                }
            }
            Some(Happened::Pressed(Press { notice, action, token })) => {
                let Some(of) = told.as_ref().filter(|of| of.notice == notice) else { continue };
                if action != SIGN_IN[0] && action != "default" {
                    continue;
                }
                if let Err(error) = open(user, &of.checks, &token).await {
                    tracing::warn!("the page to sign in on is not opened: {}", name_of(&error));
                }
                tries = TRIES;
            }
            Some(Happened::Again) => {
                tries -= 1;
                // What comes of it is a change of its properties.
                call::<u32>(system, ROOT, SERVICE, "CheckConnectivity", &()).await.ok();
            }
        }
    }
}

/// Opens an address in the browser that the user has chosen.
async fn open(user: &Connection, url: &str, token: &str) -> zbus::Result<()> {
    let portal = "org.freedesktop.portal.Desktop";
    let mut options = HashMap::<&str, Value<'_>>::new();
    if !token.is_empty() {
        options.insert("activation_token", token.into());
    }
    let (path, interface) = ("/org/freedesktop/portal/desktop", "org.freedesktop.portal.OpenURI");
    user.call_method(Some(portal), path, Some(interface), "OpenURI", &("", url, options)).await.map(drop)
}

/// Whether NetworkManager's error is that polkit does not let the user.
pub(crate) fn is_refused(error: &zbus::Error) -> bool {
    let zbus::Error::MethodError(name, ..) = error else { return false };
    name.ends_with(".PermissionDenied") || name.ends_with(".AccessDenied")
}

/// The user's own name on the machine, for what only they may use and change.
pub(crate) fn owner() -> Option<String> {
    std::env::var("USER").ok().filter(|name| !name.is_empty())
}

/// The path of no object.
pub(crate) fn nothing() -> ObjectPath<'static> {
    ObjectPath::from_static_str_unchecked("/")
}

/// A number of a profile that no other one has.
pub(crate) fn uuid() -> zbus::Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(zbus::Error::from)?.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::page;

    #[test]
    fn only_a_page_of_the_web_is_opened() {
        assert_eq!(page("http://ping.example.org/check.txt").as_deref(), Some("http://ping.example.org/check.txt"));
        for no in ["", "file:///etc/passwd", "javascript:alert(1)", "example.org"] {
            assert_eq!(page(no), None, "{no}");
        }
    }
}
