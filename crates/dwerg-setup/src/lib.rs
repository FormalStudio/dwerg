//! What an installer and the Settings app both set on a machine: its time, its language, its name, its keyboard and its
//! users. Must never know a view, or need a session of Dwerg: it has the system's bus and files only.
//!
//! Each `*Service` is one of systemd's on the bus that it is given. `read` asks it for everything at once, `changes` says
//! when that is worth doing again, and the rest set something. Those wait for as long as polkit asks the user, so the
//! connection should have no `method_timeout`, and [`Error::Refused`] is what comes back when the user says no.
//!
//! [`Users`] is AccountsService's in the same way, and [`Sessions`] who of them is logged in, with the way from one to the
//! next.
//!
//! [`wifi`] joins a wireless network, and needs no more than that either.
//!
//! [`Zones`] is the list of time zones, and [`map`] what a map of the world is drawn from.
#![warn(missing_docs)]

mod host;
mod keyboard;
mod locale;
pub mod map;
mod sessions;
mod time;
mod users;
pub mod wifi;
mod zones;

use std::collections::HashMap;

use icu_normalizer::DecomposingNormalizerBorrowed;
use zbus::{
    Connection,
    fdo::{PropertiesChangedStream, PropertiesProxy},
    zvariant::{DynamicType, OwnedValue},
};

pub use host::{Host, HostService, host_name_of};
pub use keyboard::{KeyboardService, Layout, layouts};
pub use locale::{LocaleName, LocaleService, LocaleSettings, first_weekday, installed_locales, installed_locales_in};
pub use map::Place;
pub use sessions::{Session, Sessions};
pub use time::{TimeService, TimeSettings};
pub use users::{
    Account, AccountKind, Avatar, Hint, NewAccount, NewPassword, Passwd, Secret, Strength, Users, is_login, login_of,
    strength,
};
pub use zones::{Country, Offset, Zone, Zones};

/// Why something was not read or set.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The user closed polkit's question or could not answer it, or its rules do not let them.
    #[error("the user did not allow it")]
    Refused,
    /// polkit has to ask, and nothing in this session shows its questions.
    #[error("nothing here can ask the user")]
    NobodyAsks,
    /// The machine does not have the service.
    #[error("the machine has no {0}")]
    Missing(&'static str),
    /// The service does not take the value, by its own words.
    #[error("not a valid value: {0}")]
    Invalid(String),
    /// The clock cannot be set while the network sets it.
    #[error("the network sets the clock")]
    SetByNetwork,
    /// The machine has nothing that sets its clock by the network.
    #[error("the machine cannot set its clock by the network")]
    NoNetworkTime,
    /// The old password is not right.
    #[error("the password is wrong")]
    WrongPassword,
    /// The system takes no such password, or not now, by its own words.
    #[error("the system does not take the password: {0}")]
    NotTaken(String),
    /// Somebody has that user name.
    #[error("the user name is taken")]
    NameTaken,
    /// Nobody could change anything of the system without this administrator.
    #[error("there is no other administrator")]
    LastAdministrator,
    /// The new user is there as asked for, and only cannot be read back.
    #[error("the user is added, but the system does not say how")]
    Unread,
    /// Somebody who is logged in cannot be removed.
    #[error("the user is logged in")]
    LoggedIn,
    /// The file is no picture that can be read.
    #[error("no picture: {0}")]
    NoPicture(String),
    /// The session has not said that it is locked.
    #[error("the session does not lock")]
    NotLocked,
    /// What this session was started from has no login screen beside it.
    #[error("no login screen can come beside this session")]
    NoLoginScreen,
    /// It was asked for, and is not seen.
    #[error("the login screen does not come")]
    NotSeen,
    /// Something of the system itself.
    #[error(transparent)]
    System(#[from] std::io::Error),
    /// Anything else that the bus says.
    #[error(transparent)]
    Bus(#[from] zbus::Error),
}

impl Error {
    fn of(error: zbus::Error, service: &'static str) -> Self {
        let zbus::Error::MethodError(name, text, _) = &error else { return Self::Bus(error) };
        match name.as_str() {
            "org.freedesktop.DBus.Error.AccessDenied"
            | "org.freedesktop.DBus.Error.AuthFailed"
            | "org.freedesktop.PolicyKit1.Error.Cancelled"
            | "org.freedesktop.PolicyKit1.Error.NotAuthorized"
            | "org.freedesktop.Accounts.Error.PermissionDenied" => Self::Refused,
            "org.freedesktop.Accounts.Error.UserExists" => Self::NameTaken,
            "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired" => Self::NobodyAsks,
            "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner" => {
                Self::Missing(service)
            }
            "org.freedesktop.DBus.Error.InvalidArgs" => Self::Invalid(text.clone().unwrap_or_default()),
            "org.freedesktop.timedate1.AutomaticTimeSyncEnabled" => Self::SetByNetwork,
            "org.freedesktop.timedate1.NoNTPSupport" => Self::NoNetworkTime,
            _ => Self::Bus(error),
        }
    }
}

/// One of systemd's services, whose interface has the name of the service.
#[derive(Clone, Debug)]
struct Service {
    bus: Connection,
    name: &'static str,
    path: &'static str,
}

impl Service {
    async fn read(&self) -> Result<Values, Error> {
        Values::read(&self.bus, self.name, self.path, self.name).await
    }

    async fn call(&self, method: &str, body: &(impl serde::Serialize + DynamicType)) -> Result<(), Error> {
        let reply = self.bus.call_method(Some(self.name), self.path, Some(self.name), method, body).await;
        reply.map(drop).map_err(|error| Error::of(error, self.name))
    }

    async fn changes(&self) -> Result<PropertiesChangedStream, Error> {
        let properties = PropertiesProxy::new(&self.bus, self.name, self.path).await?;
        Ok(properties.receive_properties_changed().await?)
    }
}

/// The properties of a service. One that it does not have, since it is older, is empty.
struct Values(HashMap<String, OwnedValue>);

impl Values {
    async fn read(bus: &Connection, service: &'static str, path: &str, interface: &str) -> Result<Self, Error> {
        let properties = Some("org.freedesktop.DBus.Properties");
        let reply = bus.call_method(Some(service), path, properties, "GetAll", &interface).await;
        Ok(Self(reply.map_err(|error| Error::of(error, service))?.body().deserialize()?))
    }

    fn text(&self, name: &str) -> String {
        self.0.get(name).and_then(|value| value.downcast_ref::<String>().ok()).unwrap_or_default()
    }

    fn is(&self, name: &str) -> bool {
        self.0.get(name).and_then(|value| value.downcast_ref().ok()).unwrap_or_default()
    }

    fn whole(&self, name: &str) -> i32 {
        self.0.get(name).and_then(|value| value.downcast_ref().ok()).unwrap_or_default()
    }

    /// The number of a user, for which AccountsService has more room than the system.
    fn number(&self, name: &str) -> Option<u32> {
        let number = self.0.get(name)?.downcast_ref::<u64>().ok()?;
        number.try_into().ok()
    }
}

/// A text without capitals and accents.
fn folded(text: &str) -> String {
    let plain = DecomposingNormalizerBorrowed::new_nfd().normalize(&text.to_lowercase()).into_owned();
    plain.replace(|c| matches!(c, '\u{300}'..='\u{36f}'), "")
}
