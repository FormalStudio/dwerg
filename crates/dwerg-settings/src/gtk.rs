//! Lends the keys of GNOME that GTK's apps read to a session of Dwerg's, and gives them back.
//!
//! The keys are those of the user's GNOME too, which has to be as it was after every session. So what a key had is on the
//! disk before anything is written into it, and whoever comes last gives it back: the bridge itself when a line leaves
//! the user's file, [`give_back`] at the end of the session or at the next login into another desktop.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::{Deserialize, Serialize};
use toml::Value;

use crate::{Accent, Antialiasing, Either, Hinting, Hours, Origin, Scheme, Settings, gnome};

/// All of the keys are under it.
const FOLDER: &str = "/org/gnome/desktop/";

/// A key of GNOME's, the settings it is made from, and its value. That is nothing where GNOME has none that fits.
type Key = (&'static str, &'static [&'static str], fn(&Settings, &Themes) -> Option<Value>);

const KEYS: [Key; 20] = [
    ("interface/color-scheme", &["appearance.style"], |of, _| {
        Some(if is_dark(of) { "prefer-dark" } else { "default" }.into())
    }),
    ("interface/gtk-theme", &["appearance.gtk3-theme", "appearance.style"], |of, themes| {
        themes.gtk3(&of.appearance.gtk3_theme, is_dark(of)).map(Value::from)
    }),
    ("interface/accent-color", &["appearance.accent"], |of, _| match of.appearance.accent {
        Either::This(Accent::Wallpaper | Accent::Theme) | Either::That(_) => None,
        Either::This(accent) => Value::try_from(accent).ok(),
    }),
    ("interface/icon-theme", &["appearance.icons"], |of, themes| themes.named("icons", &of.appearance.icons)),
    ("interface/cursor-theme", &["appearance.cursor"], |of, themes| {
        themes.named("icons", of.appearance.cursor.as_deref()?)
    }),
    ("interface/cursor-size", &["appearance.cursor-size"], |of, _| Some(of.appearance.cursor_size.into())),
    ("interface/font-name", &["fonts.interface"], |of, _| Some((&*of.fonts.interface).into())),
    ("interface/document-font-name", &["fonts.document"], |of, _| Some((&*of.fonts.document).into())),
    ("interface/monospace-font-name", &["fonts.monospace"], |of, _| Some((&*of.fonts.monospace).into())),
    ("interface/text-scaling-factor", &["fonts.scale"], |of, _| Some(of.fonts.scale.into())),
    ("interface/font-hinting", &["fonts.hinting"], |of, _| {
        Some(
            match of.fonts.hinting {
                Hinting::None => "none",
                Hinting::Slight => "slight",
                Hinting::Medium => "medium",
                Hinting::Full => "full",
            }
            .into(),
        )
    }),
    ("interface/font-antialiasing", &["fonts.antialiasing"], |of, _| {
        Some(
            match of.fonts.antialiasing {
                Antialiasing::None => "none",
                Antialiasing::Greyscale => "grayscale",
                Antialiasing::Subpixel => "rgba",
            }
            .into(),
        )
    }),
    // Without this GTK 4 takes no notice of the two before it.
    ("interface/font-rendering", &["fonts.hinting", "fonts.antialiasing"], |_, _| Some("manual".into())),
    ("interface/enable-animations", &["motion.reduced"], |of, _| Some((!of.motion.reduced).into())),
    ("interface/clock-format", &["clock.format"], |of, _| {
        of.clock.format.map(|hours| if hours == Hours::Day { "24h" } else { "12h" }.into())
    }),
    ("wm/preferences/button-layout", &["windows.buttons", "windows.buttons-side"], |of, _| {
        Some(of.windows.layout().into())
    }),
    ("interface/gtk-enable-primary-paste", &["mouse.middle-click-paste"], |of, _| {
        Some(of.mouse.middle_click_paste.into())
    }),
    ("peripherals/mouse/double-click", &["mouse.double-click"], |of, _| Some(of.mouse.double_click.into())),
    ("sound/theme-name", &["appearance.sounds"], |of, themes| themes.named("sounds", &of.appearance.sounds)),
    ("sound/event-sounds", &["appearance.event-sounds"], |of, _| Some(of.appearance.event_sounds.into())),
];

/// GNOME's names of the keys, as the records have them.
#[cfg(test)]
pub(crate) fn names() -> impl Iterator<Item = String> {
    KEYS.iter()
        .filter_map(|(name, ..)| name.rsplit_once('/'))
        .map(|(folder, key)| format!("org.gnome.desktop.{} {key}", folder.replace('/', ".")))
}

fn is_dark(settings: &Settings) -> bool {
    settings.appearance.style == Scheme::Dark
}

/// Where themes are installed.
struct Themes(Vec<PathBuf>);

impl Themes {
    fn of(variable: &impl Fn(&str) -> Option<OsString>) -> Self {
        let home = variable("HOME").map(PathBuf::from);
        let own = variable("XDG_DATA_HOME").map(PathBuf::from).or_else(|| Some(home.as_ref()?.join(".local/share")));
        let all = variable("XDG_DATA_DIRS").filter(|folders| !folders.is_empty());
        let all = all.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        Self(own.into_iter().chain(std::env::split_paths(&all)).chain(home).collect())
    }

    /// Whether there is one: GTK does without icons where the name is none. In the user's home the folders are hidden.
    fn has(&self, kind: &str, name: &str) -> bool {
        let there =
            |folder: &PathBuf| [kind, &format!(".{kind}")].iter().any(|kind| folder.join(kind).join(name).is_dir());
        !name.is_empty() && self.0.iter().any(there)
    }

    fn named(&self, kind: &str, name: &str) -> Option<Value> {
        self.has(kind, name).then(|| name.into())
    }

    /// The theme of GTK 3 in a style. Not every one has a dark one beside it.
    fn gtk3(&self, name: &str, dark: bool) -> Option<String> {
        // These are in GTK itself.
        const BUILT_IN: [[&str; 2]; 2] = [["Adwaita", "Adwaita-dark"], ["HighContrast", "HighContrastInverse"]];
        if let Some(both) = BUILT_IN.iter().find(|both| both.contains(&name)) {
            return Some(if dark { both[1] } else { name }.into());
        }
        let is_itself = !dark || name.to_lowercase().ends_with("-dark");
        let others = ["-dark", "-Dark"].iter().filter(|_| !is_itself).map(|end| format!("{name}{end}"));
        others.chain([name.to_owned()]).find(|name| self.has("themes", name))
    }
}

/// What the user or a plugin says, by GNOME's keys. A default is not passed on, so that what is set in GNOME stays there
/// until it is set here as well.
fn said(settings: &Settings, themes: &Themes) -> BTreeMap<String, Value> {
    let is_said = |keys: &[&str]| keys.iter().any(|key| *settings.origin(key) != Origin::Default);
    let all = KEYS.iter().filter(|(_, keys, _)| is_said(keys));
    all.filter_map(|(name, _, value)| Some(((*name).to_owned(), value(settings, themes)?))).collect()
}

/// A key while Dwerg has it, each value as GLib writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Lent {
    /// What the user had there. Nothing is a key that was not set.
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<String>,
    /// What Dwerg has written. There are two while one takes the place of the other, since a crash can leave either.
    wrote: Vec<String>,
}

type Ledger = BTreeMap<String, Lent>;

/// Where all of this is.
struct Places {
    dconf: PathBuf,
    /// What is lent. There is no such file while nothing is.
    ledger: PathBuf,
    /// Locked by each session for as long as it lives.
    session: PathBuf,
}

impl Places {
    fn of(variable: &impl Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let missing = |what: &str| io::Error::new(ErrorKind::NotFound, what);
        let kept = crate::kept_file(variable).ok_or_else(|| missing("neither XDG_STATE_HOME nor HOME is set"))?;
        let session = variable("XDG_RUNTIME_DIR").ok_or_else(|| missing("XDG_RUNTIME_DIR is not set"))?;
        let programs = variable("PATH").unwrap_or_default();
        let dconf = std::env::split_paths(&programs).map(|folder| folder.join("dconf")).find(|dconf| dconf.is_file());
        Ok(Self {
            dconf: dconf.unwrap_or_else(|| "dconf".into()),
            ledger: kept.with_file_name("gnome-before.toml"),
            session: Path::new(&session).join("dwerg-gnome.lock"),
        })
    }

    fn session(&self) -> io::Result<File> {
        File::options().create(true).truncate(false).write(true).open(&self.session)
    }

    /// Only one at a time looks at the keys and changes them.
    fn lock(&self) -> io::Result<File> {
        let folder = self.folder();
        fs::create_dir_all(folder)?;
        let folder = File::open(folder)?;
        folder.lock()?;
        Ok(folder)
    }

    fn folder(&self) -> &Path {
        self.ledger.parent().unwrap_or(Path::new("/"))
    }

    fn read(&self) -> io::Result<Ledger> {
        match fs::read_to_string(&self.ledger) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Ledger::new()),
            text => toml::from_str(&text?)
                .map_err(|error| io::Error::other(format!("{}: {}", self.ledger.display(), error.message()))),
        }
    }

    /// It is on the disk when this returns.
    fn write(&self, ledger: &Ledger) -> io::Result<()> {
        if ledger.is_empty() {
            match fs::remove_file(&self.ledger) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        } else {
            let mut new = tempfile::NamedTempFile::new_in(self.folder())?;
            let text = toml::to_string(ledger).map_err(io::Error::other)?;
            write!(
                new,
                "# What GNOME had before Dwerg wrote there. It goes back at the end of the session.\n\n{text}"
            )?;
            new.as_file().sync_all()?;
            new.persist(&self.ledger)?;
        }
        File::open(self.folder())?.sync_all()
    }

    fn run(&self, arguments: &[&str], sent: &str) -> io::Result<String> {
        let mut dconf = Command::new(&self.dconf);
        dconf.args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut run = dconf.spawn()?;
        let sent = run.stdin.take().map_or(Ok(()), |mut to| to.write_all(sent.as_bytes()));
        let ran = run.wait_with_output()?;
        if !ran.status.success() {
            let why = String::from_utf8_lossy(&ran.stderr);
            return Err(io::Error::other(format!("dconf {}: {}, {}", arguments.join(" "), ran.status, why.trim())));
        }
        sent?;
        String::from_utf8(ran.stdout).map_err(io::Error::other)
    }

    /// What the keys have now, as GLib writes it. What the system has set for everybody is there as well.
    fn now(&self) -> io::Result<BTreeMap<String, String>> {
        let dump = self.run(&["dump", FOLDER], "")?;
        Ok(gnome::lines(&dump).map(|(folder, key, value)| (format!("{folder}/{key}"), value.to_owned())).collect())
    }

    /// The keys that the user may not change. One of them in a write, and `dconf` writes nothing at all.
    fn locked(&self) -> io::Result<BTreeSet<String>> {
        let locked = self.run(&["list-locks", FOLDER], "")?;
        Ok(locked.lines().filter_map(|key| key.strip_prefix(FOLDER)).map(ToOwned::to_owned).collect())
    }

    /// What the user has set, where a key has this. What the system has set is not the user's.
    fn own(&self, name: &str, now: Option<&String>) -> io::Result<Option<String>> {
        let Some(now) = now else { return Ok(None) };
        let usual = self.run(&["read", "-d", &format!("{FOLDER}{name}")], "")?;
        Ok((usual.trim() != now).then(|| now.clone()))
    }

    /// Writes all of them in one step, and then takes away those that had nothing.
    fn put(&self, values: &BTreeMap<String, Option<String>>) -> io::Result<()> {
        let mut text = String::new();
        for (name, value) in values {
            if let (Some((folder, key)), Some(value)) = (name.rsplit_once('/'), value) {
                text += &format!("[{folder}]\n{key}={value}\n");
            }
        }
        if !text.is_empty() {
            self.run(&["load", FOLDER], &text)?;
        }
        for (name, _) in values.iter().filter(|(_, value)| value.is_none()) {
            self.run(&["reset", &format!("{FOLDER}{name}")], "")?;
        }
        Ok(())
    }
}

impl Lent {
    /// Whether a key still has what Dwerg wrote. Whoever has changed it since has the last word.
    fn holds(&self, now: Option<&String>) -> bool {
        now.is_some_and(|now| self.wrote.iter().any(|wrote| same(wrote, now)))
    }
}

/// Whether two texts of GLib's are one value: `1.1` is `1.1000000000000001`.
fn same(a: &str, b: &str) -> bool {
    a == b || gnome::variant(a).is_some_and(|a| Some(a) == gnome::variant(b))
}

/// A session of Dwerg's that lends GNOME's keys.
pub struct Bridge {
    places: Places,
    themes: Themes,
    /// What was said last. Nothing at the start of the shell, which can be another one in the same session.
    said: Option<BTreeMap<String, Value>>,
    /// The keys that the user may not change, once that was told.
    locked: BTreeSet<String>,
    /// As long as somebody has this lock, nobody gives anything back.
    _session: File,
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge").field("said", &self.said).finish_non_exhaustive()
    }
}

impl Bridge {
    /// Begins to lend, or does nothing outside of a session of Dwerg's: a test or a window in another desktop leaves the
    /// user's GNOME alone. `variable` is the environment.
    pub fn start(variable: impl Fn(&str) -> Option<OsString>) -> io::Result<Option<Self>> {
        let desktops = variable("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let is_ours = desktops.to_string_lossy().split(':').any(|name| name == "Dwerg");
        if !is_ours || variable("DBUS_SESSION_BUS_ADDRESS").is_none() || variable("XDG_RUNTIME_DIR").is_none() {
            return Ok(None);
        }
        let places = Places::of(&variable)?;
        let session = places.session()?;
        session.lock_shared()?;
        let themes = Themes::of(&variable);
        Ok(Some(Self { places, themes, said: None, locked: BTreeSet::new(), _session: session }))
    }

    /// Writes what the settings say into the keys that GTK's apps read, and gives back those of which they say nothing any
    /// more. A key that somebody else has changed since stays as it is until its setting changes too.
    ///
    /// It starts `dconf` and waits for it, so it is not for a thread that draws.
    pub fn tell(&mut self, settings: &Settings) -> io::Result<()> {
        let wanted = said(settings, &self.themes);
        if self.said.as_ref() == Some(&wanted) {
            return Ok(());
        }
        let _lock = self.places.lock()?;
        let mut ledger = self.places.read()?;
        if ledger.is_empty() && wanted.is_empty() {
            self.said = Some(wanted);
            return Ok(());
        }
        let there = self.places.now()?;
        let locked = self.places.locked()?;
        for name in wanted.keys().filter(|name| locked.contains(*name) && !self.locked.contains(*name)) {
            tracing::warn!("the system has a lock on org/gnome/desktop/{name}, so GTK's apps do not follow that");
        }
        let changed = |name: &&String| {
            self.said.as_ref().is_none_or(|said| said.get(*name) != wanted.get(*name)) && !locked.contains(*name)
        };
        let names: BTreeSet<_> = ledger.keys().chain(wanted.keys()).filter(changed).cloned().collect();
        let mut writes = BTreeMap::new();
        for name in names {
            let now = there.get(&name);
            let lent = ledger.remove(&name).filter(|lent| lent.holds(now));
            let new = wanted.get(&name).map(variant);
            let is_there = now.zip(new.as_ref()).is_some_and(|(now, new)| same(now, new));
            match (lent, new) {
                (Some(mut lent), Some(new)) => {
                    if is_there {
                        lent.wrote = vec![new];
                    } else {
                        lent.wrote.push(new.clone());
                        writes.insert(name.clone(), Some(new));
                    }
                    ledger.insert(name, lent);
                }
                (Some(lent), None) => {
                    writes.insert(name.clone(), lent.before.clone());
                    ledger.insert(name, lent);
                }
                (None, Some(new)) if !is_there => {
                    let before = self.places.own(&name, now)?;
                    ledger.insert(name.clone(), Lent { before, wrote: vec![new.clone()] });
                    writes.insert(name, Some(new));
                }
                (None, _) => {}
            }
        }
        self.places.write(&ledger)?;
        self.places.put(&writes)?;
        ledger.retain(|name, lent| {
            if let Some(value) = writes.get(name).and_then(Option::as_ref).filter(|_| wanted.contains_key(name)) {
                lent.wrote = vec![value.clone()];
            }
            wanted.contains_key(name) || locked.contains(name)
        });
        self.places.write(&ledger)?;
        self.locked = locked;
        self.said = Some(wanted);
        Ok(())
    }
}

/// Gives back all that is lent, where a key still has what Dwerg wrote, and returns how many keys that were. Nothing is
/// done while a session of Dwerg's lives. `variable` is the environment.
pub fn give_back(variable: impl Fn(&str) -> Option<OsString>) -> io::Result<usize> {
    let places = Places::of(&variable)?;
    if !places.ledger.exists() {
        return Ok(0);
    }
    let session = places.session()?;
    match session.try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(0),
        done => done.map_err(io::Error::from)?,
    }
    let _lock = places.lock()?;
    let mut ledger = places.read()?;
    let (there, locked) = (places.now()?, places.locked()?);
    let kept: Ledger = ledger.extract_if(.., |name, _| locked.contains(name)).collect();
    let ours = ledger.into_iter().filter(|(name, lent)| lent.holds(there.get(name)));
    let writes: BTreeMap<_, _> = ours.map(|(name, lent)| (name, lent.before)).collect();
    places.put(&writes)?;
    places.write(&kept)?;
    Ok(writes.len())
}

/// A value as GLib reads it.
fn variant(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let escape = |c: char| match c {
                '\'' | '\\' => format!("\\{c}"),
                c if c.is_control() => format!("\\u{:04x}", u32::from(c)),
                c => c.into(),
            };
            format!("'{}'", text.chars().map(escape).collect::<String>())
        }
        value => value.to_string(),
    }
}
