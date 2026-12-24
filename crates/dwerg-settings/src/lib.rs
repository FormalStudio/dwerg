//! The user's settings: one typed value, read from `~/.config/dwerg/settings.toml`, with the defaults in code. Must
//! never know who reads it, or what a setting does.
//!
//! A value comes from one of three layers: the defaults, the plugins, the user, and a later one wins.
//! [`Settings::origin`] says from which. Every reader has the whole [`Settings`] and swaps it for a new one; nothing
//! changes in place.
//!
//! WP 2G adds the watching, the import of the owner's settings and the bridge to GTK, WP 2B the keys. Each package adds
//! its own section to [`Settings`] as a struct with `#[serde(default)]`.
#![warn(missing_docs)]

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

/// Where a value comes from. A later one wins over an earlier one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The code.
    Default,
    /// The plugin of this name.
    Plugin(String),
    /// The user's file.
    User,
}

/// A layer that could not be read.
#[derive(Debug, thiserror::Error)]
#[error("{origin:?}: {error}")]
pub struct Invalid {
    /// Which one.
    pub origin: Origin,
    /// What is wrong, with the line.
    pub error: String,
}

/// How things look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Appearance {
    /// Dark instead of light.
    pub dark: bool,
    /// How much what is behind a popup or a see-through part of a window is blurred, from 0 for not at all to 1.
    pub blur: f64,
    /// No motion that is only for show.
    pub reduced_motion: bool,
    /// The cursor theme by its name, or the system's own.
    pub cursor: Option<String>,
    /// The size of the pointer, in logical pixels.
    pub cursor_size: u32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { dark: false, blur: 1., reduced_motion: false, cursor: None, cursor_size: 24 }
    }
}

/// Who may do what others may not.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Access {
    /// Programs that may record the screen, type and read the clipboard, by the full path of their file.
    pub programs: Vec<PathBuf>,
    /// Sandboxed apps that may draw over others, by app id.
    pub overlays: Vec<String>,
}

/// What differs for one app: `[apps."steam_app_620"]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct App {
    /// Whether its windows are games. Without it that is told from what is known of them.
    pub game: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Values {
    appearance: Appearance,
    access: Access,
    apps: BTreeMap<String, App>,
}

/// All settings, with where each comes from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// How things look.
    pub appearance: Appearance,
    /// Who may do what others may not.
    pub access: Access,
    /// What differs for an app, by its app id.
    pub apps: BTreeMap<String, App>,
    /// What each layer over the defaults says, the weakest first.
    layers: Vec<(Origin, toml::Table)>,
}

impl Settings {
    /// Reads layers over the defaults, each as the text of a TOML file. The order is the origins', not the given one.
    /// One wrong layer makes the whole invalid, and the caller keeps the settings it has.
    pub fn from_layers(layers: impl IntoIterator<Item = (Origin, String)>) -> Result<Self, Invalid> {
        let mut read = Vec::new();
        for (origin, text) in layers {
            // As the whole type first, since only that knows the line of a wrong value.
            let checked = toml::from_str::<Values>(&text).and_then(|_| toml::from_str::<toml::Table>(&text));
            match checked {
                Ok(table) => read.push((origin, table)),
                Err(error) => return Err(Invalid { origin, error: error.to_string() }),
            }
        }
        read.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut all = toml::Table::new();
        read.iter().for_each(|(_, table)| merge(&mut all, table));
        let values: Values =
            all.try_into().map_err(|e: toml::de::Error| Invalid { origin: Origin::User, error: e.to_string() })?;
        Ok(Self { appearance: values.appearance, access: values.access, apps: values.apps, layers: read })
    }

    /// Where the value of a key comes from, written as in the file: `appearance.dark`.
    pub fn origin(&self, key: &str) -> &Origin {
        let says = |table: &toml::Table| {
            let mut parts = key.split('.');
            let first = parts.next().and_then(|part| table.get(part));
            parts.fold(first, |value, part| value?.get(part)).is_some()
        };
        self.layers.iter().rev().find(|(_, table)| says(table)).map_or(&Origin::Default, |(origin, _)| origin)
    }
}

fn merge(into: &mut toml::Table, from: &toml::Table) {
    for (key, value) in from {
        match (into.get_mut(key), value) {
            (Some(toml::Value::Table(into)), toml::Value::Table(from)) => merge(into, from),
            _ => drop(into.insert(key.clone(), value.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_wins_over_a_plugin_and_each_value_knows_its_origin() {
        let settings = Settings::from_layers([
            (Origin::User, "[appearance]\ndark = true".into()),
            (Origin::Plugin("calm".into()), "[appearance]\ndark = false\nreduced-motion = true".into()),
        ])
        .unwrap();
        assert_eq!(settings.appearance, Appearance { dark: true, reduced_motion: true, ..Default::default() });
        assert_eq!(settings.origin("appearance.dark"), &Origin::User);
        assert_eq!(settings.origin("appearance.reduced-motion"), &Origin::Plugin("calm".into()));
        assert_eq!(settings.origin("access.programs"), &Origin::Default);
    }

    #[test]
    fn a_wrong_value_names_its_line() {
        let error = Settings::from_layers([(Origin::User, "[appearance]\n\ndark = 3".into())]).unwrap_err();
        assert!(error.error.contains("line 3"), "{error}");
    }
}
