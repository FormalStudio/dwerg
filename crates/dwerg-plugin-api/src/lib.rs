//! Local Dwerg plugins. The CLI and the shell validate the same files. No code runs here.

#![warn(missing_docs)]

mod files;
mod settings;
mod view;

use std::{
    env,
    io::{self, ErrorKind},
    path::PathBuf,
};

use serde::Deserialize;

pub use files::{install, list, read, remove, set_enabled, update};
pub use settings::{Account, Choice, Kind, Setting, forget_values, is_address, set_value, settings_root, values};
pub use view::{BarItem, MOST_REMINDERS, MOST_ROWS, Reminder, Row, Section, View};

/// What the shell does for a plugin. The script itself has no network, no files and no bus.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    /// The hosts that the shell asks over HTTPS for it, by their whole names.
    pub network: Vec<String>,
    /// The cities of the user's world clocks.
    pub places: bool,
    /// About where the machine is, to a tenth of a degree.
    pub location: bool,
    /// The user's calendars, by the settings `files`, `links` and `accounts`, and reminders of what is in them.
    pub events: bool,
}

impl Permissions {
    /// Whether the plugin asks for nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the other one has all of these.
    pub fn is_within(&self, other: &Self) -> bool {
        self.network.iter().all(|host| other.network.contains(host))
            && self.places <= other.places
            && self.location <= other.location
            && self.events <= other.events
    }
}

/// What a plugin says of itself. A manifest that asks for something else is refused.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The installation directory's name.
    pub id: String,
    /// The name shown to the user.
    pub name: String,
    /// The version supplied by the author.
    pub version: String,
    /// Proposes a Dwindle split tree instead of a menu bar label.
    #[serde(default)]
    pub layout: bool,
    /// Who made the data that it shows, for the plugin's page in Settings.
    #[serde(default)]
    pub credits: Option<String>,
    /// What the shell is to do for it. With any, `view(input)` is called and not `panel()`.
    #[serde(default)]
    pub permissions: Permissions,
    /// What the user can choose.
    #[serde(default, rename = "setting")]
    pub settings: Vec<Setting>,
}

/// A validated snapshot of one plugin, for an isolated host. Loading it does not turn it on.
#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    /// The plugin's identity.
    pub manifest: Manifest,
    /// The UTF-8 source of main.js.
    pub script: String,
    /// Whether the user explicitly enabled this installation.
    pub enabled: bool,
}

/// The user's plugin directory. Reading this path does not create it.
pub fn root() -> io::Result<PathBuf> {
    Ok(variable_folder("XDG_DATA_HOME", ".local/share")?.join("dwerg/plugins"))
}

/// The folder of a variable, or what stands for it in the home folder.
fn variable_folder(name: &str, otherwise: &str) -> io::Result<PathBuf> {
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    absolute(name)
        .or_else(|| absolute("HOME").map(|home| home.join(otherwise)))
        .ok_or_else(|| invalid("set HOME or the XDG variables to absolute paths"))
}

/// Whether it is one line with something on it, of so many bytes at most.
fn is_line(text: &str, most: usize) -> bool {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    !text.trim().is_empty() && text.len() <= most && !text.contains(breaks)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

/// Check a plugin ID before using it as a single installation directory name.
pub fn check_id(id: &str) -> io::Result<()> {
    if id.len() > 128
        || !id.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || id.ends_with('.')
        || id.contains("..")
    {
        return Err(invalid("invalid plugin ID"));
    }
    Ok(())
}

impl Manifest {
    /// Whether the shell works for it, and calls `view(input)`.
    pub fn has_view(&self) -> bool {
        !self.permissions.is_empty()
    }

    fn location_grants(&self) -> impl Iterator<Item = &Setting> {
        self.settings.iter().filter(|setting| setting.grants.as_deref() == Some("location"))
    }

    /// Whether the user lets it know the location: it asks for that, and every toggle that grants it is on.
    pub fn may_locate(&self, values: &toml::Table) -> bool {
        let mut grants = self.location_grants().peekable();
        self.permissions.location
            && grants.peek().is_some()
            && grants.all(|setting| values.get(&setting.id).and_then(toml::Value::as_bool) == Some(true))
    }

    /// Whether what the user agreed to for `before` covers this one. A toggle that was on for something else is no consent.
    fn is_covered_by(&self, before: &Self) -> bool {
        self.permissions.is_within(&before.permissions)
            && (!self.permissions.location
                || before.location_grants().all(|old| self.location_grants().any(|new| new.id == old.id)))
    }

    fn parse(text: &str) -> io::Result<Self> {
        let manifest: Self = toml::from_str(text).map_err(|_| {
            invalid("expected manifest.toml with id, name and version, and nothing that Dwerg does not know")
        })?;
        check_id(&manifest.id)?;
        if [&manifest.name, &manifest.version].into_iter().chain(&manifest.credits).any(|text| !is_line(text, 128)) {
            return Err(invalid("expected a short name and version without control characters"));
        }
        let permissions = &manifest.permissions;
        if manifest.layout && !permissions.is_empty() {
            return Err(invalid("a layout has no permissions"));
        }
        let is_host = |host: &String| {
            let is_part = |part: &str| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            };
            host.len() <= 253 && host.contains('.') && host.split('.').all(is_part)
        };
        if permissions.network.len() > 8 || !permissions.network.iter().all(is_host) {
            return Err(invalid("a network permission is the name of a host"));
        }
        settings::check(&manifest.settings)?;
        if manifest.location_grants().next().is_some() != permissions.location {
            return Err(invalid("the location needs the permission and a toggle that grants it"));
        }
        if manifest.location_grants().any(|setting| setting.start() != toml::Value::Boolean(false)) {
            return Err(invalid("a toggle that grants a permission begins off"));
        }
        Ok(manifest)
    }
}
