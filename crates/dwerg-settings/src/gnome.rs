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
    Kind, NotWritten, Origin, check, edit, read_settings,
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
            let is_told = |name: &&str| !(*name == PICTURE_OPTIONS && fits_otherwise(said.get(*name)));
            carried.extend(more.gnome.iter().copied().filter(is_told));
            if record.default.as_ref() != Some(&value) {
                values.push((record.key.clone(), value));
            }
        }
        let is_left =
            |name: &&String| PLACES.iter().any(|place| name.starts_with(place)) && !carried.contains(&***name);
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

const PICTURE_OPTIONS: &str = "org.gnome.desktop.background picture-options";

/// Whether the picture has another place on the display than here, where it fills it.
fn fits_otherwise(options: Option<&Option<Value>>) -> bool {
    let options = options.and_then(Option::as_ref).and_then(Value::as_str);
    options.is_some_and(|options| !["none", "zoom"].contains(&options))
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
            ("[org/gnome/desktop/interface]\naccent-color='wallpaper'".into(), "", "accent-color"),
            ("[org/gnome/desktop/interface]\naccent-color='teal'".into(), "appearance.accent = \"teal\"", ""),
            (format!("{background}\npicture-uri='file:///a.xml'"), "", "picture-uri"),
            (
                format!("{background}\npicture-uri='file:///a.JPG'\npicture-options='stretched'"),
                "appearance.wallpaper = \"/a.JPG\"",
                "picture-options",
            ),
            (
                format!(
                    "{background}\npicture-uri='file:///a.png'\npicture-uri-dark='file:///b.png'\npicture-options='none'\nprimary-color='#123456'"
                ),
                "appearance.wallpaper = \"#123456\"",
                "picture-uri-dark",
            ),
            (
                format!("{background}\npicture-options='none'\nprimary-color='#12ff34ff56ff'"),
                "appearance.wallpaper = \"#123456\"",
                "",
            ),
            (
                format!("{background}\npicture-options='none'\nprimary-color='#fff'"),
                "",
                "picture-options primary-color",
            ),
            (format!("{background}\npicture-options='none'"), "appearance.wallpaper = \"#023c88\"", ""),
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

    #[test]
    fn what_the_distribution_has_set_counts_below_what_the_user_has() {
        let system = parse(
            "[org/gnome/desktop/wm/preferences]\nbutton-layout=':minimize,close'\n[org/gnome/desktop/interface]\nclock-show-date=false\nlocate-pointer=true",
        );
        let from = FromGnome::read("[org/gnome/desktop/interface]\nclock-show-date=true", &system);
        assert_eq!(from, FromGnome { values: vec![("windows.buttons".into(), "minimise-close".into())], left: vec![] });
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
}
