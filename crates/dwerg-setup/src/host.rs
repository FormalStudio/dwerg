//! What the machine is called and what it is, by `org.freedesktop.hostname1`.

use zbus::{Connection, fdo::PropertiesChangedStream};

use crate::{Error, Service, folded};

/// The names of the machine and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    /// Its name for people, like `Kyan's MacBook`. Empty where nobody has given it one.
    pub pretty: String,
    /// Its name for other machines, like `kyans-macbook`.
    pub name: String,
    /// What kind of machine it is, in systemd's words: `laptop`, `desktop`, `convertible`, `vm` and so on.
    pub chassis: String,
    /// Who made it. Empty where the firmware does not say.
    pub vendor: String,
    /// Its model. Empty where the firmware does not say.
    pub model: String,
}

/// The service that knows the machine.
#[derive(Clone, Debug)]
pub struct HostService(Service);

impl HostService {
    /// That of a bus, which is the system's.
    pub fn new(bus: &Connection) -> Self {
        Self(Service { bus: bus.clone(), name: "org.freedesktop.hostname1", path: "/org/freedesktop/hostname1" })
    }

    /// How it is now.
    pub async fn read(&self) -> Result<Host, Error> {
        let values = self.0.read().await?;
        Ok(Host {
            pretty: values.text("PrettyHostname"),
            name: values.text("StaticHostname"),
            chassis: values.text("Chassis"),
            vendor: values.text("HardwareVendor"),
            model: values.text("HardwareModel"),
        })
    }

    /// Something for each time that a name or the kind changes.
    pub async fn changes(&self) -> Result<PropertiesChangedStream, Error> {
        self.0.changes().await
    }

    /// Sets the name for people.
    pub async fn set_pretty(&self, name: &str) -> Result<(), Error> {
        self.0.call("SetPrettyHostname", &(name, true)).await
    }

    /// Sets the name for other machines, which [`host_name_of`] makes.
    pub async fn set_name(&self, name: &str) -> Result<(), Error> {
        self.0.call("SetStaticHostname", &(name, true)).await
    }
}

/// The name for other machines that goes with one for people: `kyans-macbook` for `Kyan's MacBook`. Nothing when no letter
/// of it can be in one.
pub fn host_name_of(pretty: &str) -> Option<String> {
    /// The most that DNS takes between two dots.
    const LONGEST: usize = 63;
    let plain = folded(pretty).replace(['\'', '’'], "");
    let words = plain.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let mut name = words.collect::<Vec<_>>().join("-");
    name.truncate(LONGEST);
    let name = name.trim_end_matches('-');
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_for_people_makes_one_for_machines() {
        assert_eq!(host_name_of("Kyan's MacBook").as_deref(), Some("kyans-macbook"));
        assert_eq!(host_name_of("  Señor Ñandú (2) ").as_deref(), Some("senor-nandu-2"));
        assert_eq!(host_name_of("日本"), None);
        assert_eq!(host_name_of(&format!("{} b", "a".repeat(62))), Some("a".repeat(62)));
    }
}
