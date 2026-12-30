//! Lends the keys of GNOME that GTK's apps read to a session of Dwerg's, and gives them back.
//!
//! The keys are those of the user's GNOME too, which has to be as it was after every session. So what a key had is on the
//! disk before anything is written into it, and whoever comes last gives it back: the bridge itself when a line leaves
//! the user's file, [`give_back`] at the end of the session or at the next login into another desktop.

mod palette;

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use toml::Value;

use crate::{Accent, Antialiasing, Either, Hinting, Hours, Origin, Scheme, Settings, gnome};

/// All of the keys are under it.
const FOLDER: &str = "/org/gnome/desktop/";

/// How long one run of `dconf` can take.
const LONGEST: Duration = Duration::from_secs(5);
/// How long a session's lock can outlive it: a program that it was just starting has all of its files until it runs.
const FORKS: Duration = Duration::from_secs(1);

/// A key of GNOME's, the settings it is made from, and its value. That is nothing where GNOME has none that fits.
type Key = (&'static str, &'static [&'static str], fn(&Settings, &Themes) -> Option<Value>);

const KEYS: [Key; 21] = [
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
    ("interface/text-scaling-factor", &["fonts.scale", "accessibility.large-text"], |of, _| {
        Some((of.fonts.scale * of.accessibility.text()).into())
    }),
    ("a11y/interface/high-contrast", &["accessibility.high-contrast"], |of, _| {
        Some(of.accessibility.high_contrast.into())
    }),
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

    /// The folders with themes of a kind. In the user's home they are hidden.
    fn folders(&self, kind: &str) -> impl Iterator<Item = PathBuf> {
        self.0.iter().flat_map(move |folder| [folder.join(kind), folder.join(format!(".{kind}"))])
    }

    /// Whether there is one: GTK does without icons where the name is none.
    fn has(&self, kind: &str, name: &str) -> bool {
        !name.is_empty() && self.folders(kind).any(|folder| folder.join(name).is_dir())
    }

    fn named(&self, kind: &str, name: &str) -> Option<Value> {
        self.has(kind, name).then(|| name.into())
    }

    /// The theme of GTK 3 in a style. Not every one has a dark one beside it.
    fn gtk3(&self, name: &str, dark: bool) -> Option<String> {
        // GTK has these itself, but for `Adwaita-dark`: that is in `gnome-themes-extra`, and GTK is light without it, in GNOME
        // as well.
        const BUILT_IN: [[&str; 2]; 2] = [["Adwaita", "Adwaita-dark"], ["HighContrast", "HighContrastInverse"]];
        if let Some(both) = BUILT_IN.iter().find(|both| both.contains(&name)) {
            return Some(if dark { both[1] } else { name }.into());
        }
        let is_itself = !dark || name.to_lowercase().ends_with("-dark");
        let others = ["-dark", "-Dark"].iter().filter(|_| !is_itself).map(|end| format!("{name}{end}"));
        others.chain([name.to_owned()]).find(|name| self.has("themes", name))
    }
}

/// Where themes of a kind, `icons` for one, can be installed. What is in an earlier one goes before the same in a later one.
pub fn theme_folders(kind: &str) -> Vec<PathBuf> {
    Themes::of(&|name| std::env::var_os(name)).folders(kind).collect()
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

/// Runs `dconf`, for a time that has an end. Files and no pipes, since what it has started may outlive it.
pub(crate) fn run(dconf: &mut Command, sent: &str) -> io::Result<()> {
    let mut input = tempfile::tempfile()?;
    input.write_all(sent.as_bytes())?;
    input.rewind()?;
    let mut errors = tempfile::tempfile()?;
    let mut runs = dconf.stdin(input).stderr(errors.try_clone()?).spawn()?;
    let start = Instant::now();
    let ended = loop {
        if let Some(ended) = runs.try_wait()? {
            break ended;
        }
        if start.elapsed() > LONGEST {
            runs.kill()?;
            runs.wait()?;
            return Err(io::Error::new(ErrorKind::TimedOut, format!("no answer to {dconf:?}")));
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    if ended.success() {
        return Ok(());
    }
    let mut why = Vec::new();
    errors.rewind()?;
    errors.read_to_end(&mut why)?;
    Err(io::Error::other(format!("{dconf:?}: {ended}, {}", String::from_utf8_lossy(&why).trim())))
}

pub(crate) fn ask(dconf: &mut Command) -> io::Result<String> {
    let mut told = tempfile::tempfile()?;
    run(dconf.stdout(told.try_clone()?), "")?;
    let mut text = String::new();
    told.rewind()?;
    told.read_to_string(&mut text)?;
    Ok(text)
}

/// Where all of this is.
struct Places {
    dconf: PathBuf,
    themes: Option<PathBuf>,
    /// What is lent. There is no such file while nothing is.
    ledger: PathBuf,
    /// Locked by each session for as long as it lives.
    session: PathBuf,
    /// Where `dconf` keeps what the user has set.
    values: PathBuf,
}

impl Places {
    fn of(variable: &impl Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let missing = |what: &str| io::Error::new(ErrorKind::NotFound, what);
        let kept = crate::kept_file(variable).ok_or_else(|| missing("neither XDG_STATE_HOME nor HOME is set"))?;
        let session = variable("XDG_RUNTIME_DIR").ok_or_else(|| missing("XDG_RUNTIME_DIR is not set"))?;
        let config = variable("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
        let config = config.or_else(|| Some(PathBuf::from(variable("HOME")?).join(".config")));
        let programs = variable("PATH").unwrap_or_default();
        let dconf = std::env::split_paths(&programs).map(|folder| folder.join("dconf")).find(|dconf| dconf.is_file());
        Ok(Self {
            dconf: dconf.unwrap_or_else(|| "dconf".into()),
            themes: variable("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| Some(PathBuf::from(variable("HOME")?).join(".local/share")))
                .map(|path| path.join("themes")),
            ledger: kept.with_file_name("gnome-before.toml"),
            session: Path::new(&session).join("dwerg-gnome.lock"),
            values: config.unwrap_or_else(|| "/".into()).join("dconf"),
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

    /// Like [`Self::write`] after a key was given back, which has to be on the disk first: after a power cut in between
    /// nobody would know any more what the key had.
    fn write_after_giving_back(&self, ledger: &Ledger) -> io::Result<()> {
        let there = self.values.ancestors().find_map(|folder| File::open(folder).ok());
        there.map(rustix::fs::syncfs).transpose()?;
        self.write(ledger)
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

    /// Has `dconf` write. It prints nothing then, and has the lock as its output: should this process die, the next one
    /// waits until what is left of it has said to the service what it had to say.
    fn change(&self, arguments: &[&str], sent: &str, lock: &File) -> io::Result<()> {
        run(Command::new(&self.dconf).args(arguments).stdout(lock.try_clone()?), sent)
    }

    /// What the user has set, as GLib writes it, and nothing of what the system has for everybody. It is what is on the
    /// disk: what the service has not come to yet is not in it.
    fn now(&self) -> io::Result<BTreeMap<String, String>> {
        let profile = self.session.with_file_name("dwerg-gnome.profile");
        fs::write(&profile, "user-db:user\n")?;
        let dump = ask(Command::new(&self.dconf).args(["dump", FOLDER]).env("DCONF_PROFILE", profile))?;
        Ok(gnome::lines(&dump).map(|(folder, key, value)| (format!("{folder}/{key}"), value.to_owned())).collect())
    }

    /// The keys that the user may not change. One of them in a write, and `dconf` writes nothing at all.
    fn locked(&self) -> io::Result<BTreeSet<String>> {
        let locked = ask(Command::new(&self.dconf).args(["list-locks", FOLDER]))?;
        Ok(locked.lines().filter_map(|key| key.strip_prefix(FOLDER)).map(ToOwned::to_owned).collect())
    }

    /// Writes all of them in one step, and then takes away those that had nothing. What `dconf` does not take is returned,
    /// each with the reason: one bad value is no reason to leave the others.
    fn put(&self, values: &BTreeMap<String, Option<String>>, lock: &File) -> io::Result<BTreeMap<String, io::Error>> {
        let line = |(name, value): (&String, &Option<String>)| {
            let (folder, key) = name.rsplit_once('/')?;
            Some((name.clone(), format!("[{folder}]\n{key}={}\n", value.as_ref()?)))
        };
        let lines: Vec<_> = values.iter().filter_map(line).collect();
        let load = |text: &str| match self.change(&["load", FOLDER], text, lock) {
            // It does not answer to the others either.
            Err(error) if error.kind() == ErrorKind::TimedOut => Err(error),
            done => Ok(done.err()),
        };
        let mut bad = BTreeMap::new();
        if !lines.is_empty() && load(&lines.iter().map(|(_, text)| &**text).collect::<String>())?.is_some() {
            for (name, text) in lines {
                if let Some(error) = load(&text)? {
                    bad.insert(name, error);
                }
            }
        }
        for (name, _) in values.iter().filter(|(_, value)| value.is_none()) {
            self.change(&["reset", &format!("{FOLDER}{name}")], "", lock)?;
        }
        Ok(bad)
    }
}

/// What is told of the keys that `dconf` did not take.
fn told(bad: &BTreeMap<String, io::Error>) -> io::Result<()> {
    let Some(first) = bad.values().next() else { return Ok(()) };
    let names = bad.keys().map(|name| format!("{FOLDER}{name}")).collect::<Vec<_>>().join(", ");
    Err(io::Error::other(format!("{names} is not written: {first}")))
}

impl Lent {
    /// Whether a key has what Dwerg wrote, or still what it had before: that write may be on its way to the service, which
    /// outlives who sent it. Whoever has changed the key since has the last word.
    fn is_ours(&self, now: Option<&String>) -> bool {
        match now {
            Some(now) => self.wrote.iter().chain(&self.before).any(|one| same(one, now)),
            None => self.before.is_none(),
        }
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
    /// What was said last. Nothing after an error, and at the start of the shell, which can be another one in the same
    /// session.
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
        self.tell_themed(settings, None)
    }

    /// Apply a generated GTK 3 stylesheet and the NativeDesktop colors JSON for this session.
    pub fn tell_themed(&mut self, settings: &Settings, palette: Option<(&str, &str)>) -> io::Result<()> {
        let mut wanted = said(settings, &self.themes);
        if let Err(error) = self.native(palette.map(|(_, colors)| colors), is_dark(settings)) {
            tracing::warn!("could not publish NativeDesktop palette: {error}");
        }
        if let Some((rules, _)) = palette {
            match self.material(settings, rules) {
                Ok(name) => {
                    wanted.insert("interface/gtk-theme".into(), name.into());
                }
                Err(error) => tracing::warn!("could not publish GTK theme: {error}"),
            }
        }
        if self.said.as_ref() == Some(&wanted) {
            return Ok(());
        }
        // Who fails on the way knows no more what is there.
        let before = self.said.take();
        let lock = self.places.lock()?;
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
            before.as_ref().is_none_or(|said| said.get(*name) != wanted.get(*name)) && !locked.contains(*name)
        };
        let names: BTreeSet<_> = ledger.keys().chain(wanted.keys()).filter(changed).cloned().collect();
        let mut writes = BTreeMap::new();
        for name in names {
            let now = there.get(&name);
            let lent = ledger.remove(&name).filter(|lent| lent.is_ours(now));
            let new = wanted.get(&name).map(variant);
            let is_there = now.zip(new.as_ref()).is_some_and(|(now, new)| same(now, new));
            match (lent, new) {
                (Some(mut lent), Some(new)) => {
                    // After a crash another value can still be on its way there.
                    if !is_there || before.is_none() || lent.wrote.len() > 1 {
                        if !lent.wrote.contains(&new) {
                            lent.wrote.push(new.clone());
                        }
                        writes.insert(name.clone(), Some(new));
                    }
                    ledger.insert(name, lent);
                }
                (Some(lent), None) => {
                    writes.insert(name.clone(), lent.before.clone());
                    ledger.insert(name, lent);
                }
                (None, Some(new)) if !is_there => {
                    ledger.insert(name.clone(), Lent { before: now.cloned(), wrote: vec![new.clone()] });
                    writes.insert(name, Some(new));
                }
                (None, _) => {}
            }
        }
        self.places.write(&ledger)?;
        let bad = self.places.put(&writes, &lock)?;
        ledger.retain(|name, lent| {
            if bad.contains_key(name) {
                return true;
            }
            if let Some(value) = writes.get(name).and_then(Option::as_ref).filter(|_| wanted.contains_key(name)) {
                lent.wrote = vec![value.clone()];
            }
            wanted.contains_key(name) || locked.contains(name)
        });
        self.places.write_after_giving_back(&ledger)?;
        told(&bad)?;
        self.locked = locked;
        self.said = Some(wanted);
        Ok(())
    }
}

/// Gives back all that is lent, where nobody else has changed a key since, and returns how many keys that were. While a
/// session of Dwerg's lives it does and returns nothing, and what the keys had stays written down. `variable` is the
/// environment.
pub fn give_back(variable: impl Fn(&str) -> Option<OsString>) -> io::Result<Option<usize>> {
    let places = Places::of(&variable)?;
    if !places.ledger.exists() {
        return Ok(Some(0));
    }
    let session = places.session()?;
    let start = Instant::now();
    loop {
        match session.try_lock() {
            Err(TryLockError::WouldBlock) if start.elapsed() > FORKS => return Ok(None),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            done => break done.map_err(io::Error::from)?,
        }
    }
    let lock = places.lock()?;
    let mut ledger = places.read()?;
    let (there, locked) = (places.now()?, places.locked()?);
    let mut kept: Ledger = ledger.extract_if(.., |name, _| locked.contains(name)).collect();
    ledger.retain(|name, lent| lent.is_ours(there.get(name)));
    let writes: BTreeMap<_, _> = ledger.iter().map(|(name, lent)| (name.clone(), lent.before.clone())).collect();
    let bad = places.put(&writes, &lock)?;
    kept.extend(ledger.into_iter().filter(|(name, _)| bad.contains_key(name)));
    places.write_after_giving_back(&kept)?;
    told(&bad)?;
    Ok(Some(writes.len()))
}

/// Where it is written down what the keys had, for as long as any is lent. `variable` is the environment.
pub fn lent_file(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Places::of(&variable).ok().map(|places| places.ledger).filter(|ledger| ledger.exists())
}

/// A value as GLib reads it.
pub(crate) fn variant(value: &Value) -> String {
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
