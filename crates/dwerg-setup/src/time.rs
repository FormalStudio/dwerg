//! The clock of the machine, by `org.freedesktop.timedate1`.

use std::time::{SystemTime, UNIX_EPOCH};

use zbus::{Connection, fdo::PropertiesChangedStream};

use crate::{Error, Service};

/// How the machine keeps the time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeSettings {
    /// The name of its zone, like `Atlantic/Canary`.
    pub zone: String,
    /// Whether the network sets the clock.
    pub ntp: bool,
    /// Whether it could.
    pub can_ntp: bool,
    /// Whether it has.
    pub is_synchronized: bool,
}

/// The service that sets the clock.
#[derive(Clone, Debug)]
pub struct TimeService(Service);

impl TimeService {
    /// That of a bus, which is the system's.
    pub fn new(bus: &Connection) -> Self {
        Self(Service { bus: bus.clone(), name: "org.freedesktop.timedate1", path: "/org/freedesktop/timedate1" })
    }

    /// How it is now.
    pub async fn read(&self) -> Result<TimeSettings, Error> {
        let values = self.0.read().await?;
        Ok(TimeSettings {
            zone: values.text("Timezone"),
            ntp: values.is("NTP"),
            can_ntp: values.is("CanNTP"),
            is_synchronized: values.is("NTPSynchronized"),
        })
    }

    /// Something for each time that the zone or [`TimeSettings::ntp`] changes. The service does not tell of the others.
    pub async fn changes(&self) -> Result<PropertiesChangedStream, Error> {
        self.0.changes().await
    }

    /// Sets the zone, by its name.
    pub async fn set_zone(&self, zone: &str) -> Result<(), Error> {
        self.0.call("SetTimezone", &(zone, true)).await
    }

    /// Has the network set the clock, or not.
    pub async fn set_ntp(&self, on: bool) -> Result<(), Error> {
        self.0.call("SetNTP", &(on, true)).await
    }

    /// Sets the clock, which works only while the network does not. The time that polkit's question takes is added.
    pub async fn set_time(&self, time: SystemTime) -> Result<(), Error> {
        let since = time.duration_since(UNIX_EPOCH).ok().and_then(|since| i64::try_from(since.as_micros()).ok());
        let Some(since) = since else { return Err(Error::Invalid("a time before 1970".into())) };
        let is_relative = false;
        self.0.call("SetTime", &(since, is_relative, true)).await
    }
}
