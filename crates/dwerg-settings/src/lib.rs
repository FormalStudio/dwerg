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

mod write;

use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

use serde::{Deserialize, Serialize};

pub use write::{NotWritten, write_pinned};

/// The user's file, whether it is there or not. `variable` is the environment.
pub fn user_file(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folder = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?;
    Some(folder.join("dwerg/settings.toml"))
}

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
    /// No motion that is only for show.
    pub reduced_motion: bool,
    /// Colours in place of the theme's, by the names of `docs/design/shared/spec.md`, each like `#36363a`.
    pub colours: BTreeMap<String, String>,
    /// The icon theme, by the name of its folder.
    pub icons: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { dark: false, reduced_motion: false, colours: BTreeMap::new(), icons: "Adwaita".into() }
    }
}

/// Text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Fonts {
    /// How much larger than its set size all text is.
    pub scale: f32,
}

impl Default for Fonts {
    fn default() -> Self {
        Self { scale: 1. }
    }
}

/// The top bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Bar {
    /// Its items from the edge where a line of text begins.
    pub left: Vec<String>,
    /// Its items in the middle.
    pub center: Vec<String>,
    /// Its items up to the edge where a line of text ends.
    pub right: Vec<String>,
}

impl Default for Bar {
    fn default() -> Self {
        let list = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
        Self {
            left: list(&["workspaces"]),
            center: list(&["clock"]),
            right: list(&["plugins", "tray", "indicators", "input", "status"]),
        }
    }
}

/// How many hours the clock counts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hours {
    /// 0 to 23.
    #[serde(rename = "24h")]
    Day,
    /// Twice 1 to 12.
    #[serde(rename = "12h")]
    HalfDay,
}

/// The clock in the bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Clock {
    /// Its hours, or the region's.
    pub format: Option<Hours>,
    /// The day and the month.
    pub date: bool,
    /// The day of the week.
    pub weekday: bool,
    /// The seconds.
    pub seconds: bool,
}

impl Default for Clock {
    fn default() -> Self {
        Self { format: None, date: true, weekday: false, seconds: false }
    }
}

/// What a click on an app in the dock does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Click {
    /// Goes to the app's window, or starts it.
    #[default]
    Focus,
    /// The same, and out of sight when it is there already.
    FocusOrMinimise,
    /// Opens another window.
    NewWindow,
}

/// The dash of the overview, and the dock it becomes on the desktop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Dock {
    /// The apps that are always in it, by the names of their desktop files.
    pub pinned: Vec<String>,
    /// What a click does.
    pub click: Click,
    /// Whether running apps that are not pinned are in it.
    pub running: bool,
    /// The largest size of an icon, or GNOME's.
    pub icon_size: Option<u32>,
}

impl Default for Dock {
    fn default() -> Self {
        let gnome = ["Epiphany", "Calendar", "Music", "Nautilus", "Software", "TextEditor"];
        Self {
            pinned: gnome.iter().map(|app| format!("org.gnome.{app}")).collect(),
            click: Click::Focus,
            running: true,
            icon_size: None,
        }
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Values {
    appearance: Appearance,
    access: Access,
    fonts: Fonts,
    bar: Bar,
    clock: Clock,
    dock: Dock,
}

/// All settings, with where each comes from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// How things look.
    pub appearance: Appearance,
    /// Who may do what others may not.
    pub access: Access,
    /// Text.
    pub fonts: Fonts,
    /// The top bar.
    pub bar: Bar,
    /// The clock in the bar.
    pub clock: Clock,
    /// The dash and the dock.
    pub dock: Dock,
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
        let Values { appearance, access, fonts, bar, clock, dock } = values;
        Ok(Self { appearance, access, fonts, bar, clock, dock, layers: read })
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
        assert!(settings.appearance.dark && settings.appearance.reduced_motion);
        assert_eq!(settings.origin("appearance.dark"), &Origin::User);
        assert_eq!(settings.origin("appearance.reduced-motion"), &Origin::Plugin("calm".into()));
        assert_eq!(settings.origin("access.programs"), &Origin::Default);
    }

    #[test]
    fn a_list_of_the_user_takes_the_place_of_the_default_and_leaves_the_others() {
        let settings = Settings::from_layers([(
            Origin::User,
            "[bar]\nleft = []\n[clock]\nformat = \"12h\"\n[dock]\nclick = \"new-window\"".into(),
        )])
        .unwrap();
        assert!(settings.bar.left.is_empty());
        assert_eq!(settings.bar.center, ["clock"]);
        assert_eq!((settings.clock.format, settings.clock.date), (Some(Hours::HalfDay), true));
        assert_eq!((settings.dock.click, settings.dock.running), (Click::NewWindow, true));
    }

    #[test]
    fn a_wrong_value_names_its_line() {
        let error = Settings::from_layers([(Origin::User, "[appearance]\n\ndark = 3".into())]).unwrap_err();
        assert!(error.error.contains("line 3"), "{error}");
    }
}
