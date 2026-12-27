//! Takes over what the user has set in GNOME, from the text that `dconf dump /` prints.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    iter::Peekable,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    str::Chars,
};

use toml::Value;

use crate::{
    Action, Kind, NotWritten, Origin, check, edit, keys, read_settings,
    record::{self, records},
    write::{rewrite, with},
};

/// Where a session has settings that Dwerg could have as well.
const PLACES: [&str; 5] = [
    "org.gnome.desktop.",
    "org.gnome.mutter",
    "org.gnome.settings-daemon.",
    "org.gnome.shell ",
    "org.gnome.shell.keybindings ",
];

/// What GNOME itself writes there to know how it was.
const STATE: [&str; 2] = ["org.gnome.desktop.input-sources current", "org.gnome.desktop.input-sources mru-sources"];

/// What an extension writes into GNOME's own keys while it is on, so that it is nobody's choice
/// (`docs/research/owner-setup.md`).
const WRITTEN_BY_EXTENSIONS: [(&str, &[&str]); 2] = [
    (
        "tiling-assistant@leleat-on-github",
        &[
            "org.gnome.mutter edge-tiling",
            "org.gnome.desktop.wm.keybindings maximize",
            "org.gnome.desktop.wm.keybindings unmaximize",
            "org.gnome.mutter.keybindings toggle-tiled-left",
            "org.gnome.mutter.keybindings toggle-tiled-right",
        ],
    ),
    ("even-scroll@mbp14-linux", &["org.gnome.desktop.peripherals.touchpad scroll-speed"]),
];

/// What the user has set in GNOME, in Dwerg's words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FromGnome {
    /// The keys whose value there is not Dwerg's default, in the order of the records.
    pub values: Vec<(String, Value)>,
    /// GNOME's names of what is set there and goes nowhere: Dwerg has no such setting, or can not have that value.
    pub left: Vec<String>,
}

impl FromGnome {
    /// Reads the text that `dconf dump /` prints. `system` is what the distribution has set for everybody, by GNOME's
    /// names, where that is not GNOME's own default.
    pub fn read(dump: &str, system: &BTreeMap<String, Option<Value>>) -> Self {
        let own = parse(dump);
        let mut said = system.clone();
        said.extend(own.clone());
        for (extension, names) in WRITTEN_BY_EXTENSIONS {
            if is_on(&said, extension) {
                names.iter().for_each(|name| drop(said.remove(*name)));
            }
        }
        take_commands(&mut said);
        let mut carried = BTreeSet::new();
        let mut values = Vec::new();
        for record in records() {
            let more = &record.about.more;
            let own: Vec<_> = more.gnome.iter().map(|name| said.get(*name).and_then(Option::as_ref)).collect();
            if own.iter().all(Option::is_none) {
                continue;
            }
            let action = record.key.strip_prefix("keys.").and_then(Action::named);
            let value = match (more.import, action) {
                (Some(import), _) => import(&own),
                (_, Some(action)) => action.gnomes_shortcuts(&own),
                _ => own[0].and_then(|value| plain(&record.form.kind, value)),
            };
            let path = record::path(&record.key).unwrap_or_default();
            let Some(value) = value.filter(|value| check::one(&path, value).is_ok()) else { continue };
            let is_whole = |name: &&str| match said.get(*name).and_then(Option::as_ref) {
                Some(options) if *name == PICTURE_OPTIONS => !fits_otherwise(options),
                Some(sources) if *name == SOURCES => {
                    sources.as_array().is_some_and(|all| all.len() == keys::layouts(sources).len())
                }
                // Which of the others is taken over is for the picture's own records to say.
                _ => record.key != "appearance.background-colour" || *name == COLOUR,
            };
            carried.extend(more.gnome.iter().copied().filter(is_whole));
            if record.default.as_ref() != Some(&value) {
                values.push((record.key.clone(), value));
            }
        }
        let is_left = |name: &&String| {
            PLACES.iter().any(|place| name.starts_with(place))
                && !carried.contains(&***name)
                && !STATE.contains(&&***name)
                && !is_no_shortcut(name, said.get(*name))
                && !is_unseen(name, &said)
        };
        let left = own.keys().filter(|name| said.contains_key(*name)).filter(is_left).cloned().collect();
        Self { values, left }
    }

    /// Asks `dconf` for what the user of this session has set, and `gsettings` for what the distribution has.
    pub fn of_session() -> io::Result<Self> {
        let folders = std::env::var_os("XDG_DATA_DIRS").filter(|folders| !folders.is_empty());
        let folders = folders.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        Ok(Self::read(&dump()?, &system(std::env::split_paths(&folders))))
    }

    /// The keys that the user's file says nothing of yet, with what they would be.
    pub fn news(&self, file: &Path) -> Vec<(&str, &Value)> {
        let (settings, _) = read_settings(file, None);
        let is_new = |key: &str| *settings.origin(key) == Origin::Default;
        self.values.iter().filter(|(key, _)| is_new(key)).map(|(key, value)| (&**key, value)).collect()
    }

    /// Writes into the user's file what that says nothing of yet, all of it or nothing, and returns those keys.
    pub fn write(&self, file: &Path) -> Result<Vec<&str>, NotWritten> {
        let add = |before: &str| {
            let (mut text, mut written) = (before.to_owned(), Vec::new());
            for (key, value) in &self.values {
                let path = record::path(key).ok_or_else(|| NotWritten::Wrong(format!("{key} is no key")))?;
                let mut is_new = false;
                (_, text) = with(&text, &path, |said| {
                    is_new = said.is_none();
                    said.or_else(|| Some(value.clone()))
                })?;
                written.extend(is_new.then_some(&**key));
            }
            Ok((written, text))
        };
        rewrite(file, add, |_| Ok(()))
    }
}

impl std::fmt::Display for FromGnome {
    /// The text of a settings file.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut text = String::new();
        for (key, value) in &self.values {
            text =
                edit::with(&text, &record::path(key).unwrap_or_default(), None, Some(value)).ok_or(std::fmt::Error)?;
        }
        f.write_str(&text)
    }
}

const PICTURE_OPTIONS: &str = "org.gnome.desktop.background picture-options";
const COLOUR: &str = "org.gnome.desktop.background primary-color";
/// The colour at the other end, and which way it goes there from the first.
const GRADIENT: [&str; 2] =
    ["org.gnome.desktop.background secondary-color", "org.gnome.desktop.background color-shading-type"];

/// Whether GNOME shows a colour in place of the picture.
pub(crate) fn is_plain(options: Option<&Value>) -> bool {
    options.and_then(Value::as_str) == Some("none")
}

/// Whether it names no picture.
pub(crate) fn is_empty(address: &Value) -> bool {
    address.as_str() == Some("")
}

/// Whether something of the colour behind the picture is seen in GNOME.
pub(crate) fn shows_colour(options: Option<&Value>, address: Option<&Value>) -> bool {
    let beside =
        options.and_then(Value::as_str).is_some_and(|options| ["none", "centered", "scaled"].contains(&options));
    beside || address.is_some_and(is_empty)
}

/// Whether it is a colour of the background that is nowhere to be seen. Then there is nothing to miss: GNOME's own Settings
/// write all of them with each picture.
fn is_unseen(name: &str, said: &BTreeMap<String, Option<Value>>) -> bool {
    let value = |name: &str| said.get(name).and_then(Option::as_ref);
    let is_flat = || value(GRADIENT[1]).is_none_or(|way| way.as_str() == Some("solid"));
    let is_seen = || shows_colour(value(PICTURE_OPTIONS), value("org.gnome.desktop.background picture-uri"));
    name == COLOUR && !is_seen() || GRADIENT.contains(&name) && (is_flat() || !is_seen())
}

/// Whether the picture has a place on the display that it can not have here: it is stretched.
fn fits_otherwise(options: &Value) -> bool {
    options.as_str().is_some_and(|options| options == "stretched")
}

const SOURCES: &str = "org.gnome.desktop.input-sources sources";

/// Whether it is the shortcut of something that Dwerg has not, taken away. Then there is nothing to miss.
fn is_no_shortcut(name: &str, value: Option<&Option<Value>>) -> bool {
    let is_shortcut =
        name.contains("keybindings ") || name.starts_with("org.gnome.settings-daemon.plugins.media-keys ");
    let keys = value.and_then(Option::as_ref).and_then(Value::as_array);
    let is_known = || records().iter().any(|record| record.about.more.gnome.contains(&name));
    is_shortcut && keys.is_some_and(|keys| keys.iter().all(|key| key.as_str() == Some(""))) && !is_known()
}

const COMMANDS: &str = "org.gnome.settings-daemon.plugins.media-keys custom-keybindings";

/// Puts the user's commands in the place of the list of their folders. What can not be had stays where it is.
fn take_commands(said: &mut BTreeMap<String, Option<Value>>) {
    let list = said.get(COMMANDS).and_then(Option::as_ref).and_then(Value::as_array).cloned().unwrap_or_default();
    let folders: Vec<_> =
        list.iter().filter_map(Value::as_str).map(|path| path.trim_matches('/').replace('/', ".")).collect();
    // A folder that is in no list is what is left of a command that was removed.
    let is_there = |name: &str| {
        let folder = name.split(' ').next().unwrap_or_default();
        !folder.starts_with("org.gnome.settings-daemon.plugins.media-keys.") || folders.iter().any(|one| one == folder)
    };
    said.retain(|name, _| is_there(name));
    let mut commands = Vec::new();
    for folder in &folders {
        let names = ["name", "binding", "command"].map(|key| format!("{folder} {key}"));
        let [name, binding, command] = names.each_ref().map(|name| said.get(name).and_then(Option::as_ref));
        if let Some(command) = keys::command(name, binding, command) {
            commands.push(command);
            names.iter().for_each(|name| drop(said.remove(name)));
        }
    }
    if let Some(all) = said.get_mut(COMMANDS) {
        *all = Some(commands.into());
    }
}

/// What a distribution has set in place of GNOME's defaults. Only the names are taken from its files: which of several
/// counts is for `gsettings` to say. Without that program there is none.
fn system(folders: impl Iterator<Item = PathBuf>) -> BTreeMap<String, Option<Value>> {
    let mut names = BTreeSet::new();
    for folder in folders.filter_map(|folder| folder.join("glib-2.0/schemas").read_dir().ok()) {
        let files = folder.filter_map(|file| Some(file.ok()?.path()));
        for file in files.filter(|file| file.extension().is_some_and(|end| end == "override")) {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            // The part after the colon is the desktop that it is for.
            let of_gnome = |(schema, key, _): (&str, &str, &str)| match schema.split_once(':') {
                Some((schema, "GNOME")) => Some(format!("{schema} {key}")),
                Some(_) => None,
                None => Some(format!("{schema} {key}")),
            };
            names.extend(lines(&text).filter_map(of_gnome));
        }
    }
    if names.is_empty() {
        return BTreeMap::new();
    }
    let ran = Command::new("gsettings")
        .arg("list-recursively")
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .stdin(Stdio::null())
        .output();
    let said = ran.map(|ran| String::from_utf8_lossy(&ran.stdout).into_owned()).unwrap_or_default();
    let line = |line: &str| {
        let mut parts = line.splitn(3, ' ');
        let name = format!("{} {}", parts.next()?, parts.next()?);
        names.contains(&name).then_some((name, variant(parts.next()?)))
    };
    said.lines().filter_map(line).collect()
}

/// What `dconf` has, as text.
fn dump() -> io::Result<String> {
    let ran = Command::new("dconf").args(["dump", "/"]).stdin(Stdio::null()).output()?;
    if !ran.status.success() {
        return Err(io::Error::other(format!("dconf: {}", String::from_utf8_lossy(&ran.stderr).trim())));
    }
    String::from_utf8(ran.stdout).map_err(io::Error::other)
}

fn is_on(said: &BTreeMap<String, Option<Value>>, extension: &str) -> bool {
    let has = |key: &str| {
        let list = said.get(key).and_then(Option::as_ref).and_then(Value::as_array);
        list.is_some_and(|list| list.iter().any(|one| one.as_str() == Some(extension)))
    };
    let all_off = said.get("org.gnome.shell disable-user-extensions").and_then(Option::as_ref);
    has("org.gnome.shell enabled-extensions")
        && !has("org.gnome.shell disabled-extensions")
        && all_off != Some(&Value::Boolean(true))
}

/// A value that both have in the same way.
fn plain(kind: &Kind, value: &Value) -> Option<Value> {
    match (kind, value) {
        (Kind::Text | Kind::Choice(_), Value::String(text)) if text.is_empty() => None,
        (Kind::Number, Value::Integer(number)) => Some((*number as f64).into()),
        _ => Some(value.clone()),
    }
}

/// The path in an address like `file:///home/a%20b.png`.
pub(crate) fn address(text: &str) -> Option<String> {
    let path = text.strip_prefix("file://")?;
    let mut bytes = path.bytes();
    let mut plain = Vec::new();
    while let Some(byte) = bytes.next() {
        plain.push(match byte {
            b'%' => {
                let digit = |byte: Option<u8>| char::from(byte?).to_digit(16);
                (digit(bytes.next())? * 16 + digit(bytes.next())?) as u8
            }
            byte => byte,
        });
    }
    String::from_utf8(plain).ok().filter(|path| path.starts_with('/'))
}

/// All that a dump says, by schema and key. What is no plain value, as a table, is there without one.
fn parse(dump: &str) -> BTreeMap<String, Option<Value>> {
    let name = |folder: &str, key| format!("{} {key}", folder.trim_matches('/').replace('/', "."));
    lines(dump).map(|(folder, key, value)| (name(folder, key), variant(value))).collect()
}

/// Each value of such a file, with the head it is under and its name.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut head = "";
    text.lines().filter_map(move |line| {
        if let Some(new) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            head = new;
            return None;
        }
        line.split_once('=').map(|(key, value)| (head, key, value))
    })
}

/// Reads a value as GLib writes it.
pub(crate) fn variant(text: &str) -> Option<Value> {
    let mut chars = text.chars().peekable();
    let value = one(&mut chars, 0)?;
    chars.all(char::is_whitespace).then_some(value)
}

/// GLib's own limit is higher. No setting comes near this one.
const DEEPEST: usize = 16;

fn one(chars: &mut Peekable<Chars<'_>>, depth: usize) -> Option<Value> {
    while chars.next_if(|c| c.is_whitespace()).is_some() {}
    match *chars.peek()? {
        _ if depth > DEEPEST => None,
        '\'' | '"' => string(chars).map(Value::from),
        open @ ('[' | '(') => {
            chars.next();
            let close = if open == '[' { ']' } else { ')' };
            let mut all = Vec::new();
            loop {
                while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
                if chars.next_if_eq(&close).is_some() {
                    return Some(all.into());
                }
                all.push(one(chars, depth + 1)?);
            }
        }
        '{' | '<' => None,
        // The type, before the value.
        '@' => {
            while chars.next_if(|c| !c.is_whitespace()).is_some() {}
            one(chars, depth + 1)
        }
        _ => {
            let mut word = String::new();
            while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !",])".contains(*c)) {
                word.push(c);
            }
            match &*word {
                "true" => Some(true.into()),
                "false" => Some(false.into()),
                // The type, before the value.
                "byte" | "int16" | "uint16" | "int32" | "uint32" | "int64" | "uint64" | "double" | "objectpath"
                | "signature" => one(chars, depth + 1),
                _ => match word.strip_prefix("0x").map(|digits| i64::from_str_radix(digits, 16)) {
                    Some(number) => number.ok().map(Value::from),
                    None => word.parse::<i64>().map(Value::from).or_else(|_| word.parse::<f64>().map(Value::from)).ok(),
                },
            }
        }
    }
}

fn string(chars: &mut Peekable<Chars<'_>>) -> Option<String> {
    let quote = chars.next()?;
    let mut text = String::new();
    loop {
        match chars.next()? {
            c if c == quote => return Some(text),
            '\\' => {
                let digits = |chars: &mut Peekable<Chars<'_>>, count: usize| {
                    let digits: String = chars.by_ref().take(count).collect();
                    u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32)
                };
                text.push(match chars.next()? {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'a' => '\u{7}',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'v' => '\u{b}',
                    'u' => digits(chars, 4)?,
                    'U' => digits(chars, 8)?,
                    c => c,
                });
            }
            c => text.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// What a session has whose owner changed much, with what two extensions have left there.
    const DUMP: &str = r#"[org/gnome/desktop/background]
color-shading-type='solid'
picture-uri='file:///home/a%20b/Dunes%20%C3%B1.jxl'
picture-uri-dark='file:///home/a%20b/night.jxl'

[org/gnome/desktop/calendar]
show-weekdate=false

[org/gnome/desktop/input-sources]
sources=[('xkb', 'es')]

[org/gnome/desktop/interface]
clock-format='24h'
clock-show-date=false
color-scheme='prefer-dark'
cursor-theme='Bibata-Modern-Classic'
document-font-name='Geist Serif 12'
enable-animations=false
font-antialiasing='rgba'
font-name='Geist 11'
gtk-theme='adw-gtk3-dark'
icon-theme='Colloid-Dark'
monospace-font-name='Geist Mono 11'
show-battery-percentage=true
text-scaling-factor=1.1000000000000001

[org/gnome/desktop/peripherals/touchpad]
scroll-speed=0.20999999999999999

[org/gnome/desktop/session]
idle-delay=uint32 300

[org/gnome/desktop/wm/keybindings]
maximize=@as []

[org/gnome/desktop/wm/preferences]
button-layout='close,minimize:appmenu'
num-workspaces=3
workspace-names=['web', "it's", 'dev']

[org/gnome/mutter]
dynamic-workspaces=false
edge-tiling=false

[org/gnome/settings-daemon/plugins/color]
night-light-enabled=true
night-light-schedule-automatic=false
night-light-schedule-from=21.5
night-light-temperature=uint32 3200

[org/gnome/settings-daemon/plugins/power]
power-button-action='hibernate'
sleep-inactive-ac-timeout=3600
sleep-inactive-ac-type='nothing'

[org/gnome/desktop/wm/preferences]
auto-raise=true
auto-raise-delay=250
focus-mode='sloppy'
mouse-button-modifier='<Alt>'
raise-on-click=false
resize-with-right-button=true

[org/gnome/mutter]
attach-modal-dialogs=false
center-new-windows=false

[org/gnome/shell]
enabled-extensions=['tiling-assistant@leleat-on-github', 'even-scroll@mbp14-linux']
favorite-apps=['org.gnome.Nautilus.desktop', 'com.mitchellh.ghostty.desktop']

[org/gnome/shell/extensions/x]
y={'a': <1>}
"#;

    #[test]
    fn what_was_set_in_gnome_is_a_settings_file() {
        let from = FromGnome::read(DUMP, &BTreeMap::new());
        let values: Vec<_> = from.values.iter().map(|(key, value)| format!("{key} = {value}")).collect();
        let wanted = [
            "appearance.style = \"dark\"",
            "appearance.wallpaper = \"/home/a b/Dunes ñ.jxl\"",
            "appearance.wallpaper-dark = \"/home/a b/night.jxl\"",
            "appearance.cursor = \"Bibata-Modern-Classic\"",
            "appearance.icons = \"Colloid-Dark\"",
            "motion.reduced = true",
            "fonts.interface = \"Geist 11\"",
            "fonts.document = \"Geist Serif 12\"",
            "fonts.monospace = \"Geist Mono 11\"",
            "fonts.scale = 1.1",
            "fonts.antialiasing = \"subpixel\"",
            "bar.battery-percentage = true",
            "clock.format = \"24h\"",
            "clock.date = false",
            "dock.pinned = [\"org.gnome.Nautilus\", \"com.mitchellh.ghostty\"]",
            "windows.buttons = \"minimise-close\"",
            "windows.buttons-side = \"left\"",
            "windows.focus = \"sloppy\"",
            "windows.raise = 250",
            "windows.centre-new = false",
            "windows.attach-dialogs = false",
            "windows.modifier = \"alt\"",
            "windows.modifier-resizes = true",
            "workspaces.count = 3",
            "workspaces.names = [\"web\", \"it's\", \"dev\"]",
            "night-light.when = \"21:30-06:00\"",
            "night-light.temperature = 3200",
            "power.suspend-plugged = 0",
            "keyboard.layouts = [\"es\"]",
        ];
        let sorted = |mut lines: Vec<String>| {
            lines.sort();
            lines
        };
        assert_eq!(sorted(values), sorted(wanted.map(Into::into).into()));
        // What the two extensions wrote is neither there nor among these.
        let left =
            ["org.gnome.settings-daemon.plugins.power power-button-action", "org.gnome.shell enabled-extensions"];
        assert_eq!(from.left, left);
        let (settings, mistakes) =
            crate::Settings::from_layers([(crate::Origin::User, from.to_string())], &crate::Settings::default());
        assert_eq!(mistakes, []);
        assert!(from.values.iter().all(|(key, value)| settings.value(key).as_ref() == Some(value)));
    }

    fn imported(dump: &str) -> FromGnome {
        FromGnome::read(dump, &BTreeMap::new())
    }

    #[test]
    fn what_dwerg_can_not_have_is_told_and_not_made_into_something_else() {
        let power = "[org/gnome/settings-daemon/plugins/power]";
        let light = "[org/gnome/settings-daemon/plugins/color]\nnight-light-enabled=true";
        let background = "[org/gnome/desktop/background]";
        let shell = "[org/gnome/shell]\nenabled-extensions=['tiling-assistant@leleat-on-github']";
        let edges = "[org/gnome/mutter]\nedge-tiling=false";
        for (dump, values, left) in [
            (
                format!("{power}\nsleep-inactive-ac-timeout=1200\nsleep-inactive-ac-type='suspend'"),
                "power.suspend-plugged = 1200",
                "",
            ),
            (format!("{power}\nsleep-inactive-battery-timeout=1200"), "power.suspend-battery = 1200", ""),
            (format!("{power}\nsleep-inactive-ac-type='nothing'"), "power.suspend-plugged = 0", ""),
            (
                format!("{power}\nsleep-inactive-ac-timeout=1200\nsleep-inactive-ac-type='shutdown'"),
                "",
                "sleep-inactive-ac-timeout sleep-inactive-ac-type",
            ),
            (format!("{power}\nsleep-inactive-battery-type='hibernate'"), "", "sleep-inactive-battery-type"),
            (light.into(), "night-light.when = \"sun\"", ""),
            (format!("{light}\nnight-light-schedule-automatic=false"), "night-light.when = \"20:00-06:00\"", ""),
            ("[org/gnome/mutter]\ndynamic-workspaces=false".into(), "workspaces.count = 4", ""),
            ("[org/gnome/desktop/wm/preferences]\nnum-workspaces=7".into(), "", ""),
            ("[org/gnome/mutter]\nworkspaces-only-on-primary=false".into(), "workspaces.displays = \"together\"", ""),
            ("[org/gnome/desktop/interface]\naccent-color='wallpaper'".into(), "", "accent-color"),
            ("[org/gnome/desktop/interface]\naccent-color='teal'".into(), "appearance.accent = \"teal\"", ""),
            (format!("{background}\npicture-uri='file:///a.xml'"), "", "picture-uri"),
            (
                format!("{background}\npicture-uri='file:///a.JPG'\npicture-options='spanned'"),
                "appearance.wallpaper = \"/a.JPG\"\nappearance.wallpaper-fit = \"span\"",
                "",
            ),
            (
                format!("{background}\npicture-options='centered'"),
                "appearance.wallpaper-fit = \"centre\"\nappearance.background-colour = \"#023c88\"",
                "",
            ),
            (format!("{background}\npicture-options='wallpaper'"), "appearance.wallpaper-fit = \"tile\"", ""),
            // The colour beside the picture, and none where the picture is all over it.
            (
                format!("{background}\npicture-options='scaled'\nprimary-color='#123456'\nsecondary-color='#fff'"),
                "appearance.wallpaper-fit = \"fit\"\nappearance.background-colour = \"#123456\"",
                "",
            ),
            (
                format!("{background}\npicture-options='scaled'\nprimary-color='#fff'"),
                "appearance.wallpaper-fit = \"fit\"",
                "primary-color",
            ),
            (
                format!("{background}\nprimary-color='#123456'\nsecondary-color='#fff'\ncolor-shading-type='vertical'"),
                "",
                "",
            ),
            (
                format!(
                    "{background}\npicture-uri=''\nprimary-color='#123456'\nsecondary-color='#fff'\ncolor-shading-type='vertical'"
                ),
                "appearance.wallpaper = \"#123456\"\nappearance.background-colour = \"#123456\"",
                "color-shading-type secondary-color",
            ),
            (
                format!("{background}\npicture-uri='file:///a.JPG'\npicture-options='stretched'"),
                "appearance.wallpaper = \"/a.JPG\"",
                "picture-options",
            ),
            (
                format!(
                    "{background}\npicture-uri='file:///a.png'\npicture-uri-dark='file:///b.png'\npicture-options='none'\nprimary-color='#123456'"
                ),
                "appearance.wallpaper = \"#123456\"\nappearance.background-colour = \"#123456\"",
                "picture-uri-dark",
            ),
            (
                format!("{background}\npicture-options='none'\nprimary-color='#12ff34ff56ff'"),
                "appearance.wallpaper = \"#123456\"\nappearance.background-colour = \"#123456\"",
                "",
            ),
            (
                format!("{background}\npicture-options='none'\nprimary-color='#fff'"),
                "",
                "picture-options primary-color",
            ),
            (
                format!("{background}\npicture-options='none'"),
                "appearance.wallpaper = \"#023c88\"\nappearance.background-colour = \"#023c88\"",
                "",
            ),
            (format!("{edges}\n{shell}"), "", "enabled-extensions"),
            (
                format!("{edges}\n{shell}\ndisabled-extensions=['tiling-assistant@leleat-on-github']"),
                "",
                "edge-tiling disabled-extensions enabled-extensions",
            ),
            (
                format!("{edges}\n{shell}\ndisable-user-extensions=true"),
                "",
                "edge-tiling disable-user-extensions enabled-extensions",
            ),
        ] {
            let from = imported(&dump);
            let now: Vec<_> = from.values.iter().map(|(key, value)| format!("{key} = {value}")).collect();
            assert_eq!(now.join("\n"), values, "{dump}");
            let names: Vec<_> = from.left.iter().filter_map(|name| Some(name.split_once(' ')?.1)).collect();
            assert_eq!(names.join(" "), left, "{dump}");
        }
    }

    /// The schema of each group of shortcuts, as a dump has it.
    const WM: &str = "[org/gnome/desktop/wm/keybindings]";
    const MEDIA: &str = "[org/gnome/settings-daemon/plugins/media-keys]";

    #[test]
    fn keys_and_devices_are_taken_over_as_they_were_or_told() {
        let mutter = "[org/gnome/mutter]";
        let edges = "[org/gnome/mutter/keybindings]";
        let shell = "[org/gnome/shell/keybindings]";
        let sources = "[org/gnome/desktop/input-sources]";
        let keyboard = "[org/gnome/desktop/peripherals/keyboard]";
        let pad = "[org/gnome/desktop/peripherals/touchpad]";
        let mouse = "[org/gnome/desktop/peripherals/mouse]";
        let assistant = "[org/gnome/shell]\nenabled-extensions=['tiling-assistant@leleat-on-github']";
        for (dump, values, left) in [
            (format!("{WM}\nclose=['<Super>q', '<Alt>F4']"), "keys.close = [\"Super+q\", \"Alt+F4\"]", ""),
            (format!("{WM}\nclose=@as []\nminimize=['']"), "keys.close = []\nkeys.minimise = []", ""),
            (format!("{WM}\nclose=['<Alt>F4']"), "", ""),
            // One that can not be had is no reason to take another one away.
            (format!("{WM}\nclose=['<Super>q', '<Hyper>q']"), "", "close"),
            // What it has besides GNOME's stays.
            (format!("{WM}\nmaximize=['<Super>m']"), "keys.maximise = [\"Super+m\", \"Super+KP_5\"]", ""),
            (format!("{edges}\ntoggle-tiled-left=['<Super>j']"), "keys.tile-left = [\"Super+j\", \"Super+KP_4\"]", ""),
            // GNOME has one name for what are two here.
            (format!("{WM}\nunmaximize=['<Super>Down']"), "keys.unmaximise = []", ""),
            (format!("{WM}\nunmaximize=['<Super>b', '<Alt>F5']"), "keys.restore = [\"Super+b\"]", ""),
            // And two for what is one here: the user's, and what the keyboard has for it.
            (
                format!("{MEDIA}\nvolume-up=['<Super>plus']"),
                "keys.volume-up = [\"Super+plus\", \"XF86AudioRaiseVolume\"]",
                "",
            ),
            (format!("{MEDIA}\nvolume-up-static=@as []"), "keys.volume-up = []", ""),
            (format!("{MEDIA}\nvolume-up=['']"), "", ""),
            // Which windows Alt and Tab go through is another setting's to say.
            (
                format!("{WM}\nswitch-applications=['<Super>Tab']\nswitch-windows=['<Alt>Tab']"),
                "",
                "switch-applications switch-windows",
            ),
            // What Dwerg has not is missed only by who had a key for it.
            (format!("{shell}\nswitch-to-application-1=@as []"), "", ""),
            (format!("{shell}\nswitch-to-application-1=['<Super>F1']"), "", "switch-to-application-1"),
            (format!("{WM}\nmaximize=@as []\nclose=@as []\n{assistant}"), "keys.close = []", "enabled-extensions"),
            (format!("{mutter}\noverlay-key=''"), "keys.super = \"none\"", ""),
            (format!("{mutter}\noverlay-key='Super'"), "", ""),
            (format!("{mutter}\noverlay-key='Super_L'"), "keys.super-right = \"none\"", ""),
            (format!("{mutter}\noverlay-key='Super_R'"), "keys.super = \"none\"\nkeys.super-right = \"overview\"", ""),
            (format!("{mutter}\noverlay-key='Control_R'"), "", "overlay-key"),
            (
                format!(
                    "{sources}\nsources=[('xkb', 'us+intl'), ('ibus', 'mozc-jp'), ('xkb', 'es')]\nmru-sources=[('xkb', 'es')]"
                ),
                "keyboard.layouts = [\"us(intl)\", \"es\"]",
                "sources",
            ),
            (format!("{sources}\nsources=[('ibus', 'mozc-jp')]"), "", "sources"),
            (format!("{sources}\nsources=@a(ss) []"), "", ""),
            (
                format!("{sources}\nxkb-options=['caps:escape', 'compose:ralt']\nper-window=true"),
                "keyboard.layout-per-window = true\nkeyboard.options = [\"caps:escape\", \"compose:ralt\"]",
                "",
            ),
            (
                format!("{keyboard}\ndelay=uint32 250\nrepeat-interval=uint32 20\nnumlock-state=true"),
                "keyboard.repeat-delay = 250\nkeyboard.repeat-rate = 50",
                "",
            ),
            (format!("{keyboard}\nrepeat-interval=uint32 30"), "", ""),
            (format!("{keyboard}\nrepeat-interval=uint32 0"), "", "repeat-interval"),
            (format!("{keyboard}\nremember-numlock-state=false"), "keyboard.num-lock = \"off\"", ""),
            (
                format!("{pad}\nsend-events='disabled-on-external-mouse'\nclick-method='areas'\naccel-profile='flat'"),
                "touchpad.enabled = \"no-mouse\"\ntouchpad.acceleration = \"flat\"\ntouchpad.secondary-click = \"corner\"",
                "",
            ),
            (
                format!("{pad}\nclick-method='default'\ntwo-finger-scrolling-enabled=false"),
                "",
                "click-method two-finger-scrolling-enabled",
            ),
            (
                format!("{pad}\ntwo-finger-scrolling-enabled=false\nedge-scrolling-enabled=true\nscroll-speed=0.5"),
                "touchpad.scroll-speed = 0.5\ntouchpad.scroll-method = \"edge\"",
                "",
            ),
            (format!("{pad}\ndisable-while-typing=false"), "touchpad.off-while-typing = 0", ""),
            (format!("{pad}\ndisable-while-typing-timeout=uint32 200"), "touchpad.off-while-typing = 200", ""),
            (
                format!("{mouse}\nleft-handed=true\nspeed=-0.5"),
                "mouse.speed = -0.5\nmouse.primary-button = \"right\"",
                "",
            ),
            (
                "[org/gnome/desktop/peripherals/pointingstick]\naccel-profile='flat'".into(),
                "pointing-stick.acceleration = \"flat\"",
                "",
            ),
            ("[org/gnome/desktop/interface]\nenable-hot-corners=false".into(), "overview.hot-corner = \"off\"", ""),
        ] {
            let from = imported(&dump);
            let mut now: Vec<_> = from.values.iter().map(|(key, value)| format!("{key} = {value}")).collect();
            let mut wanted: Vec<_> = values.lines().collect();
            now.sort();
            wanted.sort_unstable();
            assert_eq!(now, wanted, "{dump}");
            let names: Vec<_> = from.left.iter().filter_map(|name| Some(name.split_once(' ')?.1)).collect();
            assert_eq!(names.join(" "), left, "{dump}");
        }
    }

    #[test]
    fn importing_a_legacy_picker_keeps_the_other_commands() {
        let path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings";
        let dump = format!(
            r#"{MEDIA}
custom-keybindings=['{path}/emoji/', '{path}/terminal/']
[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/emoji]
binding='<Super>period'
command='sh -c "gdbus wait --session --timeout 5 it.mijorus.smile && gapplication launch it.mijorus.smile"'
[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/terminal]
binding='<Super>t'
command='foot'
"#
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        imported(&dump).write(&file).unwrap();
        let (settings, mistakes) = crate::read_settings(&file, None);
        assert!(mistakes.is_empty());
        assert_eq!(settings.keys.commands.len(), 1);
        assert_eq!(settings.keys.commands[0].command.as_ref().unwrap().words(), ["foot"]);
    }

    #[test]
    fn keys_from_gnome_are_the_users_own() {
        let folder =
            |number: u8| format!("/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom{number}/");
        let of = |number: u8, binding: &str, command: &str| {
            format!(
                "[{}]\nbinding='{binding}'\ncommand='{command}'\nname='No. {number}'\n",
                folder(number).trim_matches('/')
            )
        };
        let list = [0, 1, 2].map(|number| format!("'{}'", folder(number))).join(", ");
        let dump = [
            format!("{WM}\nclose=['<Super>s']\nminimize=@as []\n"),
            format!("{MEDIA}\ncustom-keybindings=[{list}]\n"),
            of(0, "<Super>a", "foot -e \"nano x\""),
            of(1, "<Super>x", "foot \"open"),
            of(2, "", "foot"),
            of(3, "<Super>y", "removed long ago"),
        ];
        let from = imported(&dump.concat());
        let told: Vec<_> = from.left.iter().filter_map(|name| name.rsplit_once('.')).map(|(_, name)| name).collect();
        assert_eq!(
            told,
            [
                "custom1 binding",
                "custom1 command",
                "custom1 name",
                "custom2 binding",
                "custom2 command",
                "custom2 name"
            ]
        );

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        assert_eq!(from.write(&file).unwrap(), ["keys.command", "keys.close", "keys.minimise"]);
        let (settings, mistakes) = crate::read_settings(&file, None);
        assert_eq!(mistakes, []);
        for key in ["keys.command", "keys.close", "keys.minimise"] {
            assert_eq!(settings.origin(key), &Origin::User, "{key}");
        }
        assert_eq!(settings.origin("keys.maximise"), &Origin::Default);
        // They come before those of an action that nobody touched: the quick settings and the apps.
        let does = |text: &str| {
            let key: keys::Shortcut = text.parse().unwrap();
            settings.keys.bindings().find(|(shortcut, _)| *shortcut == key).map(|(_, bound)| bound)
        };
        assert_eq!(does("Super+s"), Some(keys::Bound::To(Action::Close)));
        assert_eq!((does("Super+h"), does("Alt+F4"), does("Super+y")), (None, None, None));
        let Some(keys::Bound::Command(command)) = does("Super+a") else { panic!("Super+a runs nothing") };
        assert_eq!(command.words(), ["foot", "-e", "nano x"]);
        assert_eq!(settings.keys.commands[0].name.as_deref(), Some("No. 0"));
    }

    #[test]
    fn what_the_distribution_has_set_counts_below_what_the_user_has() {
        let system = parse(
            "[org/gnome/desktop/wm/preferences]\nbutton-layout=':minimize,close'\n[org/gnome/desktop/interface]\nclock-show-date=false\nlocate-pointer=true",
        );
        let from = FromGnome::read("[org/gnome/desktop/interface]\nclock-show-date=true", &system);
        assert_eq!(from, FromGnome { values: vec![("windows.buttons".into(), "minimise-close".into())], left: vec![] });
    }

    #[test]
    fn gnomes_own_shortcuts_are_the_ones_here_but_for_those_that_differ_on_purpose() {
        let lines = include_str!("../tests/gnome/defaults.txt").lines().filter_map(|line| {
            let mut parts = line.splitn(3, ' ');
            Some((format!("{} {}", parts.next()?, parts.next()?), variant(parts.next()?)))
        });
        let from = FromGnome::read("", &lines.collect());
        // Super and a number is a workspace, windows move among tiles with the arrows, and no page key is there twice.
        let differs = |key: &&str| ["to-display-", "workspace-", "to-workspace-"].iter().any(|of| key.starts_with(of));
        let keys: Vec<_> = from.values.iter().filter_map(|(key, _)| key.strip_prefix("keys.")).collect();
        let others: Vec<_> = keys.iter().copied().filter(|key| !differs(key)).collect();
        assert_eq!(keys.len() - others.len(), 26, "{keys:?}");
        // GNOME has only the Print shortcuts. Dwerg also has Super+Ctrl+3, 4 and 5.
        // GNOME adds Ctrl alternatives to the volume and media keys.
        let wanted = concat!(
            "screenshot screenshot-window screenshot-screen ",
            "volume-up volume-down volume-up-precise volume-down-precise media-play media-next media-previous",
        );
        assert_eq!(others.join(" "), wanted);
    }

    #[test]
    fn every_name_is_one_of_gnomes() {
        let names: BTreeSet<_> = include_str!("../tests/gnome/defaults.txt")
            .lines()
            .filter_map(|line| line.rsplit_once(' ').map(|_| line.splitn(3, ' ').take(2).collect::<Vec<_>>().join(" ")))
            .collect();
        for name in records().iter().flat_map(|record| record.about.more.gnome) {
            assert!(names.contains(*name), "{name}");
        }
        for name in crate::gtk::names() {
            assert!(names.contains(&name), "{name}");
        }
    }

    #[test]
    fn without_the_extensions_their_keys_are_the_users_own() {
        let from = imported("[org/gnome/mutter]\nedge-tiling=false\n");
        assert_eq!(from, FromGnome { values: vec![], left: vec!["org.gnome.mutter edge-tiling".into()] });
    }

    #[test]
    fn an_import_leaves_what_the_file_says() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, "[appearance]\nstyle = \"light\" # mine\n").unwrap();
        let from = imported("[org/gnome/desktop/interface]\ncolor-scheme='prefer-dark'\nclock-show-date=false\n");
        assert_eq!(from.news(&file), [("clock.date", &Value::Boolean(false))]);
        assert_eq!(from.write(&file).unwrap(), ["clock.date"]);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("style = \"light\" # mine") && text.contains("date = false"), "{text}");
        assert!(from.news(&file).is_empty() && from.write(&file).unwrap().is_empty());
    }

    #[test]
    fn an_import_writes_all_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, "# mine\n").unwrap();
        let values = vec![("clock.date".into(), false.into()), ("clock.seconds".into(), "no such value".into())];
        FromGnome { values, left: vec![] }.write(&file).unwrap_err();
        assert_eq!(fs::read_to_string(&file).unwrap(), "# mine\n");
    }

    #[test]
    fn values_are_read_as_glib_writes_them() {
        for (text, value) in [
            ("uint32 5", Some(5.into())),
            ("-0.525", Some((-0.525).into())),
            ("@as []", Some(Value::Array(vec![]))),
            ("@a(ss) []", Some(Value::Array(vec![]))),
            ("[('xkb', 'es')]", Some(vec![Value::from(vec!["xkb", "es"])].into())),
            ("\"it's\"", Some("it's".into())),
            (r"'a\'\\\n\u00f1'", Some("a'\\\nñ".into())),
            ("objectpath '/a'", Some("/a".into())),
            ("int64 0x10", Some(16.into())),
            ("{'a': <1>}", None),
            ("[1, 2", None),
            ("'open", None),
            ("1 2", None),
            ("", None),
        ] {
            assert_eq!(variant(text), value, "{text}");
        }
        assert_eq!(variant(&"[".repeat(100_000)), None);
        assert_eq!([address("file:///a%2"), address("file:///%ff"), address("http://a/b")], [None, None, None]);
    }
}
