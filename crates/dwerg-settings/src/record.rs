//! What is known of a setting besides its value, and the macros that write it down once.

use std::{collections::BTreeMap, path::PathBuf, sync::LazyLock};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use toml::{
    Value,
    de::{DeTable, DeValue},
};

use crate::edit;

/// What can be written for a value.
#[derive(Clone, Debug)]
pub enum Kind {
    /// `true` or `false`.
    Switch,
    /// A whole number.
    Whole,
    /// A number.
    Number,
    /// Any text.
    Text,
    /// A colour like `#36363a`.
    Colour,
    /// The path of a file or a folder.
    File,
    /// From one time of the day to another, like `20:00-06:00`.
    Times,
    /// A width and a height in pixels, like `2560x1440`.
    Size,
    /// How far to the right and how far down something is, like `[1920, 0]`.
    Place,
    /// A key with the ones held beside it, like `Super+Shift+Left`.
    Shortcut,
    /// A program and what it is given, in words as for a shell.
    Command,
    /// A keyboard layout, like `us(intl)`.
    KeyboardLayout,
    /// An option of XKB's, like `caps:escape`.
    KeyboardOption,
    /// One of these.
    Choice(Vec<Choice>),
    /// One of these kinds, tried in this order.
    Either(Vec<Kind>),
    /// Any number of the same.
    List(Box<Form>),
    /// Any number of the same, each under a name the user chooses.
    Map(Box<Form>),
    /// Named values, each of its own form.
    Table(Vec<Field>),
}

/// One of the values of a [`Kind::Choice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// As it is written in the file.
    pub value: &'static str,
    /// What the Settings app calls it.
    pub label: &'static str,
}

/// The kind of a value, and the check that its type makes.
#[derive(Clone, Debug)]
pub struct Form {
    /// What can be written.
    pub kind: Kind,
    fits: fn(&Value) -> Result<(), String>,
}

/// A type that a setting can have. Serde reads and writes it; this says what it is to somebody who can not see the type.
pub trait Setting: Serialize + DeserializeOwned {
    /// What can be written for it.
    fn kind() -> Kind;
}

impl Form {
    /// The form of a type.
    pub fn of<T: Setting>() -> Self {
        let fits = |value: &Value| T::deserialize(value.clone()).map(drop).map_err(|error| error.message().to_owned());
        Self { kind: T::kind(), fits }
    }

    /// Whether this can be a value here, with its numbers in a range.
    pub(crate) fn check(&self, value: &Value, range: Option<(f64, f64)>) -> Result<(), String> {
        let error = match (self.fits)(value) {
            Ok(()) if in_range(value, range) => return Ok(()),
            Ok(()) => None,
            Err(error) => Some(error),
        };
        let wanted =
            self.kind.wanted(range).filter(|_| !self.kind.has_many()).map(|wanted| format!("it has to be {wanted}"));
        Err(match (wanted, error) {
            (Some(wanted), Some(error)) if self.kind.is_parsed() => format!("{wanted}: {error}"),
            (Some(wanted), _) => wanted,
            (None, error) => error.unwrap_or_default(),
        })
    }
}

impl Kind {
    /// Whether the type tells more of a text that is wrong than what one is like.
    fn is_parsed(&self) -> bool {
        match self {
            Self::Shortcut | Self::Command | Self::KeyboardLayout | Self::KeyboardOption => true,
            Self::List(form) => form.kind.is_parsed(),
            _ => false,
        }
    }

    /// Whether there are more choices than somebody who made a mistake wants to read.
    fn has_many(&self) -> bool {
        match self {
            Self::Choice(choices) => choices.len() > 10,
            Self::List(form) => form.kind.has_many(),
            _ => false,
        }
    }

    /// What has to be written, for whoever wrote something else.
    fn wanted(&self, range: Option<(f64, f64)>) -> Option<String> {
        let range_or = |or: &str| range.map_or(or.to_owned(), |(least, most)| format!(" from {least} to {most}"));
        Some(match self {
            Self::Switch => "true or false".into(),
            Self::Whole => format!("a whole number{}", range_or(", 0 or more")),
            Self::Number => format!("a number{}", range_or("")),
            Self::Text => "a text".into(),
            Self::Colour => "a colour like \"#36363a\"".into(),
            Self::File => "a path".into(),
            Self::Times => "two times like \"20:00-06:00\"".into(),
            Self::Size => "a size like \"2560x1440\"".into(),
            Self::Place => "a place like [1920, 0]".into(),
            Self::Shortcut => "a shortcut like \"Super+Shift+Left\"".into(),
            Self::Command => "a program and what it is given, like \"foot -e nano\"".into(),
            Self::KeyboardLayout => "a layout like \"es\" or \"us(intl)\"".into(),
            Self::KeyboardOption => "an option like \"caps:escape\"".into(),
            Self::Choice(choices) => {
                choices.iter().map(|choice| format!("{:?}", choice.value)).collect::<Vec<_>>().join(" or ")
            }
            Self::Either(kinds) => {
                kinds.iter().map(|kind| kind.wanted(range)).collect::<Option<Vec<_>>>()?.join(" or ")
            }
            Self::List(form) => format!("a list, and each value in it {}", form.kind.wanted(range)?),
            Self::Map(_) | Self::Table(_) => return None,
        })
    }
}

fn in_range(value: &Value, range: Option<(f64, f64)>) -> bool {
    let number = match value {
        Value::Integer(number) => *number as f64,
        Value::Float(number) => *number,
        Value::Array(values) => return values.iter().all(|value| in_range(value, range)),
        _ => return true,
    };
    number.is_finite() && range.is_none_or(|(least, most)| (least..=most).contains(&number))
}

/// One name in a table of the file: a setting, or a section with more of them.
#[derive(Clone, Debug)]
pub struct Field {
    /// The name, as in the file.
    pub name: String,
    /// What it does, for the reference.
    pub help: &'static str,
    /// What can be written.
    pub form: Form,
    /// The rest, for a setting. A section has none.
    pub about: Option<About>,
}

/// Where the Settings app has a setting, and what it says there.
#[derive(Clone, Copy, Debug)]
pub struct About {
    /// The page.
    pub page: Page,
    /// How far from the user's eyes.
    pub level: Level,
    /// The words beside the control.
    pub label: &'static str,
    /// The rest.
    pub more: More,
}

/// What only some settings have to say.
#[derive(Clone, Copy, Debug)]
pub struct More {
    /// What the Settings app says under its label, for the few whose label is not enough. The help is for the reference.
    pub note: &'static str,
    /// The least and the most of each number in it.
    pub range: Option<(f64, f64)>,
    /// Words that find it, besides those of its label, its key and its help.
    pub words: &'static str,
    /// GNOME's names for it, each a schema and a key: `org.gnome.desktop.interface icon-theme`.
    pub gnome: &'static [&'static str],
    /// Makes its value from those of [`More::gnome`], in that order and without what nobody has set there. Without it
    /// the first one is the value.
    pub import: Option<Import>,
    /// What a plugin may do with it.
    pub plugin: Plugin,
    /// Whether it can give somebody a right. After a login at which the file can not be read it is its default, and not
    /// what it was: the user may just have taken that right away.
    pub opens: bool,
    /// What 0 means where it is no number like the others: `Never`.
    pub zero: &'static str,
    /// What a number counts, as it is written behind one: `px`. Nothing for a mere number.
    pub unit: &'static str,
    /// When a change is seen.
    pub applies: Applies,
    /// What has to be built before a change is seen at all. Nobody may be shown a control that seems to work.
    pub waits: Option<Waits>,
}

/// The package of `docs/ROADMAP.md` that makes a setting do something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    /// Until then it does nothing.
    For(&'static str),
}

impl std::fmt::Display for Waits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::For(package) => write!(f, "not yet: {package}"),
        }
    }
}

/// Makes a value from GNOME's, or nothing where it has none that fits.
pub type Import = fn(&[Option<&Value>]) -> Option<Value>;

impl More {
    /// Nothing more to say.
    pub const NONE: Self = Self {
        note: "",
        range: None,
        words: "",
        gnome: &[],
        import: None,
        plugin: Plugin::Set,
        opens: false,
        zero: "",
        unit: "",
        applies: Applies::AtOnce,
        waits: None,
    };
}

/// When a change of a setting is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    /// As soon as it is in the file.
    AtOnce,
    /// Windows that are open stay as they are.
    NewWindows,
    /// After the user has logged out and in again.
    NextLogin,
}

/// What a plugin may do with a setting, once the user has allowed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plugin {
    /// Read it and change it.
    Set,
    /// Only read it.
    Read,
    /// Neither.
    Never,
}

/// How a setting is reached in the Settings app. Its search finds all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// On its page.
    Shown,
    /// There too, behind the row "Advanced".
    Advanced,
    /// Only in the search, which opens the file.
    File,
}

/// A page of the Settings app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "each is the name of the page")]
pub enum Page {
    Network,
    Bluetooth,
    Headphones,
    Displays,
    Sound,
    Printers,
    Power,
    Pointing,
    Keyboard,
    Appearance,
    Screensaver,
    Bar,
    Windows,
    Workspaces,
    Notifications,
    Apps,
    Plugins,
    Privacy,
    Users,
    Fingerprint,
    Accessibility,
    Region,
    About,
}

impl Page {
    /// Its id, with which `dwerg-settings` opens it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Headphones => "headphones",
            Self::Displays => "displays",
            Self::Sound => "sound",
            Self::Printers => "printers",
            Self::Power => "power",
            Self::Pointing => "pointing",
            Self::Keyboard => "keyboard",
            Self::Appearance => "appearance",
            Self::Screensaver => "screensaver",
            Self::Bar => "bar",
            Self::Windows => "windows",
            Self::Workspaces => "workspaces",
            Self::Notifications => "notifications",
            Self::Apps => "apps",
            Self::Plugins => "plugins",
            Self::Privacy => "privacy",
            Self::Users => "users",
            Self::Fingerprint => "fingerprint",
            Self::Accessibility => "accessibility",
            Self::Region => "region",
            Self::About => "about",
        }
    }

    /// What it is called.
    pub fn title(self) -> &'static str {
        match self {
            Self::Network => "Wi-Fi and Network",
            Self::Bluetooth => "Bluetooth",
            Self::Headphones => "Headphones",
            Self::Displays => "Displays",
            Self::Sound => "Sound",
            Self::Printers => "Printers",
            Self::Power => "Power",
            Self::Pointing => "Touchpad and Mouse",
            Self::Keyboard => "Keyboard and Shortcuts",
            Self::Appearance => "Appearance",
            Self::Screensaver => "Screensaver",
            Self::Bar => "Bar and Dock",
            Self::Windows => "Windows and Tiling",
            Self::Workspaces => "Workspaces and Overview",
            Self::Notifications => "Notifications",
            Self::Apps => "Apps",
            Self::Plugins => "Plugins",
            Self::Privacy => "Privacy and Lock",
            Self::Users => "Users",
            Self::Fingerprint => "Fingerprint & Password",
            Self::Accessibility => "Accessibility",
            Self::Region => "Date, Language and Region",
            Self::About => "About",
        }
    }
}

/// A setting with everything that is known of it.
#[derive(Clone, Debug)]
pub struct Record {
    /// Its key as in the file, with a `*` for a name that the user chooses: `appearance.blur`, `apps.*.game`.
    pub key: String,
    /// What it does.
    pub help: &'static str,
    /// What can be written.
    pub form: Form,
    /// Its value while nobody has set it. Nothing when that depends on the system.
    pub default: Option<Value>,
    /// Where the Settings app has it, and what it says there.
    pub about: About,
}

impl Record {
    /// Its key for one of the names that the user chooses: `apps."org.example.Notes".game`.
    pub fn key_of(&self, name: &str) -> String {
        key(&self.key.split('.').map(|part| if part == "*" { name } else { part }.to_owned()).collect::<Vec<_>>())
    }
}

/// Every setting there is, in the order of the sections.
pub fn records() -> &'static [Record] {
    static RECORDS: LazyLock<Vec<Record>> = LazyLock::new(|| {
        let defaults = Value::try_from(crate::Values::default()).ok();
        let mut records = Vec::new();
        collect(&crate::Values::kind(), "", defaults.as_ref(), &mut records);
        records
    });
    &RECORDS
}

fn collect(kind: &Kind, path: &str, default: Option<&Value>, records: &mut Vec<Record>) {
    let below = |name: &str| if path.is_empty() { name.to_owned() } else { format!("{path}.{name}") };
    match kind {
        Kind::Table(fields) => {
            for Field { name, help, form, about } in fields {
                let (key, default) = (below(name), default.and_then(|table| table.get(name)));
                match about {
                    Some(about) => {
                        let form = form.clone();
                        records.push(Record { key, help, form, default: default.cloned(), about: *about });
                    }
                    None => collect(&form.kind, &key, default, records),
                }
            }
        }
        Kind::Map(form) => collect(&form.kind, &below("*"), None, records),
        _ => {}
    }
}

/// The whole file.
pub(crate) fn root() -> &'static Form {
    static ROOT: LazyLock<Form> = LazyLock::new(Form::of::<crate::Values>);
    &ROOT
}

/// What can be written at a place.
pub(crate) fn at(path: &[String]) -> Option<&'static Form> {
    path.iter().try_fold(root(), |form, name| match &form.kind {
        Kind::Table(fields) => fields.iter().find(|field| field.name == *name).map(|field| &field.form),
        Kind::Map(form) => Some(&**form),
        _ => None,
    })
}

/// Takes away what can give somebody a right.
pub(crate) fn close(value: &mut Value, kind: &Kind) {
    match (kind, value) {
        (Kind::Table(fields), Value::Table(table)) => {
            for field in fields {
                if field.about.is_some_and(|about| about.more.opens) {
                    table.remove(&field.name);
                } else if let Some(value) = table.get_mut(&field.name) {
                    close(value, &field.form.kind);
                }
            }
        }
        (Kind::Map(each), Value::Table(table)) => table.iter_mut().for_each(|(_, one)| close(one, &each.kind)),
        (Kind::List(each), Value::Array(list)) => list.iter_mut().for_each(|one| close(one, &each.kind)),
        (Kind::Either(kinds), value) => kinds.iter().for_each(|kind| close(value, kind)),
        _ => {}
    }
}

/// The parts of a key, which is written as in the file: `apps."org.example.Notes".game`.
pub(crate) fn path(key: &str) -> Option<Vec<String>> {
    // It is read as the key of a value, with nothing else beside it.
    let text = format!("{key}=0");
    let mut table = DeTable::parse(&text).ok()?.into_inner();
    let mut path = Vec::new();
    loop {
        let mut all = table.into_iter();
        let (Some((name, value)), None) = (all.next(), all.next()) else { return None };
        let whole = value.span() == (text.len() - 1..text.len());
        path.push(name.into_inner().into_owned());
        match value.into_inner() {
            DeValue::Table(below) => table = below,
            _ => return whole.then_some(path),
        }
    }
}

/// The key of a path, the way back.
pub(crate) fn key(path: &[String]) -> String {
    edit::key(path)
}

macro_rules! kinds {
    ($($type:ty: $kind:expr),* $(,)?) => { $(impl Setting for $type { fn kind() -> Kind { $kind } })* };
}

kinds! {
    bool: Kind::Switch,
    u32: Kind::Whole,
    f64: Kind::Number,
    String: Kind::Text,
    PathBuf: Kind::File,
    Colour: Kind::Colour,
}

impl<T: Setting> Setting for Option<T> {
    fn kind() -> Kind {
        T::kind()
    }
}

impl<T: Setting> Setting for Vec<T> {
    fn kind() -> Kind {
        Kind::List(Box::new(Form::of::<T>()))
    }
}

impl<T: Setting> Setting for BTreeMap<String, T> {
    fn kind() -> Kind {
        Kind::Map(Box::new(Form::of::<T>()))
    }
}

/// A value of one type, or else of another: a name or a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Either<A, B> {
    /// The first.
    This(A),
    /// The second.
    That(B),
}

impl<A: Setting, B: Setting> Setting for Either<A, B> {
    fn kind() -> Kind {
        Kind::Either(vec![A::kind(), B::kind()])
    }
}

/// A colour as the user wrote it, like `#36363a`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Colour(String);

impl Colour {
    /// Of red, green and blue.
    pub(crate) fn of([red, green, blue]: [u8; 3]) -> Self {
        Self(format!("#{red:02x}{green:02x}{blue:02x}"))
    }

    /// As it was written.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Red, green, blue and how much covers what is behind it.
    pub fn rgba(&self) -> [u8; 4] {
        let part = |at: usize| u8::from_str_radix(self.0.get(at..at + 2)?, 16).ok();
        [1, 3, 5, 7].map(|at| part(at).unwrap_or(255))
    }
}

impl TryFrom<String> for Colour {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let digits = text.strip_prefix('#').filter(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()));
        match digits.map(str::len) {
            Some(6 | 8) => Ok(Self(text)),
            _ => Err("no colour"),
        }
    }
}

impl From<Colour> for String {
    fn from(colour: Colour) -> Self {
        colour.0
    }
}

/// Writes a section of the settings: the struct with its defaults, and the record of each field. The form is in the
/// crate's head.
macro_rules! table {
    ($(
        $(#[doc = $about:literal])+
        pub struct $table:ident {
            $(
                $(#[doc = $help:literal])+
                pub $name:ident: $type:ty
                    $(= $default:expr => $page:ident / $level:ident: $label:literal
                        $({ $($what:ident: $is:expr),+ $(,)? })?)?
            ),* $(,)?
        }
    )+) => { $(
        $(#[doc = $about])+
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(default, rename_all = "kebab-case")]
        pub struct $table {
            $($(#[doc = $help])+ pub $name: $type,)*
        }

        impl Default for $table {
            fn default() -> Self {
                Self { $($name: $crate::record::table!(@default $($default)?),)* }
            }
        }

        impl $crate::record::Setting for $table {
            fn kind() -> $crate::record::Kind {
                $crate::record::Kind::Table(vec![$($crate::record::Field {
                    name: stringify!($name).trim_start_matches("r#").replace('_', "-"),
                    help: concat!($($help),+).trim_ascii(),
                    form: $crate::record::Form::of::<$type>(),
                    about: $crate::record::table!(@about $($page $level $label $($($what: $is),+)?)?),
                }),*])
            }
        }
    )+ };
    (@default) => { Default::default() };
    (@default $default:expr) => { $default };
    (@about) => { None };
    (@about $page:ident $level:ident $label:literal $($what:ident: $is:expr),*) => {
        Some($crate::record::About {
            page: $crate::record::Page::$page,
            level: $crate::record::Level::$level,
            label: $label,
            #[allow(clippy::needless_update, reason = "some say all there is")]
            more: $crate::record::More { $($what: $is,)* ..$crate::record::More::NONE },
        })
    };
}

/// Writes an enum whose values are names in the file, each with what the Settings app calls it.
macro_rules! choices {
    ($(
        $(#[doc = $about:literal])+
        pub enum $choice:ident {
            $($(#[doc = $help:literal])+ $name:ident = $value:literal: $label:literal),+ $(,)?
        }
    )+) => { $(
        $(#[doc = $about])+
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $choice {
            $($(#[doc = $help])+ #[serde(rename = $value)] $name,)+
        }

        impl $crate::record::Setting for $choice {
            fn kind() -> $crate::record::Kind {
                $crate::record::Kind::Choice(vec![$($crate::record::Choice { value: $value, label: $label }),+])
            }
        }
    )+ };
}

pub(crate) use {choices, table};

/// All settings for a person to read, in Markdown.
pub fn reference() -> String {
    let mut text = String::from("| Key | Value | Default | Seen | What it does |\n| --- | --- | --- | --- | --- |\n");
    for Record { key, help, form, default, about } in records() {
        let mut wanted = form.kind.wanted(about.more.range).unwrap_or_else(|| "a table".into());
        if !about.more.unit.is_empty() {
            wanted += &format!(", in {}", about.more.unit);
        }
        if !about.more.zero.is_empty() {
            wanted += &format!(", 0 for \"{}\"", about.more.zero);
        }
        let default = default.as_ref().map_or_else(|| "the system's".into(), |default| format!("`{default}`"));
        let seen = match about.more.applies {
            Applies::AtOnce => "at once",
            Applies::NewWindows => "in new windows",
            Applies::NextLogin => "at the next login",
        };
        let seen = match about.more.waits {
            Some(waits) => waits.to_string(),
            None => seen.into(),
        };
        text += &format!("| `{key}` | {wanted} | {default} | {seen} | {help} |\n");
    }
    text
}
