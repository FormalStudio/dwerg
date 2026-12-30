//! Paired device settings on the same bus as the Bluetooth monitor.
use super::Device;
use fs_dbus::{Props, prop};
use zbus::{Connection, zvariant::Value};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const DEVICE: &str = "org.bluez.Device1";

/// The writable properties on BlueZ Device1.
#[derive(Clone, PartialEq, Eq)]
pub enum Change {
    /// Local display name.
    Alias(String),
    /// Allow services without prompting.
    Trusted(bool),
    /// Reject incoming connections.
    Blocked(bool),
}

/// Properties read from the paired device, including Blocked which fs-bluez omits.
#[derive(Clone, PartialEq, Eq)]
pub struct Details {
    /// Local display name.
    pub alias: String,
    /// Whether services are trusted.
    pub trusted: bool,
    /// Whether the device is blocked.
    pub blocked: bool,
    /// The headphone service recognises this accessory even when it is disconnected.
    pub headphones: bool,
}

impl Details {
    /// Reject a stale path after a device is unpaired.
    pub async fn read(bus: &Connection, device: &Device) -> zbus::Result<Self> {
        let reply =
            bus.call_method(Some("org.bluez"), device.path.as_str(), Some(PROPERTIES), "GetAll", &DEVICE).await?;
        let props: Props = reply.body().deserialize()?;
        if prop::<String>(&props, "Address").as_deref() != Some(&device.address.to_string())
            || prop::<bool>(&props, "Paired") != Some(true)
        {
            return Err(zbus::Error::Failure("Device is no longer paired".into()));
        }
        Ok(Self {
            alias: prop(&props, "Alias").unwrap_or_else(|| device.label().into()),
            trusted: prop(&props, "Trusted").unwrap_or(false),
            headphones: crate::headphones::supported(&props),
            blocked: prop(&props, "Blocked").unwrap_or(false),
        })
    }

    /// Read back the device after Properties.Set.
    pub async fn change(bus: &Connection, device: &Device, change: &Change) -> zbus::Result<Self> {
        let (key, value) = match change {
            Change::Alias(alias) => ("Alias", Value::from(alias.as_str())),
            Change::Trusted(on) => ("Trusted", Value::from(*on)),
            Change::Blocked(on) => ("Blocked", Value::from(*on)),
        };
        Self::read(bus, device).await?;
        bus.call_method(Some("org.bluez"), device.path.as_str(), Some(PROPERTIES), "Set", &(DEVICE, key, value))
            .await?;
        Self::read(bus, device).await
    }

    /// A successful call can still leave the property unchanged.
    pub fn matches(&self, change: &Change) -> bool {
        match change {
            Change::Alias(alias) => self.alias == *alias,
            Change::Trusted(on) => self.trusted == *on,
            Change::Blocked(on) => self.blocked == *on,
        }
    }
}
