//! What keys, fingers and the corner do. A shortcut names a key by its symbol; which key of a keyboard that is depends on
//! the layout, and is the compositor's to find out.

mod devices;
mod table;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    str::FromStr,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use toml::Value;

pub use devices::*;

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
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

    /// On which workspaces its keys count.
    pub fn scope(self) -> Scope {
        self.row().map_or(Scope::Any, |row| row.scope)
    }

    /// Over what its keys work.
    pub fn works(self) -> Works {
        self.row().map_or(Works::OnWindows, |row| row.works)
    }

    /// Whether it is done again and again while its key is held.
    pub fn repeats(self) -> bool {
        let steps = ["volume-up", "volume-down", "brightness-up", "brightness-down", "keyboard-light-up"];
        matches!(self, Self::ZoomIn | Self::ZoomOut)
            || matches!(self, Self::Tell(name) if name == "keyboard-light-down" || steps.iter().any(|step| name.starts_with(step)))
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

/// A program of the user's with a key: `[[keys.command]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct KeyCommand {
    /// What the settings call it.
    #[serde(default)]
    pub name: String,
    /// Its key.
    pub shortcut: Shortcut,
    /// The program and what it is given. In the file that is one text, which is split into words by the rules of a shell,
    /// or a list of them. No shell runs.
    #[serde(deserialize_with = "words")]
    pub command: Vec<String>,
}

fn words<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    let value = Value::deserialize(from)?;
    let words = match value.as_str() {
        Some(text) => {
            shlex::split(text).ok_or_else(|| D::Error::custom(format!("a quote in \"{text}\" has no end")))?
        }
        None => Vec::<String>::deserialize(value).map_err(|error| D::Error::custom(error.message()))?,
    };
    if words.first().is_none_or(String::is_empty) || words.iter().any(|word| word.contains('\0')) {
        return Err(D::Error::custom("a command names a program"));
    }
    Ok(words)
}

/// What Super does when it is pressed and let go with nothing in between: `keys.super`, an action for both keys or
/// `{ left = "overview", right = "none" }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SuperTap {
    /// The left one.
    pub left: Option<Action>,
    /// The right one.
    pub right: Option<Action>,
}

impl Default for SuperTap {
    fn default() -> Self {
        Self { left: Some(Action::Overview), right: Some(Action::Overview) }
    }
}

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound<'a> {
    /// Something of the desktop's.
    To(Action),
    /// Something of the user's.
    Command(&'a KeyCommand),
}

/// The key bindings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    /// The shortcuts of the actions that the file names.
    changed: BTreeMap<Action, Vec<Shortcut>>,
    /// Super alone.
    pub super_tap: SuperTap,
    /// Programs with a key.
    pub commands: Vec<KeyCommand>,
}

impl Keys {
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
        let commands = self.commands.iter().map(|command| (command.shortcut.clone(), Bound::Command(command)));
        own.flat_map(of).chain(commands).chain(others.flat_map(of))
    }
}

const SUPER: &str = "super";
const COMMAND: &str = "command";
const NONE: &str = "none";

fn or_none(value: &Value) -> Result<Option<Action>, toml::de::Error> {
    if value.as_str() == Some(NONE) { Ok(None) } else { Action::deserialize(value.clone()).map(Some) }
}

fn super_tap(value: &Value) -> Result<SuperTap, toml::de::Error> {
    let Value::Table(sides) = value else {
        let both = or_none(value)?;
        return Ok(SuperTap { left: both, right: both });
    };
    let mut tap = SuperTap::default();
    for (side, value) in sides {
        *match &**side {
            "left" => &mut tap.left,
            "right" => &mut tap.right,
            _ => return Err(toml::de::Error::custom(format!("Super has no side \"{side}\""))),
        } = or_none(value)?;
    }
    Ok(tap)
}

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut keys = Self::default();
        for (name, value) in BTreeMap::<String, Value>::deserialize(from)? {
            let read = match &*name {
                SUPER => super_tap(&value).map(|tap| keys.super_tap = tap),
                COMMAND => Vec::deserialize(value).map(|commands| keys.commands = commands),
                _ => {
                    let Some(action) = Action::named(&name) else {
                        return Err(D::Error::custom(format!("there is no action \"{name}\"")));
                    };
                    Vec::deserialize(value).map(|list| drop(keys.changed.insert(action, list)))
                }
            };
            read.map_err(|error| D::Error::custom(error.message()))?;
        }
        Ok(keys)
    }
}

impl Serialize for Keys {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let name = |action: Option<Action>| Value::from(action.map_or(NONE, Action::name));
        let wrong = <S::Error as serde::ser::Error>::custom::<toml::ser::Error>;
        let mut all = BTreeMap::new();
        for (action, list) in &self.changed {
            all.insert(action.name(), Value::try_from(list).map_err(wrong)?);
        }
        if self.super_tap != SuperTap::default() {
            let SuperTap { left, right } = self.super_tap;
            let sides = [("left", left), ("right", right)].map(|(side, tap)| (side.to_owned(), name(tap)));
            all.insert(SUPER, Value::Table(sides.into_iter().collect()));
        }
        if !self.commands.is_empty() {
            all.insert(COMMAND, Value::try_from(&self.commands).map_err(wrong)?);
        }
        all.serialize(to)
    }
}

/// Whether Num Lock is on when the session begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NumLock {
    /// As it was when the last one ended.
    #[default]
    Remember,
    /// It is.
    On,
    /// It is not.
    Off,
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
            return Err(format!("\"{text}\" is no layout. One is like \"es\" or \"us(intl)\""));
        }
        Ok(Self { layout: layout.to_owned(), variant: variant.to_owned() })
    }
}

impl From<KeyboardLayout> for String {
    fn from(KeyboardLayout { layout, variant }: KeyboardLayout) -> Self {
        if variant.is_empty() { layout } else { format!("{layout}({variant})") }
    }
}

/// Keyboards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Keyboard {
    /// The layouts, the first one in use at the start, or none for the system's.
    #[serde(deserialize_with = "some_layouts")]
    pub layouts: Vec<KeyboardLayout>,
    /// Whether each window has its own.
    pub layout_per_window: bool,
    /// XKB's options, `caps:escape`.
    #[serde(deserialize_with = "options")]
    pub options: Vec<String>,
    /// Whether a key that is held types again and again.
    pub repeat: bool,
    /// After how many milliseconds.
    #[serde(deserialize_with = "delay")]
    pub repeat_delay: u32,
    /// How often in a second.
    #[serde(deserialize_with = "rate")]
    pub repeat_rate: u32,
    /// Num Lock at the start.
    pub num_lock: NumLock,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layouts: Vec::new(),
            layout_per_window: false,
            options: Vec::new(),
            repeat: true,
            repeat_delay: 500,
            repeat_rate: 33,
            num_lock: NumLock::Remember,
        }
    }
}

/// XKB has room for so many.
const LAYOUTS: usize = 4;

fn some_layouts<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<KeyboardLayout>, D::Error> {
    let layouts = Vec::<KeyboardLayout>::deserialize(from)?;
    let once: BTreeSet<_> = layouts.iter().collect();
    if layouts.len() > LAYOUTS || once.len() < layouts.len() {
        return Err(D::Error::custom(format!("at most {LAYOUTS} layouts, each of them once")));
    }
    Ok(layouts)
}

fn options<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    let options = Vec::<String>::deserialize(from)?;
    // A comma would begin another one.
    match options.iter().find(|option| option.chars().any(|c| c.is_control() || c == ',')) {
        Some(option) => Err(D::Error::custom(format!("\"{}\" is no option", option.escape_debug()))),
        None => Ok(options),
    }
}

fn between<'de, D: Deserializer<'de>, T>(from: D, least: T, most: T) -> Result<T, D::Error>
where
    T: Deserialize<'de> + PartialOrd + fmt::Display,
{
    let value = T::deserialize(from)?;
    if value >= least && value <= most {
        Ok(value)
    } else {
        Err(D::Error::custom(format!("{value} is not from {least} to {most}")))
    }
}

fn delay<'de, D: Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
    between(from, 100, 2000)
}

fn rate<'de, D: Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
    between(from, 1, 200)
}

fn distance<'de, D: Deserializer<'de>>(from: D) -> Result<f64, D::Error> {
    between(from, 0.5, 2.)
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
    /// On a scrolling workspace its strip follows them, else and beyond its end the switch between workspaces.
    Sideways,
    /// Something that is done when they are lifted.
    Run(Action),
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

/// What three and four fingers on a touchpad do.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
#[allow(missing_docs, reason = "each is the gesture that it is called after")]
pub struct Gestures {
    pub three_vertical: Gesture,
    pub three_horizontal: Gesture,
    pub three_pinch: Gesture,
    pub three_hold: Gesture,
    pub four_vertical: Gesture,
    pub four_horizontal: Gesture,
    pub four_pinch: Gesture,
    pub four_hold: Gesture,
    /// How much farther than GNOME's the fingers go for one step, from 0.5 to 2.
    #[serde(deserialize_with = "distance")]
    pub distance: f64,
}

impl Default for Gestures {
    fn default() -> Self {
        Self {
            three_vertical: Gesture::Overview,
            three_horizontal: Gesture::Sideways,
            three_pinch: Gesture::None,
            three_hold: Gesture::None,
            four_vertical: Gesture::Overview,
            four_horizontal: Gesture::Workspaces,
            four_pinch: Gesture::None,
            four_hold: Gesture::None,
            distance: 1.,
        }
    }
}

/// Which corner opens the overview when the pointer is pushed into it: `overview.hot-corner`, or `"off"`.
pub(crate) mod corner_or_off {
    use super::*;

    const OFF: &str = "off";

    pub fn serialize<S: Serializer>(corner: &Option<Corner>, to: S) -> Result<S::Ok, S::Error> {
        match corner {
            Some(corner) => corner.serialize(to),
            None => to.serialize_str(OFF),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Corner>, D::Error> {
        let value = Value::deserialize(from)?;
        if value.as_str() == Some(OFF) {
            return Ok(None);
        }
        Corner::deserialize(value).map(Some).map_err(|error| D::Error::custom(error.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Origin, Settings};

    fn read(text: &str) -> (Settings, Vec<String>) {
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text.to_owned())], &Settings::default());
        (settings, mistakes.into_iter().map(|mistake| mistake.key).collect())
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
    fn a_key_of_the_users_is_before_that_of_an_action_nobody_touched() {
        let text = "[keys]\nemoji = [\"Super+s\", \"Super+e\"]\nclose = []\nsuper = { right = \"none\" }\n\
                    [[keys.command]]\nshortcut = \"Super+v\"\ncommand = \"foot\"";
        let (settings, mistakes) = read(text);
        assert!(mistakes.is_empty(), "{mistakes:?}");
        let keys = &settings.keys;
        let does = |text: &str| {
            let key: Shortcut = text.parse().unwrap();
            keys.bindings().find(|(shortcut, _)| *shortcut == key).map(|(_, bound)| bound)
        };
        assert_eq!(does("Super+s"), Some(Bound::To(Action::Surface("emoji"))));
        assert!(matches!(does("Super+v"), Some(Bound::Command(command)) if command.command == ["foot"]));
        assert_eq!((does("Alt+F4"), does("Super+period")), (None, None));
        assert_eq!(does("Super+a"), Some(Bound::To(Action::Apps)));
        assert_eq!(keys.super_tap, SuperTap { left: Some(Action::Overview), right: None });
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
    fn a_command_is_split_as_a_shell_does_or_is_a_list() {
        let command = |text: &str| {
            let (settings, mistakes) = read(&format!("[[keys.command]]\nshortcut = \"Super+x\"\ncommand = {text}"));
            let command = settings.keys.commands.first().map(|command| command.command.clone());
            command.ok_or(mistakes)
        };
        let words = |of: &[&str]| Ok(of.iter().map(ToString::to_string).collect::<Vec<_>>());
        let text = r#"'''foot -e  "my editor" 'a $HOME "b"' c\ d;e'''"#;
        assert_eq!(command(text), words(&["foot", "-e", "my editor", "a $HOME \"b\"", "c d;e"]));
        assert_eq!(command(r#"["foot", "-e", "my editor", "'a"]"#), words(&["foot", "-e", "my editor", "'a"]));
        for wrong in [r#""foot 'a""#, "\"\"", "[]", "[\"\"]", "3", r#""foot \u0000""#] {
            assert_eq!(command(wrong), Err(vec!["keys.command".to_owned()]), "{wrong}");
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
        assert_eq!(settings.overview.hot_corner, Some(Corner::TopLeft));
        assert_eq!(read("[overview]\nhot-corner = \"off\"").0.overview.hot_corner, None);
        assert_eq!(read("[keyboard]\nlayouts = [\"es\", \"es\"]").1, ["keyboard.layouts"]);
    }

    #[test]
    fn what_is_written_is_read_as_the_same() {
        let text = "[keys]\nclose = [\"Super+q\"]\nsuper = \"apps\"\n[[keys.command]]\nshortcut = \"Super+x\"\ncommand = \"x\"";
        let keys = read(text).0.keys;
        let again = Keys::deserialize(Value::try_from(&keys).unwrap()).unwrap();
        assert_eq!(again, keys);
        let gestures = Gestures { three_hold: Gesture::Run(Action::Close), ..Gestures::default() };
        assert_eq!(Gestures::deserialize(Value::try_from(gestures).unwrap()).unwrap(), gestures);
    }
}
