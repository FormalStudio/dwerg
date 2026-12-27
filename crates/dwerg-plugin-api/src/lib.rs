//! Local Dwerg plugins. The CLI and the shell validate the same files. No code runs here.

#![warn(missing_docs)]

mod files;

use std::{
    env,
    io::{self, ErrorKind},
    path::PathBuf,
};

use serde::Deserialize;

pub use files::{install, list, read, remove, set_enabled, update};

/// A local plugin has no permissions. Reject manifests asking for features we cannot enforce.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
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
}

/// A validated snapshot of one plugin, for an isolated host. Loading it does not turn it on.
#[derive(Clone, Debug, Eq, PartialEq)]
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
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let data = absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .ok_or_else(|| invalid("set HOME or XDG_DATA_HOME to an absolute path"))?;
    Ok(data.join("dwerg/plugins"))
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
    fn parse(text: &str) -> io::Result<Self> {
        let manifest: Self = toml::from_str(text)
            .map_err(|_| invalid("expected manifest.toml with id, name, version and an optional layout boolean"))?;
        check_id(&manifest.id)?;
        for value in [&manifest.name, &manifest.version] {
            if value.trim().is_empty() || value.len() > 128 || value.contains(char::is_control) {
                return Err(invalid("expected a short name and version without control characters"));
            }
        }
        Ok(manifest)
    }
}
