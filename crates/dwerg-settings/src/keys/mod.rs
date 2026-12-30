//! What keys, fingers and the corner do. A shortcut names a key by its symbol; which key of a keyboard that is depends on
//! the layout, and is the compositor's to find out.

mod devices;
mod gnome;
mod localed;
mod table;

use std::{collections::BTreeMap, fmt, iter, str::FromStr};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error as _, IntoDeserializer},
    ser::SerializeMap,
};
use toml::Value;

use crate::record::{
    About, Choice, Field, Form, Import, Kind, Level, More, Page, Plugin, Setting, Waits, choices, table,
};

pub use devices::*;
pub(crate) use gnome::{command, layouts};
pub use localed::SystemKeyboard;

/// The text of an XKB layout with one key, which has this symbol, named as XKB does. It includes nothing, so nothing is read
/// from the disk for it. Xwayland refuses a layout without virtual modifiers or a compatibility map, and xkbcommon only
/// writes the parts of that map that a key uses.
pub fn layout_of_symbol(key: u32, symbol: &str) -> String {
    /// XKB counts the keys of evdev from here.
    const FIRST: u32 = 8;
    let key = key + FIRST;
    format!(
        "xkb_keymap {{ xkb_keycodes {{ minimum = 8; maximum = 255; <K> = {key}; }}; \
         xkb_types {{ virtual_modifiers NumLock; \
         type \"ONE_LEVEL\" {{ modifiers = none; level_name[Level1] = \"Any\"; }}; }}; \
         xkb_compat {{ virtual_modifiers NumLock; interpret {symbol} {{ repeat = False; }}; }}; \
         xkb_symbols {{ key <K> {{ type = \"ONE_LEVEL\", [ {symbol} ] }}; }}; }};"
    )
}

/// Something that a key, a gesture or a click can have the desktop do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs, reason = "each is what its row in the table of keys is called")]
pub enum Action {
    Overview,
    Apps,
    OverviewNext,
    OverviewPrevious,
    /// Opens or closes the shell's surface of this name.
    Surface(&'static str),
    /// Is the shell's to do, which hears the name.
    Tell(&'static str),
    Lock,
    Switch {
        which: Cycle,
        back: bool,
    },
    Close,
    Minimise,
    Maximise,
    /// Gives a maximised or tiled window its own size back, and minimises none.
    Restore,
    Unmaximise,
    ToggleMaximised,
    Fullscreen,
    Move,
    Resize,
    WindowMenu,
    Tile(Side),
    TileCorner(Corner),
    ChooseLayout,
    Float,
    Focus(Side),
    /// Among tiles into their next place that way, and among free windows to the display there.
    MoveTo(Side),
    ToDisplay(Side),
    IntoColumn(Side),
    NextSize,
    PreviousSize,
    Displays,
    Workspace(u8),
    ToWorkspace(u8),
    WorkspaceNext,
    WorkspacePrevious,
    WorkspaceFirst,
    WorkspaceLast,
    ToWorkspaceNext,
    ToWorkspacePrevious,
    ToWorkspaceFirst,
    ToWorkspaceLast,
    InputNext,
    InputPrevious,
    RestoreShortcuts,
    StopInputCapture,
    /// Whether the picture turns with the machine.
    RotationLock,
    Zoom,
    ZoomIn,
    ZoomOut,
}

/// What the switcher goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cycle {
    /// What `switcher.alt-tab` says.
    AltTab,
    /// What `switcher.super-tab` says.
    SuperTab,
    /// The windows of the app in use.
    OfApp,
    /// All windows, without a popup.
    Windows,
    /// The windows of the app in use, without a popup.
    WindowsOfApp,
    /// The bar, the dash and the desktop.
    Regions,
    /// The same, without a popup.
    RegionsAtOnce,
}

/// A direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs, reason = "they are what they are called")]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// A corner of a display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs, reason = "they are what they are called")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// On which workspaces a binding counts. Two bindings that never count at the same time can share a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// All of them.
    Any,
    /// Those whose windows stay where they are put.
    Free,
    /// Those with a layout that places them.
    Tiled,
}

impl Scope {
    /// Whether two of them can be meant at the same time.
    pub fn meets(self, other: Self) -> bool {
        self == other || self == Self::Any || other == Self::Any
    }
}

/// Over what a binding works. Each of them also works over the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Works {
    /// Over the desktop with its windows only.
    OnWindows,
    /// In the overview.
    InOverview,
    /// While a menu or a popup of the shell is open.
    OverPopups,
    /// Over a dialog that keeps everything else from the keyboard, and in the lock.
    Always,
}

impl Action {
    /// All of them, in the order of the settings.
    pub fn all() -> impl Iterator<Item = Self> {
        table::ROWS.iter().map(|row| row.action)
    }

    fn row(self) -> Option<&'static table::Row> {
        table::ROWS.iter().find(|row| row.action == self)
    }

    /// Its name in the file.
    pub fn name(self) -> &'static str {
        self.row().map_or("", |row| row.name)
    }

    /// The one with a name.
    pub fn named(name: &str) -> Option<Self> {
        table::ROWS.iter().find(|row| row.name == name).map(|row| row.action)
    }

    /// The heading that it is under in a list of all.
    pub fn section(self) -> &'static str {
        let begins = |name: &str| table::ROWS.iter().position(|row| row.name == name);
        let at = table::ROWS.iter().position(|row| row.action == self);
        let sections = table::SECTIONS.iter().rev();
        sections.clone().find(|(first, _)| begins(first) <= at).map_or("", |(_, title)| title)
    }

    /// On which workspaces its keys count.
    pub fn scope(self) -> Scope {
        self.row().map_or(Scope::Any, |row| row.scope)
    }

    /// Over what its keys work.
    pub fn works(self) -> Works {
        self.row().map_or(Works::OnWindows, |row| row.works)
    }

    /// Whether it does something to the window in use, or to its place.
    pub fn is_for_a_window(self) -> bool {
        match self {
            Self::Close
            | Self::Minimise
            | Self::Maximise
            | Self::Restore
            | Self::Unmaximise
            | Self::ToggleMaximised
            | Self::Fullscreen
            | Self::Move
            | Self::Resize
            | Self::WindowMenu
            | Self::Tile(_)
            | Self::TileCorner(_)
            | Self::Float
            | Self::MoveTo(_)
            | Self::ToDisplay(_)
            | Self::IntoColumn(_)
            | Self::NextSize
            | Self::PreviousSize
            | Self::ToWorkspace(_)
            | Self::ToWorkspaceNext
            | Self::ToWorkspacePrevious
            | Self::ToWorkspaceFirst
            | Self::ToWorkspaceLast => true,
            Self::Overview
            | Self::Apps
            | Self::OverviewNext
            | Self::OverviewPrevious
            | Self::Surface(_)
            | Self::Tell(_)
            | Self::Lock
            | Self::Switch { .. }
            | Self::ChooseLayout
            | Self::Focus(_)
            | Self::Displays
            | Self::Workspace(_)
            | Self::WorkspaceNext
            | Self::WorkspacePrevious
            | Self::WorkspaceFirst
            | Self::WorkspaceLast
            | Self::InputNext
            | Self::InputPrevious
            | Self::RestoreShortcuts
            | Self::StopInputCapture
            | Self::RotationLock
            | Self::Zoom
            | Self::ZoomIn
            | Self::ZoomOut => false,
        }
    }

    /// Whether it is done again and again while its key is held.
    pub fn repeats(self) -> bool {
        let steps = ["volume-up", "volume-down", "brightness-up", "brightness-down", "keyboard-light-up"];
        matches!(self, Self::ZoomIn | Self::ZoomOut | Self::Switch { .. })
            || matches!(self, Self::Tell(name) if name == "keyboard-light-down" || steps.iter().any(|step| name.starts_with(step)))
    }

    /// Its shortcuts from what GNOME has under the names of its record, or nothing if one of them can not be had.
    pub(crate) fn gnomes_shortcuts(self, said: &[Option<&Value>]) -> Option<Value> {
        gnome::shortcuts(self.row()?, said)
    }

    /// GNOME's keys for it.
    pub fn default_shortcuts(self) -> Vec<Shortcut> {
        self.row().into_iter().flat_map(|row| row.keys).filter_map(|key| key.parse().ok()).collect()
    }
}

impl Serialize for Action {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let name = String::deserialize(from)?;
        Self::named(&name).ok_or_else(|| D::Error::custom(format!("there is no action \"{name}\"")))
    }
}

/// The keys that are held with another one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs, reason = "they are what they are called")]
pub struct Modifiers {
    pub super_: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A key with the ones held beside it, `Super+Shift+Left`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Shortcut {
    /// Those beside it.
    pub modifiers: Modifiers,
    /// The name of its symbol for XKB, one character, or [`Shortcut::ABOVE_TAB`].
    pub key: String,
}

impl Shortcut {
    /// The key above Tab, whatever is on it.
    pub const ABOVE_TAB: &str = "AboveTab";

    /// As somebody reads it, with what is on the key and not the name of that.
    pub fn said(&self) -> String {
        let mut said = self.clone();
        said.key = match self.key.as_str() {
            "space" => "Space".into(),
            "Prior" => "Page Up".into(),
            "Next" => "Page Down".into(),
            "Return" => "Enter".into(),
            key if key.chars().count() == 1 => key.to_uppercase(),
            key => key.replace('_', " "),
        };
        said.to_string()
    }
}

impl Setting for Shortcut {
    fn kind() -> Kind {
        Kind::Shortcut
    }
}

/// What is wrong with the text of a [`Shortcut`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoShortcut {
    /// It ends without a key.
    #[error("\"{0}\" has no key beside Super, Ctrl, Alt and Shift")]
    NoKey(String),
    /// What comes last is the name of no key.
    #[error("\"{0}\" names no key. One is a character or a name of XKB's, as in \"Super+a\" or \"Super+Left\"")]
    NoName(String),
    /// Something before the key is not held with others.
    #[error("\"{0}\" is not Super, Ctrl, Alt or Shift")]
    NoModifier(String),
}

impl FromStr for Shortcut {
    type Err = NoShortcut;

    fn from_str(text: &str) -> Result<Self, NoShortcut> {
        let none = || NoShortcut::NoKey(text.to_owned());
        // The last one may be the plus itself.
        let end = text.char_indices().next_back().ok_or_else(none)?.0;
        let (before, key) = text[..end].rfind('+').map_or(("", text), |at| (&text[..at], &text[at + 1..]));
        let mut modifiers = Modifiers::default();
        let set = |name: &str, modifiers: &mut Modifiers| {
            let held = match &*name.to_ascii_lowercase() {
                "super" => &mut modifiers.super_,
                "ctrl" => &mut modifiers.ctrl,
                "alt" => &mut modifiers.alt,
                "shift" => &mut modifiers.shift,
                _ => return false,
            };
            *held = true;
            true
        };
        for name in before.split('+').filter(|_| !before.is_empty()) {
            if !set(name, &mut modifiers) {
                return Err(NoShortcut::NoModifier(name.to_owned()));
            }
        }
        if key.is_empty() || key.len() > 1 && key.contains('+') || set(key, &mut Modifiers::default()) {
            return Err(none());
        }
        let mut chars = key.chars();
        let is_name = match (chars.next(), chars.next()) {
            (Some(one), None) => !one.is_control(),
            _ => key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        };
        if !is_name {
            return Err(NoShortcut::NoName(text.to_owned()));
        }
        Ok(Self { modifiers, key: key.to_owned() })
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Modifiers { super_, ctrl, alt, shift } = self.modifiers;
        for (held, name) in [(super_, "Super+"), (ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+")] {
            f.write_str(if held { name } else { "" })?;
        }
        f.write_str(&self.key)
    }
}

impl Serialize for Shortcut {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Shortcut {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from)?.parse().map_err(D::Error::custom)
    }
}

/// A program and what it is given: a text that is split into words by the rules of a shell. No shell runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Command {
    text: String,
    words: Vec<String>,
}

impl Command {
    // Older GNOME imports contain this autostart helper. Leave the file and row indices
    // intact, but let the desktop handle its original key even after Smile is uninstalled.
    fn legacy_picker(&self, shortcut: &Shortcut) -> bool {
        shortcut.key == "period"
            && shortcut.modifiers == (Modifiers { super_: true, ..Default::default() })
            && self.words()
                == [
                    "sh",
                    "-c",
                    "gdbus wait --session --timeout 5 it.mijorus.smile && gapplication launch it.mijorus.smile",
                ]
    }

    /// The program, and then what it is given.
    pub fn words(&self) -> &[String] {
        &self.words
    }
}

impl TryFrom<String> for Command {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let words = shlex::split(&text).ok_or_else(|| format!("a quote in {text:?} has no end"))?;
        if words.first().is_none_or(String::is_empty) || text.contains('\0') {
            return Err(format!("{text:?} names no program"));
        }
        Ok(Self { text, words })
    }
}

impl From<Command> for String {
    fn from(command: Command) -> Self {
        command.text
    }
}

impl Setting for Command {
    fn kind() -> Kind {
        Kind::Command
    }
}

table! {
    /// A program of the user's with a key: `[[keys.command]]`. It does nothing without either.
    pub struct KeyCommand {
        /// What the settings call it.
        pub name: Option<String> = None => Keyboard / Shown: "Name",
        /// Its key.
        pub shortcut: Option<Shortcut> = None => Keyboard / Shown: "Shortcut",
        /// The program and what it is given, in words as for a shell.
        pub command: Option<Command> = None => Keyboard / Shown: "Command",
    }
}

/// What a tap does: an action, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tap(pub Option<Action>);

impl Serialize for Tap {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(self.0.map_or(NONE, Action::name))
    }
}

impl<'de> Deserialize<'de> for Tap {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let name = String::deserialize(from)?;
        if name == NONE {
            Ok(Self(None))
        } else {
            Action::deserialize(name.into_deserializer()).map(|to| Self(Some(to)))
        }
    }
}

impl Setting for Tap {
    fn kind() -> Kind {
        Kind::Choice(iter::once(NOTHING).chain(actions()).collect())
    }
}

fn actions() -> impl Iterator<Item = Choice> {
    table::ROWS.iter().map(|row| Choice { value: row.name, label: row.label })
}

const NONE: &str = "none";
const NOTHING: Choice = Choice { value: NONE, label: "Nothing" };

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound<'a> {
    /// Something of the desktop's.
    To(Action),
    /// A program of the user's.
    Command(&'a Command),
}

/// The key bindings.
#[derive(Clone, Debug, PartialEq)]
pub struct Keys {
    /// The shortcuts of the actions that the file names.
    changed: BTreeMap<Action, Vec<Shortcut>>,
    /// What Super does when it is pressed and let go with nothing in between.
    super_tap: Tap,
    /// The same for the right one, when that is something else.
    right_super_tap: Option<Tap>,
    /// Programs with a key.
    pub commands: Vec<KeyCommand>,
}

impl Default for Keys {
    fn default() -> Self {
        let super_tap = Tap(Some(Action::Overview));
        Self { changed: BTreeMap::new(), super_tap, right_super_tap: None, commands: Vec::new() }
    }
}

impl Keys {
    /// What the left or the right Super does alone.
    pub fn super_tap(&self, right: bool) -> Option<Action> {
        self.right_super_tap.filter(|_| right).unwrap_or(self.super_tap).0
    }

    /// The shortcuts of an action, none when it has none.
    pub fn shortcuts(&self, action: Action) -> Vec<Shortcut> {
        self.changed.get(&action).cloned().unwrap_or_else(|| action.default_shortcuts())
    }

    /// Every shortcut with what it does. Of two that are the same the first one counts: what the user set is before what
    /// nobody touched.
    pub fn bindings(&self) -> impl Iterator<Item = (Shortcut, Bound<'_>)> {
        let of = |action: Action| self.shortcuts(action).into_iter().map(move |key| (key, Bound::To(action)));
        let changed = |action: &Action| self.changed.contains_key(action);
        let own = Action::all().filter(move |action| changed(action));
        let others = Action::all().filter(move |action| !changed(action));
        let commands = self.commands.iter().filter_map(|KeyCommand { shortcut, command, .. }| {
            let (key, program) = (shortcut.as_ref()?, command.as_ref()?);
            (!program.legacy_picker(key)).then(|| (key.clone(), Bound::Command(program)))
        });
        own.flat_map(of).chain(commands).chain(others.flat_map(of))
    }
}

const SUPER: &str = "super";
const SUPER_RIGHT: &str = "super-right";
const COMMAND: &str = "command";

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut keys = Self::default();
        for (name, value) in BTreeMap::<String, Value>::deserialize(from)? {
            let read = match (&*name, Action::named(&name)) {
                (SUPER, _) => Tap::deserialize(value).map(|tap| keys.super_tap = tap),
                (SUPER_RIGHT, _) => Tap::deserialize(value).map(|tap| keys.right_super_tap = Some(tap)),
                (COMMAND, _) => Vec::deserialize(value).map(|commands| keys.commands = commands),
                (_, Some(action)) => Vec::deserialize(value).map(|list| drop(keys.changed.insert(action, list))),
                (_, None) => continue,
            };
            read.map_err(|error| D::Error::custom(error.message()))?;
        }
        Ok(keys)
    }
}

impl Serialize for Keys {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut all = to.serialize_map(None)?;
        for action in Action::all() {
            all.serialize_entry(action.name(), &self.shortcuts(action))?;
        }
        all.serialize_entry(SUPER, &self.super_tap)?;
        if let Some(tap) = &self.right_super_tap {
            all.serialize_entry(SUPER_RIGHT, tap)?;
        }
        all.serialize_entry(COMMAND, &self.commands)?;
        all.end()
    }
}

impl Setting for Keys {
    fn kind() -> Kind {
        fn field<T: Setting>(name: &str, label: &'static str, help: &'static str, more: More) -> Field {
            let more = More { words: "shortcut key binding hotkey", ..more };
            let about = Some(About { page: Page::Keyboard, level: Level::Shown, label, more });
            Field { name: name.to_owned(), help, form: Form::of::<T>(), about }
        }
        let of_super = |import: Import| {
            let gnome = &["org.gnome.mutter overlay-key"];
            More { plugin: Plugin::Never, gnome, import: Some(import), ..More::NONE }
        };
        let commands = More {
            plugin: Plugin::Never,
            gnome: &["org.gnome.settings-daemon.plugins.media-keys custom-keybindings"],
            ..More::NONE
        };
        let tap = "What Super does when it is pressed and let go with nothing in between.";
        let right = "The same for the right one, when that is something else.";
        let own = [
            field::<Tap>(SUPER, "Super", tap, of_super(|said| gnome::super_tap(false, said))),
            field::<Tap>(SUPER_RIGHT, "Right Super", right, of_super(|said| gnome::super_tap(true, said))),
            field::<Vec<KeyCommand>>(COMMAND, "Commands", "Programs with a key.", commands),
        ];
        let of = |row: &table::Row| {
            let more =
                More { plugin: Plugin::Read, gnome: row.gnome.names, waits: row.waits.map(Waits::For), ..More::NONE };
            field::<Vec<Shortcut>>(row.name, row.label, "Its shortcuts.", more)
        };
        Kind::Table(own.into_iter().chain(table::ROWS.iter().map(of)).collect())
    }
}

choices! {
    /// Num Lock when the session begins.
    pub enum NumLock {
        /// As it was when the last one ended.
        Remember = "remember": "As It Was",
        /// It is on.
        On = "on": "On",
        /// It is off.
        Off = "off": "Off",
    }
}

/// A keyboard layout, `es` or with its variant `us(intl)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct KeyboardLayout {
    /// XKB's name for it.
    pub layout: String,
    /// XKB's name for the variant, or nothing.
    pub variant: String,
}

impl KeyboardLayout {
    /// How many can be in use, which is as many as XKB takes.
    pub const MOST: usize = 4;
}

impl TryFrom<String> for KeyboardLayout {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let (layout, variant) = match text.split_once('(') {
            Some((layout, rest)) => (layout, rest.strip_suffix(')').ok_or_else(|| format!("\"{text}\" has no end"))?),
            None => (&*text, ""),
        };
        // A comma would begin another one, and what is neither goes into the name of a file.
        let is_name = |part: &str| part.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
        if layout.is_empty() || !is_name(layout) || !is_name(variant) {
            return Err(format!("\"{text}\" is no layout"));
        }
        Ok(Self { layout: layout.to_owned(), variant: variant.to_owned() })
    }
}

impl From<KeyboardLayout> for String {
    fn from(KeyboardLayout { layout, variant }: KeyboardLayout) -> Self {
        if variant.is_empty() { layout } else { format!("{layout}({variant})") }
    }
}

impl Setting for KeyboardLayout {
    fn kind() -> Kind {
        Kind::KeyboardLayout
    }
}

/// An option of XKB's, `caps:escape`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct KeyboardOption(String);

impl KeyboardOption {
    /// Its name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for KeyboardOption {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        // A comma would begin another one.
        let is_option = !text.is_empty() && text.chars().all(|c| c.is_ascii_graphic() && c != ',');
        if is_option { Ok(Self(text)) } else { Err(format!("{text:?} is no option")) }
    }
}

impl From<KeyboardOption> for String {
    fn from(option: KeyboardOption) -> Self {
        option.0
    }
}

impl Setting for KeyboardOption {
    fn kind() -> Kind {
        Kind::KeyboardOption
    }
}

table! {
    /// Keyboards.
    pub struct Keyboard {
        /// The engines beside the layouts on the bar, with their framework's name first.
        pub input_methods: Vec<String> = Vec::new() => Keyboard / File: "Input Methods" {
            words: "ibus fcitx5 engine", plugin: Plugin::Never,
        },
        /// The layouts, the first one in use at the start, or the system's. Four count, which is as many as XKB takes.
        pub layouts: Vec<KeyboardLayout> = Vec::new() => Keyboard / Shown: "Layouts" {
            words: "input sources language", plugin: Plugin::Read, gnome: &["org.gnome.desktop.input-sources sources"],
            // Where all are input methods there is none to take.
            import: Some(|said| match (layouts(said[0]?), said[0]?.as_array()?.is_empty()) {
                (layouts, false) if layouts.is_empty() => None,
                (layouts, _) => Some(layouts.into()),
            }),
        },
        /// Whether each window has its own layout.
        pub layout_per_window: bool = false => Keyboard / Shown: "Layout for Each Window" {
            words: "input sources", gnome: &["org.gnome.desktop.input-sources per-window"],
        },
        /// Options of XKB's, like `caps:escape`.
        pub options: Vec<KeyboardOption> = Vec::new() => Keyboard / Shown: "Options" {
            words: "caps lock compose control swap xkb", plugin: Plugin::Never,
            gnome: &["org.gnome.desktop.input-sources xkb-options"],
        },
        /// Whether a key that is held types again and again.
        pub repeat: bool = true => Keyboard / Shown: "Repeat Keys" {
            gnome: &["org.gnome.desktop.peripherals.keyboard repeat"],
        },
        /// How long a key is held before that begins.
        pub repeat_delay: u32 = 500 => Keyboard / Shown: "Repeat Delay" {
            range: Some((100., 2000.)), unit: "ms", gnome: &["org.gnome.desktop.peripherals.keyboard delay"],
        },
        /// How often it types in a second.
        pub repeat_rate: u32 = 33 => Keyboard / Shown: "Repeat Speed" {
            range: Some((1., 200.)), unit: "per second", words: "rate interval",
            gnome: &["org.gnome.desktop.peripherals.keyboard repeat-interval"],
            // The time between two.
            import: Some(|said| Some(((1000. / said[0]?.as_integer()? as f64).round() as i64).into())),
        },
        /// Num Lock when the session begins.
        pub num_lock: NumLock = NumLock::Remember => Keyboard / Advanced: "Num Lock at Login" {
            gnome: &[
                "org.gnome.desktop.peripherals.keyboard remember-numlock-state",
                "org.gnome.desktop.peripherals.keyboard numlock-state",
            ],
            // The second one is how it was last, and nobody's choice.
            import: Some(|said| Some(if said[0].and_then(Value::as_bool) == Some(false) { "off" } else { "remember" }.into())),
        },
    }
}

/// What a gesture does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Nothing, and the app under the pointer hears of it.
    None,
    /// The overview follows the fingers.
    Overview,
    /// The switch between workspaces follows them.
    Workspaces,
    /// Scroll columns. At the ends, continue to another workspace only if workspaces run sideways.
    Sideways,
    /// Something that is done when they are lifted.
    Run(Action),
}

impl crate::Settings {
    /// Up/down and sideways, in that order. Pass `scrolling` only when the strip itself can be used
    /// (on the desktop, outside the overview). Only an axis left at its default follows the layout.
    pub fn swipe_gestures(&self, fingers: u32, vertical: bool, scrolling: bool) -> [Gesture; 2] {
        let g = &self.gestures;
        let (mut pair, up, across) = match fingers {
            3 => ([g.three_vertical, g.three_horizontal], "gestures.three-vertical", "gestures.three-horizontal"),
            4 => ([g.four_vertical, g.four_horizontal], "gestures.four-vertical", "gestures.four-horizontal"),
            _ => return [Gesture::None; 2],
        };
        if vertical {
            if *self.origin(up) == crate::Origin::Default {
                pair[0] = Gesture::Workspaces;
            }
            if *self.origin(across) == crate::Origin::Default {
                pair[1] = if scrolling && fingers == 3 { Gesture::Sideways } else { Gesture::Overview };
            }
        }
        pair
    }
}

impl Gesture {
    const FOLLOW: [(&str, Self); 4] = [
        (NONE, Self::None),
        ("overview", Self::Overview),
        ("workspaces", Self::Workspaces),
        ("sideways", Self::Sideways),
    ];
}

impl Serialize for Gesture {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Run(action) => action.serialize(to),
            _ => to.serialize_str(Self::FOLLOW.iter().find(|(_, gesture)| gesture == self).map_or(NONE, |of| of.0)),
        }
    }
}

impl<'de> Deserialize<'de> for Gesture {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let name = String::deserialize(from)?;
        let follows = Self::FOLLOW.iter().find(|(known, _)| *known == name).map(|(_, gesture)| *gesture);
        let action = follows.or_else(|| Action::named(&name).map(Self::Run));
        action.ok_or_else(|| D::Error::custom(format!("there is no action \"{name}\"")))
    }
}

impl Setting for Gesture {
    fn kind() -> Kind {
        let follow = [
            NOTHING,
            Choice { value: "overview", label: "Overview" },
            Choice { value: "workspaces", label: "Switch Workspaces" },
            Choice { value: "sideways", label: "Scroll Windows" },
        ];
        // The overview that follows the fingers has the name of the action.
        let others = actions().filter(|action| follow.iter().all(|one| one.value != action.value));
        Kind::Choice(follow.into_iter().chain(others).collect())
    }
}

table! {
    /// What three and four fingers on a touchpad do.
    pub struct Gestures {
        /// Three fingers up or down.
        pub three_vertical: Gesture = Gesture::Overview => Pointing / Shown: "Three Fingers Up or Down" {
            words: "swipe touchpad", plugin: Plugin::Read,
        },
        /// Three fingers to the left or the right.
        pub three_horizontal: Gesture = Gesture::Sideways => Pointing / Shown: "Three Fingers Sideways" {
            words: "swipe touchpad left right scroll windows move along the strip then switch workspaces", plugin: Plugin::Read,
        },
        /// Three fingers that come together or go apart.
        pub three_pinch: Gesture = Gesture::None => Pointing / Advanced: "Three-Finger Pinch" {
            words: "together spread touchpad", plugin: Plugin::Read,
        },
        /// Three fingers that rest.
        pub three_hold: Gesture = Gesture::None => Pointing / Advanced: "Three-Finger Hold" {
            words: "resting touchpad", plugin: Plugin::Read,
        },
        /// Four fingers up or down.
        pub four_vertical: Gesture = Gesture::Overview => Pointing / Shown: "Four Fingers Up or Down" {
            words: "swipe touchpad", plugin: Plugin::Read,
        },
        /// Four fingers to the left or the right.
        pub four_horizontal: Gesture = Gesture::Workspaces => Pointing / Shown: "Four Fingers Sideways" {
            words: "swipe touchpad left right scroll windows move along the strip then switch workspaces", plugin: Plugin::Read,
        },
        /// Four fingers that come together or go apart.
        pub four_pinch: Gesture = Gesture::None => Pointing / Advanced: "Four-Finger Pinch" {
            words: "together spread touchpad", plugin: Plugin::Read,
        },
        /// Four fingers that rest.
        pub four_hold: Gesture = Gesture::None => Pointing / Advanced: "Four-Finger Hold" {
            words: "resting touchpad", plugin: Plugin::Read,
        },
        /// How far the fingers go for one step, as a factor on GNOME's way.
        pub distance: f64 = 1. => Pointing / Shown: "Gesture Distance" {
            range: Some((0.5, 2.)), words: "swipe sensitivity touchpad",
        },
    }
}

choices! {
    /// What pushing into one display corner does.
    pub enum CornerAction {
        /// Off.
        Off = "off": "Off",
        /// Overview.
        Overview = "overview": "Overview",
        /// App Grid.
        Apps = "apps": "App Grid",
        /// Calendar and Notifications.
        Calendar = "calendar": "Calendar and Notifications",
        /// Quick Settings.
        Quick = "quick-settings": "Quick Settings",
        /// Screenshot.
        Screenshot = "screenshot": "Screenshot",
        /// Start Screensaver.
        Saver = "screensaver": "Start Screensaver",
        /// Lock Screen.
        Lock = "lock": "Lock Screen",
    }

    /// The corner of a display that opens the overview when the pointer is pushed into it.
    pub enum HotCorner {
        /// None.
        Off = "off": "Off",
        /// At the top left.
        TopLeft = "top-left": "Top Left",
        /// At the top right.
        TopRight = "top-right": "Top Right",
        /// At the bottom left.
        BottomLeft = "bottom-left": "Bottom Left",
        /// At the bottom right.
        BottomRight = "bottom-right": "Bottom Right",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{Origin, Settings};

    fn read(text: &str) -> (Settings, Vec<String>) {
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text.to_owned())], &Settings::default());
        (settings, mistakes.into_iter().map(|mistake| mistake.key).collect())
    }

    #[test]
    fn only_unassigned_swipes_follow_the_workspace_direction() {
        use Gesture::{None, Overview, Sideways, Workspaces};
        let settings = Settings::default();
        assert_eq!(settings.swipe_gestures(3, false, true), [Overview, Sideways]);
        assert_eq!(settings.swipe_gestures(4, false, false), [Overview, Workspaces]);
        assert_eq!(settings.swipe_gestures(3, true, true), [Workspaces, Sideways]);
        assert_eq!(settings.swipe_gestures(3, true, false), [Workspaces, Overview]);
        assert_eq!(settings.swipe_gestures(4, true, true), [Workspaces, Overview]);
        let (said, mistakes) = read(
            r#"
            [gestures]
            three-vertical = "overview"
            four-horizontal = "workspaces"
            four-vertical = "none"
        "#,
        );
        assert!(mistakes.is_empty());
        assert_eq!(said.swipe_gestures(3, true, false), [Overview, Overview]);
        assert_eq!(said.swipe_gestures(4, true, true), [None, Workspaces]);
    }

    #[test]
    fn a_shortcut_is_read_and_written_the_same() {
        for text in ["Super+Shift+Left", "Super+Ctrl+Alt+Shift+F1", "Print", "Super+ñ", "Super++", "+", "Alt+space"] {
            assert_eq!(text.parse::<Shortcut>().unwrap().to_string(), text);
        }
        assert_eq!("shift+super+a".parse::<Shortcut>().unwrap().to_string(), "Super+Shift+a");
        for text in
            ["", "Super", "Super+", "Super+Shift", "Hyper+a", "a+b", "Super+a\0b", "\0", "Super+\n", "Super+Page Up"]
        {
            assert!(text.parse::<Shortcut>().is_err(), "{text}");
        }
    }

    #[test]
    fn the_table_has_each_name_and_action_once_and_no_key_twice() {
        let rows = table::ROWS;
        assert_eq!(rows.iter().map(|row| row.name).collect::<BTreeSet<_>>().len(), rows.len());
        assert_eq!(rows.iter().map(|row| row.action).collect::<BTreeSet<_>>().len(), rows.len());
        let mut seen: Vec<(Shortcut, Scope, &str)> = Vec::new();
        for row in rows {
            assert_eq!(row.action.default_shortcuts().len(), row.keys.len(), "{}: one cannot be read", row.name);
            for key in row.action.default_shortcuts() {
                let twice = seen.iter().find(|(other, scope, _)| *other == key && scope.meets(row.scope));
                assert_eq!(twice, None, "{}", row.name);
                seen.push((key, row.scope, row.name));
            }
        }
    }

    #[test]
    fn a_previous_gnome_picker_does_not_shadow_native_emoji() {
        let run =
            r#"sh -c "gdbus wait --session --timeout 5 it.mijorus.smile && gapplication launch it.mijorus.smile""#;
        for (key, cmd, native) in
            [("Super+period", run, true), ("Super+period", "foot", false), ("Super+x", run, false)]
        {
            let (settings, mistakes) = read(&format!("[[keys.command]]\nshortcut = '{key}'\ncommand = '{cmd}'"));
            assert!(mistakes.is_empty(), "{mistakes:?}");
            let key: Shortcut = key.parse().unwrap();
            let (_, bound) = settings.keys.bindings().find(|(k, _)| k == &key).unwrap();
            if native {
                assert_eq!(bound, Bound::To(Action::Surface("emoji")));
            } else {
                assert!(matches!(bound, Bound::Command(_)));
            }
        }
    }

    #[test]
    fn a_key_of_the_users_is_before_that_of_an_action_nobody_touched() {
        let text = "[keys]\nemoji = [\"Super+s\", \"Super+e\"]\nclose = []\nsuper-right = \"none\"\n\
                    [[keys.command]]\nshortcut = \"Super+v\"\ncommand = \"foot\"";
        let (settings, mistakes) = read(text);
        assert!(mistakes.is_empty(), "{mistakes:?}");
        let keys = &settings.keys;
        let does = |text: &str| {
            let key: Shortcut = text.parse().unwrap();
            keys.bindings().find(|(shortcut, _)| *shortcut == key).map(|(_, bound)| bound)
        };
        assert_eq!(does("Super+s"), Some(Bound::To(Action::Surface("emoji"))));
        assert!(matches!(does("Super+v"), Some(Bound::Command(command)) if command.words() == ["foot"]));
        assert_eq!((does("Alt+F4"), does("Super+period")), (None, None));
        assert_eq!(does("Super+a"), Some(Bound::To(Action::Apps)));
        assert_eq!([false, true].map(|right| keys.super_tap(right)), [Some(Action::Overview), None]);
    }

    #[test]
    fn a_text_that_xkb_cannot_have_is_refused_with_its_line() {
        let text =
            "[keyboard]\noptions = [\"caps\\u0000\"]\nlayouts = [\"us\\u0000\"]\n[keys]\nclose = [\"Super+a\\u0000b\"]";
        let (_, mistakes) = Settings::from_layers([(Origin::User, text.to_owned())], &Settings::default());
        let mut told: Vec<_> = mistakes.iter().map(|mistake| (&*mistake.key, mistake.line)).collect();
        told.sort_unstable();
        assert_eq!(told, [("keyboard.layouts", Some(3)), ("keyboard.options", Some(2)), ("keys.close", Some(5))]);
    }

    #[test]
    fn a_command_is_split_as_a_shell_does() {
        let command = |text: &str| {
            let (settings, mistakes) = read(&format!("[[keys.command]]\nshortcut = \"Super+x\"\ncommand = {text}"));
            let command = settings.keys.commands.first().map(|command| command.command.clone());
            command.flatten().map(|command| command.words().to_vec()).ok_or(mistakes)
        };
        let words = |of: &[&str]| Ok(of.iter().map(ToString::to_string).collect::<Vec<_>>());
        let text = r#"'''foot -e  "my editor" 'a $HOME "b"' c\ d;e'''"#;
        assert_eq!(command(text), words(&["foot", "-e", "my editor", "a $HOME \"b\"", "c d;e"]));
        for wrong in [r#""foot 'a""#, "\"\"", "\"'' a\"", "3", r#""foot \u0000""#] {
            assert_eq!(command(wrong), Err(vec!["keys.command.command".to_owned()]), "{wrong}");
        }
    }

    #[test]
    fn a_wrong_value_costs_its_own_key_only() {
        let text = "[keys]\nemoji = [\"Super+e\"]\nclose = [\"Hyper+q\"]\nfly = [\"Super+f\"]\nsuper = \"land\"\n\
                    [keyboard]\nlayouts = [\"es\", \"us(intl)\"]\nrepeat-rate = 0\n\
                    [gestures]\nthree-vertical = \"quick-settings\"\nfour-hold = \"fly\"\ndistance = 3\n\
                    [overview]\nhot-corner = \"middle\"";
        let (settings, mut mistakes) = read(text);
        mistakes.sort();
        let wrong = ["gestures.distance", "gestures.four-hold", "keyboard.repeat-rate", "keys.close", "keys.fly"];
        assert_eq!(mistakes[..5], wrong);
        assert_eq!(mistakes[5..], ["keys.super", "overview.hot-corner"]);
        assert_eq!(settings.keys.shortcuts(Action::Surface("emoji"))[0].key, "e");
        assert_eq!(settings.keys.shortcuts(Action::Close), Action::Close.default_shortcuts());
        assert_eq!(settings.keyboard.layouts.iter().map(|of| &*of.variant).collect::<Vec<_>>(), ["", "intl"]);
        assert_eq!(settings.gestures.three_vertical, Gesture::Run(Action::Surface("quick-settings")));
        assert_eq!(settings.overview.hot_corner, HotCorner::TopLeft);
    }
}
