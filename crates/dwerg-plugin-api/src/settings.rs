//! What the user chose for a plugin: one TOML file for each, `$XDG_CONFIG_HOME/dwerg/plugins/<id>.toml`. A password is never in it.

use std::{
    fs,
    io::{self, ErrorKind, Write},
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use toml::{Table, Value};

use super::{Manifest, check_id, invalid, is_line, variable_folder};

const MOST_SETTINGS: usize = 24;
const MOST_ENTRIES: usize = 64;
const MOST_TEXT: usize = 2048;
const FILE_LIMIT: u64 = 256 * 1024;

/// What a setting is, and with that its control on the plugin's page.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// On or off.
    Toggle,
    /// One of its options.
    Choice,
    /// Paths of files that the user picks.
    Files,
    /// Addresses, `https` or `webcal`.
    Links,
    /// Servers with a user name. The password of each is in the user's keyring.
    Accounts,
}

/// One option of a [`Kind::Choice`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// What the script reads.
    pub id: String,
    /// What the user reads.
    pub label: String,
}

/// A `[[setting]]` of the manifest.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// Its key in the file and in the script's `settings`.
    pub id: String,
    /// Its name on the page.
    pub label: String,
    /// A line under the name.
    #[serde(default)]
    pub help: Option<String>,
    /// What it is.
    #[serde(rename = "type")]
    pub kind: Kind,
    /// The value until the user chooses another one. Lists begin empty.
    #[serde(default)]
    pub default: Option<Value>,
    /// What a choice can be.
    #[serde(default)]
    pub options: Vec<Choice>,
    /// A permission that the plugin only has while this toggle is on.
    #[serde(default)]
    pub grants: Option<String>,
}

/// An account of a [`Kind::Accounts`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Account {
    /// Where the server is.
    pub url: String,
    /// The name that the user signs in with.
    pub user: String,
}

impl Account {
    /// All accounts of a value. What is none is left out.
    pub fn all(value: Option<&Value>) -> Vec<Self> {
        let entries = value.and_then(Value::as_array).into_iter().flatten();
        let text = |entry: &Value, key| entry.get(key).and_then(Value::as_str).map(str::to_owned);
        entries.filter_map(|entry| Some(Self { url: text(entry, "url")?, user: text(entry, "user")? })).collect()
    }

    /// As the file has it.
    pub fn to_value(&self) -> Value {
        let url = ("url".to_owned(), Value::String(self.url.clone()));
        Value::Table(Table::from_iter([url, ("user".to_owned(), Value::String(self.user.clone()))]))
    }
}

/// Whether credentials and calendars may go there: encrypted, or to this machine itself.
pub fn is_address(address: &str) -> bool {
    let rest = |scheme: &str| address.get(..scheme.len()).filter(|start| start.eq_ignore_ascii_case(scheme));
    let is_plain = address.len() <= MOST_TEXT && !address.contains(|c: char| c.is_control() || c.is_whitespace());
    let host = address.split_once("://").map_or("", |(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => name,
        _ => host,
    };
    let number = name.strip_prefix('[').and_then(|name| name.strip_suffix(']')).unwrap_or(name);
    let own = name == "localhost" || number.parse::<IpAddr>().is_ok_and(|address| address.is_loopback());
    // A password in the address would end up in the file.
    let has_password = host.contains('@');
    is_plain
        && !host.is_empty()
        && !has_password
        && (rest("https://").is_some() || rest("webcal://").is_some() || own && rest("http://").is_some())
}

impl Setting {
    /// The value before the user has chosen any.
    pub fn start(&self) -> Value {
        self.default.clone().unwrap_or_else(|| match self.kind {
            Kind::Toggle => Value::Boolean(false),
            Kind::Choice => Value::String(self.options.first().map(|option| option.id.clone()).unwrap_or_default()),
            Kind::Files | Kind::Links | Kind::Accounts => Value::Array(Vec::new()),
        })
    }

    /// Whether this can be its value.
    pub fn takes(&self, value: &Value) -> bool {
        let all = |is: fn(&Value) -> bool| {
            value.as_array().is_some_and(|entries| entries.len() <= MOST_ENTRIES && entries.iter().all(is))
        };
        match self.kind {
            Kind::Toggle => value.is_bool(),
            Kind::Choice => value.as_str().is_some_and(|id| self.options.iter().any(|option| option.id == id)),
            Kind::Files => {
                all(|file| file.as_str().is_some_and(|file| file.len() <= MOST_TEXT && Path::new(file).is_absolute()))
            }
            Kind::Links => all(|link| link.as_str().is_some_and(is_address)),
            Kind::Accounts => all(|account| {
                let has_two = account.as_table().is_some_and(|table| table.len() == 2);
                has_two
                    && account.get("url").and_then(Value::as_str).is_some_and(is_address)
                    && account.get("user").and_then(Value::as_str).is_some_and(|user| is_line(user, 256))
            }),
        }
    }

    fn check(&self) -> io::Result<()> {
        let is_choice = self.kind == Kind::Choice;
        let options = &self.options;
        let is_right = check_id(&self.id).is_ok()
            && is_line(&self.label, 64)
            && self.help.as_ref().is_none_or(|help| is_line(help, 160))
            && is_choice != options.is_empty()
            && options.len() <= 16
            && options.iter().all(|option| check_id(&option.id).is_ok() && is_line(&option.label, 64))
            && self.default.as_ref().is_none_or(|value| self.takes(value))
            && self.grants.as_ref().is_none_or(|what| self.kind == Kind::Toggle && what == "location");
        if is_right { Ok(()) } else { Err(invalid("a setting of the manifest is wrong")) }
    }
}

pub(crate) fn check(settings: &[Setting]) -> io::Result<()> {
    if settings.len() > MOST_SETTINGS {
        return Err(invalid("too many settings"));
    }
    for (index, setting) in settings.iter().enumerate() {
        setting.check()?;
        if settings[..index].iter().any(|other| other.id == setting.id) {
            return Err(invalid("two settings have the same ID"));
        }
    }
    Ok(())
}

/// Where the settings of plugins are. This does not create it.
pub fn settings_root() -> io::Result<PathBuf> {
    Ok(variable_folder("XDG_CONFIG_HOME", ".config")?.join("dwerg/plugins"))
}

fn read_file(root: &Path, id: &str) -> io::Result<Table> {
    check_id(id)?;
    let file = root.join(format!("{id}.toml"));
    match fs::metadata(&file) {
        Ok(about) if !about.is_file() || about.len() > FILE_LIMIT => Err(invalid("expected a small settings file")),
        Ok(_) => fs::read_to_string(&file)?.parse().map_err(|_| invalid("the plugin's settings file is not TOML")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Table::new()),
        Err(error) => Err(error),
    }
}

/// The value of each setting that the manifest has. One that is wrong in the file counts as not chosen.
pub fn values(root: &Path, manifest: &Manifest) -> io::Result<Table> {
    let mut file = read_file(root, &manifest.id)?;
    let value = |setting: &Setting| {
        let chosen = file.remove(&setting.id).filter(|value| setting.takes(value));
        (setting.id.clone(), chosen.unwrap_or_else(|| setting.start()))
    };
    Ok(manifest.settings.iter().map(value).collect())
}

/// Writes one value, or takes the user's choice away.
pub fn set_value(root: &Path, manifest: &Manifest, key: &str, value: Option<Value>) -> io::Result<()> {
    let setting = manifest.settings.iter().find(|setting| setting.id == key);
    let setting = setting.ok_or_else(|| invalid("the plugin has no such setting"))?;
    if value.as_ref().is_some_and(|value| !setting.takes(value)) {
        return Err(invalid("the setting does not take this value"));
    }
    let mut file = read_file(root, &manifest.id)?;
    match value {
        Some(value) => drop(file.insert(key.to_owned(), value)),
        None => drop(file.remove(key)),
    }
    fs::create_dir_all(root)?;
    let new = root.join(format!(".{}-{}", manifest.id, std::process::id()));
    let written = || {
        let mut to = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
        to.write_all(file.to_string().as_bytes())?;
        to.sync_all()?;
        fs::rename(&new, root.join(format!("{}.toml", manifest.id)))
    };
    written().inspect_err(|_| drop(fs::remove_file(&new)))
}

/// Forgets all that was chosen for a plugin.
pub fn forget_values(root: &Path, id: &str) -> io::Result<()> {
    check_id(id)?;
    match fs::remove_file(root.join(format!("{id}.toml"))) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
