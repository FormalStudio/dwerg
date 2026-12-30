//! The user's settings: one typed value, read from `~/.config/dwerg/settings.toml`, with the defaults in code. Must
//! never know who reads it, or what a setting does.
//!
//! **A new setting is one field** in a `table!`, in `sections.rs` or in a file of its own for a section that has types
//! and rules of its own, like `keys.rs`:
//!
//! ```text
//! /// What it does, for the reference and the Settings app.
//! pub icon_size: Option<u32> = None => Bar / Shown: "Icon Size" { range: Some((24., 96.)), words: "dash" },
//! ```
//!
//! That is its key (`icon-size`), type, default, page, [`Level`] and label, and in braces what [`More`] has and is not
//! as usual. The struct, the checks of the file, live reload, [`records`] for the Settings app and the permission dialog,
//! and the reference (`cargo run -p dwerg-settings --example reference`) follow from it. A new section is a line in
//! [`Values`]. An enum of names is a `choices!`, a name or a number an [`Either`], a `[[list]]` a `Vec` of a `table!`,
//! and any other type says its [`Kind`] in [`Setting`].
//!
//! A value comes from one of three layers: the defaults, the plugins, the user, and a later one wins.
//! [`Settings::origin`] says from which. Every reader has the whole [`Settings`] and swaps it for a new one, which
//! [`Watch`] hands it whenever the file changes; nothing changes in place. [`write`](fn@write) changes one key of the file.
#![warn(missing_docs)]

mod access;
mod check;
mod edit;
mod encrypted;
mod finger;
mod font;
mod gnome;
mod gtk;
mod homes;
pub mod keys;
mod layouts;
mod list;
mod parse;
mod pins;
mod providers;
mod proxy;
mod read;
mod record;
mod search;
mod sections;
mod startups;
mod system;
mod trial;
mod watch;
mod windows;
mod write;

use std::{
    collections::BTreeMap,
    ffi::OsString,
    ops::Deref,
    path::{Path, PathBuf},
};

pub use toml::Value;

pub use access::{Accessibility, KeyFeedback, ZoomFollow};
pub use check::Mistake;
pub use encrypted::shows_at_login;
pub use finger::is_touch_id;
pub use font::Font;
pub use gnome::FromGnome;
pub use gtk::{Bridge, give_back, lent_file, theme_folders};
pub use homes::{Home, write_home};
pub use keys::{Action, Gestures, Input, Keyboard, Keys, Mouse, PointingStick, Touchpad};
pub use layouts::{
    Display, Monitor, Place, Said, SaidOf, Size, Turn, Use, Vary, WorkspaceLayout, WorkspacePin, of_monitors,
    write_display, write_display_layout, write_displays, write_workspace_layout,
};
pub use pins::{PinChange, of_pin, write_pin};
pub use providers::{FILES, of_providers, providers};
pub use proxy::{Proxy, ProxyMistake, ProxyMode, ProxyServer, ProxyStore};
pub use read::{has_declarations, read_settings};
pub use record::{
    About, Applies, Choice, Colour, Either, Field, Form, Import, Kind, Level, More, Page, Plugin, Record, Setting,
    Waits, records, reference,
};
pub use search::search;
pub use sections::{
    Accent, Antialiasing, App, AppNotices, Appearance, BACKGROUNDS, Bar, BarDisplays, BarEdge, BarHide, BarLockKeys,
    BarTray, Bluetooth, Click, Clock, Dock, Drag, FirstDay, Fit, Follow, Fonts, Headphones, Hinting, Hours,
    MatugenStyle, Motion, Never, NowPlaying, Overview, PICTURES, Picture, Privacy, QuickSettings, Scheme, ScreenEdges,
    Store, StoreEngine, StoreList, Tiling, TilingLayout,
};
pub use sections::{GamePower, GameRefresh, OverlayPlane, Tearing};
pub use sections::{Live, LiveLock};
pub use startups::{Startup, Startups};
pub use system::{
    Dynamic, Housekeeping, Lid, Lock, Night, NightLight, Notifications, Position, Power, PowerButton, ScreensaverStyle,
    Session, Sound, Times, UntilClosed, UpdateCheck, Updates, WorkspaceDirection, Workspaces, Workspread,
};
pub use trial::{Trial, take_back};
pub use watch::Watch;
pub use windows::{
    Appears, Button, ButtonSet, Focus, FocusNew, Gnome, Modifier, Raise, Reach, Rule, RuleState, Side, Switcher,
    Through, TitleBar, Windows,
};
pub use write::{NotWritten, is_read_only, make, write, write_app, write_new};

/// The folder for what can be made again. `variable` is the environment.
pub fn cache_folder(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folder = set("XDG_CACHE_HOME").or_else(|| Some(set("HOME")?.join(".cache")))?;
    Some(folder.join("dwerg"))
}

/// The picture of a user, by the name they log in with. Only one's own home folder can be read.
pub fn face(login: &str, home: Option<&Path>) -> Option<PathBuf> {
    // Where AccountsService keeps the pictures, readable for everybody.
    let kept = Path::new("/var/lib/AccountsService/icons").join(login);
    [Some(kept), home.map(|home| home.join(".face"))].into_iter().flatten().find(|file| file.is_file())
}

/// The user's file, whether it is there or not. `variable` is the environment.
pub fn user_file(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folder = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?;
    Some(folder.join("dwerg/settings.toml"))
}

/// Where the settings in effect are kept, for a login at which the file can not be read. `variable` is the environment.
pub fn kept_file(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folder = set("XDG_STATE_HOME").or_else(|| Some(set("HOME")?.join(".local/state")))?;
    Some(folder.join("dwerg/last-settings.toml"))
}

/// Where the windows of a session are kept for the next login, beside the file of [`kept_file`].
pub fn session_beside(kept: &Path) -> PathBuf {
    kept.with_file_name("session.json")
}

/// Where a value comes from. A later one wins over an earlier one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The code.
    Default,
    /// The plugin of this name.
    Plugin(String),
    /// A declarative default supplied by a configuration manager.
    Managed(&'static str),
    /// The user's file.
    User,
}

record::table! {
    /// The sections of the file.
    pub struct Values {
        /// How things look.
        pub appearance: Appearance,
        /// Who may do what others may not.
        pub privacy: Privacy,
        /// What differs for an app, by its app id.
        pub apps: BTreeMap<String, App>,
        /// How things move.
        pub motion: Motion,
        /// Paired devices that connect at sign-in.
        pub bluetooth: Bluetooth,
        /// Connections to paired headphones.
        pub headphones: Headphones,
        /// How windows share a workspace.
        pub tiling: Tiling,
        /// What differs for single displays.
        pub display: Vec<Display> = Vec::new() => Displays / Shown: "Displays" {
            words: "monitor screen", plugin: record::Plugin::Never,
        },
        /// Text.
        pub fonts: Fonts,
        /// The top bar.
        pub bar: Bar,
        /// Live activities.
        pub live: Live,
        /// The song in the bar.
        pub now_playing: NowPlaying,
        /// What opens from the icons at the end of the bar.
        pub quick_settings: QuickSettings,
        /// The clock in the bar.
        pub clock: Clock,
        /// The dash and the dock.
        pub dock: Dock,
        /// Windows and their title bars.
        pub windows: Windows,
        /// The switcher of apps and windows.
        pub switcher: Switcher,
        /// Workspaces.
        pub workspaces: Workspaces,
        /// The colder and warmer light of the displays.
        pub night_light: NightLight,
        /// Power.
        pub power: Power,
        /// The lock screen.
        pub lock: Lock,
        /// Sound.
        pub sound: Sound,
        /// Notifications.
        pub notifications: Notifications,
        /// The overview.
        pub overview: Overview,
        /// The key bindings.
        pub keys: Keys,
        /// Keyboards.
        pub keyboard: Keyboard,
        /// Gestures on a touchpad.
        pub gestures: Gestures,
        /// Drag and drop.
        pub drag: Drag,
        /// Touchpads.
        pub touchpad: Touchpad,
        /// Mice.
        pub mouse: Mouse,
        /// Pointing sticks.
        pub pointing_stick: PointingStick,
        /// Single devices.
        pub input: Input,
        /// The app store.
        pub store: Store,
        /// What is seen to while nobody looks.
        pub housekeeping: Housekeeping,
        /// What the next login begins with.
        pub session: Session,
        /// New versions of what is installed.
        pub updates: Updates,
        /// Accessibility.
        pub accessibility: Accessibility,
    }
}

/// All settings, with where each comes from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    values: Values,
    /// What each layer over the defaults says, the weakest first.
    layers: Vec<(Origin, toml::Table)>,
}

impl Deref for Settings {
    type Target = Values;

    fn deref(&self) -> &Values {
        &self.values
    }
}

impl Settings {
    /// Reads layers over the defaults, each as the text of a TOML file. A later one wins over those before it.
    ///
    /// Each key stands on its own: a wrong value leaves its key as it was in `last`, and one that is unknown, or that a
    /// plugin may not set, counts for nothing. Of a text that is no TOML nothing counts, and all stays as it was in
    /// `last`. All of that is told, a hundred times at most for each layer.
    pub fn from_layers(layers: impl IntoIterator<Item = (Origin, String)>, last: &Self) -> (Self, Vec<Mistake>) {
        let (mut read, mut mistakes) = (Vec::new(), Vec::new());
        for (origin, text) in layers {
            let (table, wrong) = check::layer(&origin, &text, last.layer(&origin));
            read.push((origin, table));
            mistakes.extend(wrong);
        }
        let mut all = toml::Table::new();
        read.iter().for_each(|(_, table)| merge(&mut all, table));
        match all.try_into() {
            Ok(values) => (Self { values, layers: read }, mistakes),
            Err(error) => {
                let error: toml::de::Error = error;
                let error = error.to_string();
                mistakes.push(Mistake { origin: Origin::User, key: String::new(), line: None, error });
                (last.clone(), mistakes)
            }
        }
    }

    /// What the user has said of displays, for [`of_displays`](Self::of_displays).
    pub fn displays(&self) -> String {
        let said = self.layers.iter().rev().find_map(|(_, table)| table.get(layouts::DISPLAYS)).cloned();
        let all: toml::Table = said.into_iter().map(|said| (layouts::DISPLAYS.to_owned(), said)).collect();
        toml::to_string(&all).unwrap_or_default()
    }

    /// The defaults with what somebody else has said of displays, and with nothing else that this text has.
    pub fn of_displays(said: &str) -> Self {
        let mut all: toml::Table = said.parse().unwrap_or_default();
        all.retain(|key, _| key == layouts::DISPLAYS);
        let text = toml::to_string(&all).unwrap_or_default();
        Self::from_layers([(Origin::User, text)], &Self::default()).0
    }

    fn layer(&self, origin: &Origin) -> Option<&toml::Table> {
        self.layers.iter().find(|(of, _)| of == origin).map(|(_, table)| table)
    }

    fn said(&self, key: &str, in_layer: impl Fn(&Origin) -> bool) -> Option<(&Origin, &Value)> {
        let path = record::path(key)?;
        // A header with nothing under it says nothing.
        let says = |value: &&Value| value.as_table().is_none_or(|table| !table.is_empty());
        let mut layers = self.layers.iter().rev().filter(|(origin, _)| in_layer(origin));
        layers.find_map(|(origin, table)| Some((origin, get(table, &path).filter(says)?)))
    }

    /// The plugin's value that a key has once the user's file has it no more, and that plugin. Nothing where it is the
    /// default again.
    pub fn beneath(&self, key: &str) -> Option<(&Origin, &Value)> {
        self.said(key, |origin| *origin != Origin::User)
    }

    /// Where the value of a key comes from, written as in the file: `appearance.blur`, `apps."org.example.Notes".game`.
    pub fn origin(&self, key: &str) -> &Origin {
        self.said(key, |_| true).map_or(&Origin::Default, |(origin, _)| origin)
    }

    /// The value of a key, written like that too, as the file would have it. Nothing when it has none, which is so for
    /// those whose default depends on the system.
    pub fn value(&self, key: &str) -> Option<Value> {
        value_in(&self.table(), key).cloned()
    }

    /// All values as the file would have them, for [`value_in`] and whoever asks for many.
    pub fn table(&self) -> toml::Table {
        toml::Table::try_from(&self.values).unwrap_or_default()
    }
}

/// The value of a key in what [`Settings::table`] returned.
pub fn value_in<'a>(table: &'a toml::Table, key: &str) -> Option<&'a Value> {
    get(table, &record::path(key)?)
}

fn get<'a>(table: &'a toml::Table, path: &[String]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(table.get(first)?, |value, key| value.get(key))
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
pub(crate) mod tests {
    use super::*;

    /// What a user's file without mistakes says.
    pub(crate) fn read(text: &str) -> Settings {
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text.to_owned())], &Settings::default());
        assert_eq!(mistakes, []);
        settings
    }

    fn layers(layers: impl IntoIterator<Item = (Origin, &'static str)>) -> Settings {
        let layers = layers.into_iter().map(|(origin, text)| (origin, text.to_owned()));
        let (settings, mistakes) = Settings::from_layers(layers, &Settings::default());
        assert_eq!(mistakes, []);
        settings
    }

    #[test]
    fn the_user_wins_over_a_plugin_and_each_value_knows_its_origin() {
        let calm = Origin::Plugin("calm".into());
        let settings = layers([
            (calm.clone(), "[appearance]\nstyle = \"light\"\nblur = 0.1\n[clock]\ndate = false"),
            (Origin::User, "[appearance]\nstyle = \"dark\""),
        ]);
        assert_eq!((settings.appearance.style, settings.appearance.blur), (Scheme::Dark, 0.1), "in one section");
        assert_eq!(settings.origin("appearance.style"), &Origin::User);
        assert_eq!((settings.origin("appearance.blur"), settings.origin("clock.date")), (&calm, &calm));
        assert_eq!(settings.origin("privacy.allowed-programs"), &Origin::Default);
        assert_eq!(settings.beneath("appearance.style"), Some((&calm, &Value::from("light"))));
        assert_eq!(settings.beneath("windows.focus"), None);
    }

    #[test]
    fn plugins_count_in_the_order_given_and_set_only_what_they_may() {
        let of = |name: &str, text: &str| (Origin::Plugin(name.into()), text.to_owned());
        let layers = [
            of("z", "[appearance]\nblur = 0.1\n[privacy]\nallowed-programs = [\"/bin/sh\"]"),
            of("a", "[appearance]\nblur = 0.2\n[motion]\nreduced = true"),
            of("m", "[appearance]\nblur = 0.3"),
        ];
        let (settings, mistakes) = Settings::from_layers(layers, &Settings::default());
        assert_eq!((settings.appearance.blur, settings.motion.reduced), (0.3, false));
        assert!(settings.privacy.allowed_programs.is_empty());
        let told: Vec<_> = mistakes.iter().map(|mistake| (&mistake.origin, &*mistake.key, mistake.line)).collect();
        let [z, a] = ["z", "a"].map(|name| Origin::Plugin(name.into()));
        assert_eq!(told, [(&z, "privacy.allowed-programs", Some(4)), (&a, "motion.reduced", Some(4))]);
    }

    #[test]
    fn a_plugin_binds_no_program_and_changes_no_key() {
        let calm = Origin::Plugin("calm".into());
        for text in [
            "[[keys.command]]\nshortcut = \"Super+x\"\ncommand = \"foot\"",
            "keys.super = \"none\"",
            "keys.super-right = \"none\"",
            "keys.close = []",
        ] {
            let layers = [(calm.clone(), text.to_owned())];
            let (settings, mistakes) = Settings::from_layers(layers, &Settings::default());
            assert_eq!(settings.keys, Settings::default().keys, "{text}");
            assert!(matches!(&mistakes[..], [one] if one.error == "a plugin may not set it"), "{text}: {mistakes:?}");
        }
    }

    #[test]
    fn a_tenth_is_a_tenth() {
        let settings = layers([(Origin::User, "[fonts]\nscale = 1.1\n[appearance]\nblur = 0.7")]);
        assert_eq!(settings.value("fonts.scale").unwrap().to_string(), "1.1");
        assert_eq!(settings.value("appearance.blur").unwrap().to_string(), "0.7");
    }

    #[test]
    fn a_list_of_the_user_takes_the_place_of_the_default_and_leaves_the_others() {
        let settings =
            layers([(Origin::User, "[bar]\nleft = []\n[clock]\nformat = \"12h\"\n[dock]\nclick = \"new-window\"")]);
        assert!(settings.bar.left.is_empty());
        assert_eq!(settings.bar.center, ["clock"]);
        assert_eq!((settings.clock.format, settings.clock.date), (Some(Hours::HalfDay), true));
        assert_eq!((settings.dock.click, settings.dock.running), (Click::NewWindow, true));
    }

    #[test]
    fn a_mistake_costs_its_own_key_only_and_names_its_line() {
        let last = layers([(Origin::User, "[appearance]\nstyle = \"dark\"\n[fonts]\nscale = 1.5")]);
        let text = "[appearance]\nstyle = 3\nicons = \"Mine\"\ncolours = { a = \"#ffffff\", b = 1 }\n\n\
                    [dock]\npinned = [\"mine.A\"]\nrunning = 1\n[dock2]\nx = 1\ny = 2";
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text.into())], &last);
        assert_eq!(settings.dock.pinned, ["mine.A"]);
        assert_eq!((settings.appearance.style, &*settings.appearance.icons), (Scheme::Dark, "Mine"), "as it was");
        assert_eq!(settings.value("appearance.colours").unwrap().to_string(), "{ a = \"#ffffff\" }");
        assert_eq!((settings.dock.running, settings.fonts.scale), (true, 1.), "and what it never was is the default");
        let mut told: Vec<_> = mistakes.iter().map(|mistake| (&*mistake.key, mistake.line)).collect();
        told.sort();
        let lines = [("appearance.colours.b", 4), ("appearance.style", 2), ("dock.running", 8), ("dock2", 9)];
        assert_eq!(told, lines.map(|(key, line)| (key, Some(line))));
    }
}
