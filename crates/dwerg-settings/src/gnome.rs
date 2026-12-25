//! Takes over what the user has set in GNOME, from the text that `dconf dump /` prints.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io,
    iter::Peekable,
    path::Path,
    process::{Command, Stdio},
    str::Chars,
};

use toml::Value;

use crate::{
    Kind, NotWritten, check, edit,
    record::{self, records},
    write,
};

/// Where a session has settings that Dwerg could have as well.
const PLACES: [&str; 4] = ["org.gnome.desktop.", "org.gnome.mutter", "org.gnome.settings-daemon.", "org.gnome.shell "];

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
    /// Reads the text that `dconf dump /` prints.
    pub fn read(dump: &str) -> Self {
        let mut said = parse(dump);
        for (extension, names) in WRITTEN_BY_EXTENSIONS {
            if is_on(&said, extension) {
                names.iter().for_each(|name| drop(said.remove(*name)));
            }
        }
        let mut carried = BTreeSet::new();
        let mut values = Vec::new();
        for record in records() {
            let more = &record.about.more;
            let own: Vec<_> = more.gnome.iter().map(|name| said.get(*name).and_then(Option::as_ref)).collect();
            if own.iter().all(Option::is_none) {
                continue;
            }
            let value = match more.import {
                Some(import) => import(&own),
                None => own[0].and_then(|value| plain(&record.form.kind, value)),
            };
            let path = record::path(&record.key).unwrap_or_default();
            let Some(value) = value.filter(|value| check::one(&path, value).is_ok()) else { continue };
            carried.extend(more.gnome.iter().copied());
            if record.default.as_ref() != Some(&value) {
                values.push((record.key.clone(), value));
            }
        }
        let is_left =
            |name: &&String| PLACES.iter().any(|place| name.starts_with(place)) && !carried.contains(&***name);
        let left = said.keys().filter(is_left).cloned().collect();
        Self { values, left }
    }

    /// Asks `dconf` for what the user of this session has set.
    pub fn of_session() -> io::Result<Self> {
        Ok(Self::read(&dump("dconf".as_ref(), "/")?))
    }

    /// Writes into the user's file what that says nothing of yet, and returns those keys.
    pub fn write(&self, file: &Path) -> Result<Vec<&str>, NotWritten> {
        let mut written = Vec::new();
        for (key, value) in &self.values {
            let mut is_new = false;
            write(file, key, |said| {
                is_new = said.is_none();
                said.or_else(|| Some(value.clone()))
            })?;
            written.extend(is_new.then_some(&**key));
        }
        Ok(written)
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

/// What `dconf` has under a folder, as text.
pub(crate) fn dump(dconf: &OsStr, folder: &str) -> io::Result<String> {
    let ran = Command::new(dconf).args(["dump", folder]).stdin(Stdio::null()).output()?;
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
    has("org.gnome.shell enabled-extensions") && !has("org.gnome.shell disabled-extensions")
}

/// A value that both have in the same way. GNOME has files as addresses, and apps with the ending of their file.
fn plain(kind: &Kind, value: &Value) -> Option<Value> {
    match (kind, value) {
        (Kind::File, Value::String(text)) => address(text).map(Value::from),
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
pub(crate) fn parse(dump: &str) -> BTreeMap<String, Option<Value>> {
    let mut said = BTreeMap::new();
    let mut schema = String::new();
    for line in dump.lines() {
        if let Some(folder) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            schema = folder.trim_matches('/').replace('/', ".");
        } else if let Some((key, value)) = line.split_once('=') {
            said.insert(format!("{schema} {key}"), variant(value));
        }
    }
    said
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
                _ if word.starts_with('@') => one(chars, depth + 1),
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
pub(crate) mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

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

[org/gnome/shell]
enabled-extensions=['tiling-assistant@leleat-on-github', 'even-scroll@mbp14-linux']
favorite-apps=['org.gnome.Nautilus.desktop', 'com.mitchellh.ghostty.desktop']

[org/gnome/shell/extensions/x]
y={'a': <1>}
"#;

    #[test]
    fn what_was_set_in_gnome_is_a_settings_file() {
        let from = FromGnome::read(DUMP);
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
            "workspaces.count = 3",
            "workspaces.names = [\"web\", \"it's\", \"dev\"]",
            "night-light.when = \"21:30-06:00\"",
            "night-light.temperature = 3200",
            "power.suspend-plugged = 0",
        ];
        let sorted = |mut lines: Vec<String>| {
            lines.sort();
            lines
        };
        assert_eq!(sorted(values), sorted(wanted.map(Into::into).into()));
        // What the two extensions wrote is neither there nor among these.
        let left = [
            "org.gnome.desktop.background color-shading-type",
            "org.gnome.desktop.input-sources sources",
            "org.gnome.settings-daemon.plugins.power power-button-action",
            "org.gnome.shell enabled-extensions",
        ];
        assert_eq!(from.left, left);
        let (settings, mistakes) =
            crate::Settings::from_layers([(crate::Origin::User, from.to_string())], &crate::Settings::default());
        assert_eq!(mistakes, []);
        assert!(from.values.iter().all(|(key, value)| settings.value(key).as_ref() == Some(value)));
    }

    #[test]
    fn without_the_extensions_their_keys_are_the_users_own() {
        let from = FromGnome::read("[org/gnome/mutter]\nedge-tiling=false\n");
        assert_eq!(from, FromGnome { values: vec![], left: vec!["org.gnome.mutter edge-tiling".into()] });
    }

    #[test]
    fn an_import_leaves_what_the_file_says() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, "[appearance]\nstyle = \"light\" # mine\n").unwrap();
        let from =
            FromGnome::read("[org/gnome/desktop/interface]\ncolor-scheme='prefer-dark'\nclock-show-date=false\n");
        assert_eq!(from.write(&file).unwrap(), ["clock.date"]);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("style = \"light\" # mine") && text.contains("date = false"), "{text}");
        assert_eq!(from.write(&file).unwrap(), [""; 0]);
    }

    #[test]
    fn values_are_read_as_glib_writes_them() {
        for (text, value) in [
            ("uint32 5", Some(5.into())),
            ("-0.525", Some((-0.525).into())),
            ("@as []", Some(Value::Array(vec![]))),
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

    /// A `dconf` that keeps its keys as files in `store`, and a line for each of its runs in `log`.
    pub(crate) fn scripted(dir: &Path) -> std::path::PathBuf {
        let program = dir.join("dconf");
        let script = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/log"
mkdir -p "$here/store/org/gnome/desktop"
case $1 in
dump)
    cd "$here/store$2"
    find . -type f | sort | while read -r file; do
        folder=${file%/*}
        printf '[%s]\n%s=%s\n\n' "${folder#./}" "${file##*/}" "$(cat "$file")"
    done ;;
load)
    cd "$here/store$2"
    while IFS= read -r line; do
        case $line in
        "["*) folder=${line#?}; folder=${folder%?}; mkdir -p "$folder" ;;
        *=*) printf '%s' "${line#*=}" > "$folder/${line%%=*}" ;;
        esac
    done ;;
reset) rm "$here/store$2" ;;
*) exit 1 ;;
esac
"#;
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program
    }
}
