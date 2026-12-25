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

mod check;
pub mod keys;
mod write;

use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

use serde::{Deserialize, Serialize};

pub use check::Mistake;
pub use keys::{Action, Gestures, Input, Keyboard, Keys, Mouse, PointingStick, Touchpad};
pub use write::{NotWritten, PinChange, of_pin, write_pin};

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
    /// Colours in place of the theme's, by the names of `docs/design/shared/spec.md`, each like `#36363a`.
    pub colours: BTreeMap<String, String>,
    /// The icon theme, by the name of its folder.
    pub icons: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            dark: false,
            blur: 1.,
            reduced_motion: false,
            cursor: None,
            cursor_size: 24,
            colours: BTreeMap::new(),
            icons: "Adwaita".into(),
        }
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

/// The overview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Overview {
    /// The corner of a display that opens it when the pointer is pushed into it, or none.
    #[serde(with = "keys::corner_or_off")]
    pub hot_corner: Option<keys::Corner>,
}

impl Default for Overview {
    fn default() -> Self {
        Self { hot_corner: Some(keys::Corner::TopLeft) }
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
    /// Whether the pointer stays on its screen while it is fullscreen and in use. Without it that is so for a game.
    pub hold_pointer: Option<bool>,
    /// How far it scrolls, from 0.05 to 5 times as far as others.
    #[serde(deserialize_with = "keys::own_scroll_speed")]
    pub scroll_speed: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Values {
    appearance: Appearance,
    access: Access,
    apps: BTreeMap<String, App>,
    fonts: Fonts,
    bar: Bar,
    clock: Clock,
    dock: Dock,
    overview: Overview,
    keys: Keys,
    keyboard: Keyboard,
    gestures: Gestures,
    touchpad: Touchpad,
    mouse: Mouse,
    pointing_stick: PointingStick,
    input: Input,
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
    /// Text.
    pub fonts: Fonts,
    /// The top bar.
    pub bar: Bar,
    /// The clock in the bar.
    pub clock: Clock,
    /// The dash and the dock.
    pub dock: Dock,
    /// The overview.
    pub overview: Overview,
    /// The key bindings.
    pub keys: Keys,
    /// Keyboards.
    pub keyboard: Keyboard,
    /// Gestures on a touchpad.
    pub gestures: Gestures,
    /// Touchpads.
    pub touchpad: Touchpad,
    /// Mice.
    pub mouse: Mouse,
    /// Pointing sticks.
    pub pointing_stick: PointingStick,
    /// Single devices.
    pub input: Input,
    /// What each layer over the defaults says, the weakest first.
    layers: Vec<(Origin, toml::Table)>,
}

impl Settings {
    /// Reads layers over the defaults, each as the text of a TOML file. The order is the origins', not the given one.
    ///
    /// Each key stands on its own: a wrong value leaves its key as it was in `last`, and an unknown one counts for
    /// nothing. A layer that is not TOML stays as it was there as a whole. All of that is told.
    pub fn from_layers(layers: impl IntoIterator<Item = (Origin, String)>, last: &Self) -> (Self, Vec<Mistake>) {
        let (mut read, mut mistakes) = (Vec::new(), Vec::new());
        for (origin, text) in layers {
            let before = last.layers.iter().find(|(of, _)| *of == origin).map(|(_, table)| table);
            let table = check::layer(&origin, &text, before, &mut mistakes);
            read.push((origin, table));
        }
        read.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut all = toml::Table::new();
        read.iter().for_each(|(_, table)| merge(&mut all, table));
        let values: Values = match all.try_into() {
            Ok(values) => values,
            Err(error) => {
                let error: toml::de::Error = error;
                mistakes.push(Mistake {
                    origin: Origin::User,
                    key: String::new(),
                    line: None,
                    error: error.to_string(),
                });
                return (last.clone(), mistakes);
            }
        };
        let Values {
            appearance,
            access,
            apps,
            fonts,
            bar,
            clock,
            dock,
            overview,
            keys,
            keyboard,
            gestures,
            touchpad,
            mouse,
            pointing_stick,
            input,
        } = values;
        let all = Self {
            appearance,
            access,
            apps,
            fonts,
            bar,
            clock,
            dock,
            overview,
            keys,
            keyboard,
            gestures,
            touchpad,
            mouse,
            pointing_stick,
            input,
            layers: read,
        };
        (all, mistakes)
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

    fn read(layers: impl IntoIterator<Item = (Origin, &'static str)>) -> Settings {
        let layers = layers.into_iter().map(|(origin, text)| (origin, text.to_owned()));
        let (settings, mistakes) = Settings::from_layers(layers, &Settings::default());
        assert_eq!(mistakes, []);
        settings
    }

    #[test]
    fn the_user_wins_over_a_plugin_and_each_value_knows_its_origin() {
        let calm = Origin::Plugin("calm".into());
        let settings = read([
            (Origin::User, "[appearance]\ndark = true"),
            (calm.clone(), "[appearance]\ndark = false\nreduced-motion = true"),
        ]);
        assert!(settings.appearance.dark && settings.appearance.reduced_motion);
        assert_eq!(settings.origin("appearance.dark"), &Origin::User);
        assert_eq!(settings.origin("appearance.reduced-motion"), &calm);
        assert_eq!(settings.origin("access.programs"), &Origin::Default);
    }

    #[test]
    fn a_list_of_the_user_takes_the_place_of_the_default_and_leaves_the_others() {
        let settings =
            read([(Origin::User, "[bar]\nleft = []\n[clock]\nformat = \"12h\"\n[dock]\nclick = \"new-window\"")]);
        assert!(settings.bar.left.is_empty());
        assert_eq!(settings.bar.center, ["clock"]);
        assert_eq!((settings.clock.format, settings.clock.date), (Some(Hours::HalfDay), true));
        assert_eq!((settings.dock.click, settings.dock.running), (Click::NewWindow, true));
    }

    #[test]
    fn a_mistake_costs_its_own_key_only_and_names_its_line() {
        let last = read([(Origin::User, "[appearance]\ndark = true\n[fonts]\nscale = 1.5")]);
        let text = "[appearance]\ndark = 3\nicons = \"Mine\"\ncolours = { a = \"#fff\", b = 1 }\n\n\
                    [dock]\npinned = [\"mine.A\"]\nrunning = 1\n[dock2]\nx = 1\ny = 2";
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text.into())], &last);
        assert_eq!(settings.dock.pinned, ["mine.A"]);
        assert_eq!((settings.appearance.dark, &*settings.appearance.icons), (true, "Mine"), "dark is as it was");
        assert_eq!(settings.appearance.colours, BTreeMap::from([("a".into(), "#fff".into())]));
        assert_eq!((settings.dock.running, settings.fonts.scale), (true, 1.), "and what it never was is the default");
        let mut told: Vec<_> = mistakes.iter().map(|mistake| (&*mistake.key, mistake.line)).collect();
        told.sort();
        let lines = [("appearance.colours.b", 4), ("appearance.dark", 2), ("dock.running", 8), ("dock2", 9)];
        assert_eq!(told, lines.map(|(key, line)| (key, Some(line))));
    }

    #[test]
    fn a_file_that_is_not_toml_leaves_everything_as_it_was() {
        let last = read([(Origin::User, "[appearance]\ndark = true")]);
        let (settings, mistakes) = Settings::from_layers([(Origin::User, "[fonts]\nscale = 2\n[dock".into())], &last);
        assert_eq!(settings, last);
        assert!(mistakes[0].to_string().contains("line 3"), "{}", mistakes[0]);
    }
}
