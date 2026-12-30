//! The palette for Qt 5, Qt 6 and the apps of KDE, in the files that they read, and how the user gets those back.
//!
//! `kdeglobals`, `qt5ct.conf` and `qt6ct.conf` are the user's own. Dwerg puts its keys among theirs, and before that
//! writes down in the state folder what the file was. A file that nobody else has touched since is byte for byte as it was
//! afterwards. In one that somebody has, only the keys that still have Dwerg's value go back.
//!
//! Qt 6 and KDE's apps read `kdeglobals` again after the portal's signal for `org.kde.kdeglobals.General`, `ColorScheme`.
//! qt5ct and qt6ct watch the folder of their file. A Qt 5 app without qt5ct has the colours of its start.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long a session's lock can outlive it: a program that it was just starting has all of its files until it runs.
const FORKS: Duration = Duration::from_secs(1);

/// What text needs beside what is behind it, and what a line or a ring needs.
const TEXT: f64 = 4.5;
const LINE: f64 = 3.;

type Rgb = [u8; 3];

/// GNOME's own palette with an accent, in the names that [`crate::palette`] has.
pub fn gnome([r, g, b]: Rgb, dark: bool) -> impl Iterator<Item = (&'static str, String)> {
    let accent = format!("#{r:02x}{g:02x}{b:02x}");
    let colours =
        GNOME.iter().map(move |(name, light, of_dark)| (*name, if dark { *of_dark } else { *light }.to_owned()));
    colours.chain([("accent", accent.clone()), ("focus", accent)])
}

/// libadwaita's colours, light and dark, as `docs/design/shared/spec.md` has them.
const GNOME: [(&str, &str, &str); 16] = [
    ("window", "#fafafb", "#222226"),
    ("view", "#ffffff", "#1d1d20"),
    ("sidebar", "#ebebed", "#2e2e32"),
    ("window-card", "#ffffff", "#333337"),
    ("surface", "#fafafb", "#36363a"),
    ("card", "#ffffff", "#47474c"),
    ("border", "#e6e6eb", "#424247"),
    ("text", "#222226", "#ffffff"),
    ("text-second", "#626265", "#b8b8ba"),
    ("on-accent", "#ffffff", "#ffffff"),
    ("danger", "#e01b24", "#c01c28"),
    ("success", "#2ec27e", "#26a269"),
    ("warning", "#e5a50a", "#cd9309"),
    ("osd", "#2e2e33", "#2e2e33"),
    ("on-osd", "#ffffff", "#ffffff"),
    ("visited", "#9141ac", "#c061cb"),
];

fn mix(a: Rgb, b: Rgb, part: f64) -> Rgb {
    std::array::from_fn(|i| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * part).round() as u8)
}

/// How far two colours are apart, as WCAG counts it: from 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let light = |colour: Rgb| {
        let [r, g, b] = colour.map(|part| {
            let part = f64::from(part) / 255.;
            if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

/// The colour, or the nearest one on its way to black or white that can be seen on all of `on`.
fn seen(colour: Rgb, on: &[Rgb], least: f64) -> Rgb {
    let worst = |colour| on.iter().map(|behind| contrast(colour, *behind)).fold(f64::INFINITY, f64::min);
    let end = if worst([255; 3]) > worst([0; 3]) { [255; 3] } else { [0; 3] };
    let steps = (0..=50).map(|step| mix(colour, end, f64::from(step) / 50.));
    steps.into_iter().find(|colour| worst(*colour) >= least).unwrap_or(end)
}

/// A palette in one style, by the names that the shell has for its colours.
#[derive(Clone, Debug)]
pub struct Colours(BTreeMap<&'static str, Rgb>);

impl Colours {
    /// Takes `#rrggbb` and `#rrggbbaa`. A name that is missing, or no colour, is GNOME's, and one that Qt has no use for is
    /// left out. Qt draws no window that can be seen through, so such a colour is laid on the window's.
    pub fn new<N: AsRef<str>, V: AsRef<str>>(tokens: impl IntoIterator<Item = (N, V)>, dark: bool) -> Self {
        let read = |text: &str| {
            let digits = text.strip_prefix('#').filter(|digits| digits.is_ascii() && matches!(digits.len(), 6 | 8))?;
            let part = |at: usize| u8::from_str_radix(digits.get(at..at + 2).unwrap_or("ff"), 16).ok();
            Some(([part(0)?, part(2)?, part(4)?], part(6)?))
        };
        let given: Vec<_> = tokens
            .into_iter()
            .filter_map(|(name, value)| Some((name.as_ref().to_owned(), read(value.as_ref())?)))
            .collect();
        let accent = given.iter().rfind(|(name, _)| name == "accent").map_or([0x35, 0x84, 0xe4], |(_, (rgb, _))| *rgb);
        let mut all: BTreeMap<_, _> =
            gnome(accent, dark).filter_map(|(name, value)| Some((name, read(&value)?.0))).collect();
        let window = given.iter().rfind(|(name, _)| name == "window").map(|(_, (rgb, _))| *rgb);
        let window = window.unwrap_or(all["window"]);
        for (name, (rgb, alpha)) in given {
            if let Some(slot) = all.get_mut(name.as_str()) {
                *slot = mix(window, rgb, f64::from(alpha) / 255.);
            }
        }
        all.insert("window", window);
        Self(all)
    }

    /// The colours of KDE for what is drawn on `ground`.
    fn set(&self, ground: Rgb, text: Rgb) -> Set {
        let text = seen(text, &[ground], TEXT);
        let alternate = mix(ground, text, 0.04);
        let on = [ground, alternate];
        let word = |name: &str| seen(self.0[name], &on, TEXT);
        Set {
            ground,
            alternate,
            text: seen(text, &on, TEXT),
            second: word("text-second"),
            link: word("accent"),
            visited: word("visited"),
            bad: word("danger"),
            middling: word("warning"),
            good: word("success"),
            focus: seen(self.0["focus"], &on, LINE),
            hover: seen(self.0["accent"], &on, LINE),
        }
    }

    /// What is chosen: the text on it is the theme's, so where the two are too near it is the accent that moves.
    fn chosen(&self) -> Set {
        let ground = seen(self.0["accent"], &[self.0["on-accent"]], TEXT);
        let text = seen(self.0["on-accent"], &[ground], TEXT);
        let all = [text; 7];
        let [second, link, visited, bad, middling, good, focus] = all;
        Set { ground, alternate: ground, text, second, link, visited, bad, middling, good, focus, hover: text }
    }

    fn kde(&self) -> Vec<Entry> {
        let on = |ground: &str, text: &str| self.set(self.0[ground], self.0[text]);
        let mut entries: Vec<_> = [
            ("Colors:Button", on("card", "text")),
            ("Colors:Complementary", on("osd", "on-osd")),
            ("Colors:Header", on("surface", "text")),
            ("Colors:Header][Inactive", on("surface", "text")),
            ("Colors:Selection", self.chosen()),
            ("Colors:Tooltip", on("osd", "on-osd")),
            ("Colors:View", on("view", "text")),
            ("Colors:Window", on("window", "text")),
        ]
        .into_iter()
        .flat_map(|(group, set)| set.kde().map(|(key, [r, g, b])| entry(group, key, format!("{r},{g},{b}"))))
        .collect();
        // Without it the text of a window that has not the focus is paler than its contrast allows.
        entries.push(entry("ColorEffects:Inactive", "Enable", "false"));
        entries
    }

    /// A palette for qt5ct and qt6ct: a colour for each role of `QPalette` up to that of a placeholder, in Qt's order. Later
    /// ones have the accent as well, and take the colour of what is chosen when it is missing.
    fn ct(&self) -> Vec<Entry> {
        let (window, view) = (self.set(self.0["window"], self.0["text"]), self.set(self.0["view"], self.0["text"]));
        let (button, tip) = (self.set(self.0["card"], self.0["text"]), self.set(self.0["osd"], self.0["on-osd"]));
        let chosen = self.chosen();
        let (white, black) = ([255; 3], [0; 3]);
        let shade = |to, part| mix(button.ground, to, part);
        let active = [
            window.text,
            button.ground,
            shade(white, 0.3),
            shade(white, 0.15),
            shade(black, 0.35),
            shade(black, 0.2),
            view.text,
            white,
            button.text,
            view.ground,
            window.ground,
            black,
            chosen.ground,
            chosen.text,
            view.link,
            view.visited,
            view.alternate,
            window.ground,
            tip.ground,
            tip.text,
            view.second,
        ];
        let mut disabled = active;
        for (role, ground) in [(0, 10), (6, 9), (8, 1), (13, 12), (14, 9), (15, 9), (20, 9)] {
            disabled[role] = mix(active[role], active[ground], 0.5);
        }
        let list = |colours: [Rgb; 21]| colours.map(|[r, g, b]| format!("#ff{r:02x}{g:02x}{b:02x}")).join(", ");
        vec![
            entry("ColorScheme", "active_colors", list(active)),
            entry("ColorScheme", "disabled_colors", list(disabled)),
            entry("ColorScheme", "inactive_colors", list(active)),
        ]
    }
}

struct Set {
    ground: Rgb,
    alternate: Rgb,
    text: Rgb,
    second: Rgb,
    link: Rgb,
    visited: Rgb,
    bad: Rgb,
    middling: Rgb,
    good: Rgb,
    focus: Rgb,
    hover: Rgb,
}

impl Set {
    fn kde(&self) -> [(&'static str, Rgb); 12] {
        [
            ("BackgroundAlternate", self.alternate),
            ("BackgroundNormal", self.ground),
            ("DecorationFocus", self.focus),
            ("DecorationHover", self.hover),
            ("ForegroundActive", self.link),
            ("ForegroundInactive", self.second),
            ("ForegroundLink", self.link),
            ("ForegroundNegative", self.bad),
            ("ForegroundNeutral", self.middling),
            ("ForegroundNormal", self.text),
            ("ForegroundPositive", self.good),
            ("ForegroundVisited", self.visited),
        ]
    }
}

/// A font of the settings.
#[derive(Clone, Debug)]
pub struct Font {
    /// Its first family.
    pub family: String,
    /// Pango's words for its weight and slope, such as `Semi-Bold Italic`.
    pub style: String,
    /// Its size, with the size of all text in it.
    pub points: f64,
}

impl Font {
    /// As `QFont::toString` of Qt 5 has it. Qt 6 reads that as well, and tells the older weights by the number of fields.
    fn described(&self) -> String {
        let style = self.style.replace('-', "").to_lowercase();
        let weight = |word| match word {
            "thin" => Some(0),
            "ultralight" | "extralight" => Some(12),
            "light" | "semilight" | "demilight" => Some(25),
            "medium" => Some(57),
            "semibold" | "demibold" => Some(63),
            "bold" => Some(75),
            "ultrabold" | "extrabold" => Some(81),
            "heavy" | "black" | "ultraheavy" | "extraheavy" | "ultrablack" | "extrablack" => Some(87),
            _ => None,
        };
        let weight = style.split_whitespace().find_map(weight).unwrap_or(50);
        let slope = style.split_whitespace().find_map(|word| ["italic", "oblique"].iter().position(|of| *of == word));
        let points = (self.points * 100.).round() / 100.;
        format!("{},{points},-1,5,{weight},{},0,0,0,0", self.family, slope.map_or(0, |at| at + 1))
    }
}

/// All that Qt's apps are told.
#[derive(Clone, Debug)]
pub struct Look {
    /// Which of the two palettes there is now.
    pub dark: bool,
    /// The palette of the light style.
    pub light_colours: Colours,
    /// The palette of the dark style.
    pub dark_colours: Colours,
    /// The font of windows.
    pub interface: Font,
    /// The font of code.
    pub monospace: Font,
    /// The icon theme, if it is installed.
    pub icons: Option<String>,
}

fn name(dark: bool) -> &'static str {
    // Qt 6 tells a dark scheme from a light one by the word in its name.
    if dark { "DwergDark" } else { "DwergLight" }
}

/// Kvantum's style for the user's own one, if that is Kvantum. It has a second name that takes the dark one of a theme.
fn kvantum(style: Option<&str>, dark: bool) -> Option<&'static str> {
    let is_kvantum = ["kvantum", "kvantum-dark"].iter().any(|name| style.is_some_and(|s| s.eq_ignore_ascii_case(name)));
    is_kvantum.then_some(if dark { "kvantum-dark" } else { "kvantum" })
}

impl Look {
    fn colours(&self, dark: bool) -> &Colours {
        if dark { &self.dark_colours } else { &self.light_colours }
    }

    /// A scheme for the list that KDE's apps have in their settings.
    fn scheme(&self, dark: bool) -> Vec<Entry> {
        let mut entries = self.colours(dark).kde();
        entries.push(entry("General", "ColorScheme", name(dark)));
        entries.push(entry("General", "Name", if dark { "Dwerg Dark" } else { "Dwerg Light" }));
        entries
    }

    fn kdeglobals(&self, before: &str) -> Vec<Entry> {
        let mut entries = self.colours(self.dark).kde();
        let small = Font { points: self.interface.points * 0.8, ..self.interface.clone() };
        entries.push(entry("General", "ColorScheme", name(self.dark)));
        for key in ["font", "menuFont", "toolBarFont"] {
            entries.push(entry("General", key, self.interface.described()));
        }
        entries.push(entry("General", "smallestReadableFont", small.described()));
        entries.push(entry("General", "fixed", self.monospace.described()));
        entries.extend(self.icons.iter().map(|icons| entry("Icons", "Theme", icons)));
        for group in ["KDE", "General"] {
            let style = kvantum(value(before, group, "widgetStyle"), self.dark);
            entries.extend(style.map(|style| entry(group, "widgetStyle", style)));
        }
        entries
    }

    /// Kvantum has the colours of its themes in pictures, and a palette of ours above those could not be read.
    fn ct(&self, before: &str, colours: &Path) -> Vec<Entry> {
        let mut entries = match kvantum(value(before, "Appearance", "style"), self.dark) {
            Some(style) => vec![entry("Appearance", "style", style)],
            None => vec![
                entry("Appearance", "color_scheme_path", colours.to_string_lossy()),
                entry("Appearance", "custom_palette", "true"),
            ],
        };
        entries.extend(self.icons.iter().map(|icons| entry("Appearance", "icon_theme", icons)));
        entries.push(entry("Fonts", "fixed", format!("\"{}\"", self.monospace.described())));
        entries.push(entry("Fonts", "general", format!("\"{}\"", self.interface.described())));
        entries
    }
}

/// A line of a file as KConfig and `QSettings` write it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// Without the outer brackets, so that a group in another one has the two in its middle.
    group: String,
    key: String,
    value: String,
}

fn entry(group: &str, key: &str, value: impl AsRef<str>) -> Entry {
    // A value of the settings is no place for another line.
    let value = value.as_ref().replace(['\n', '\r'], " ");
    Entry { group: group.into(), key: key.into(), value }
}

fn header(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']')
}

/// Each entry with the number of its line.
fn entries(text: &str) -> impl DoubleEndedIterator<Item = (usize, &str, &str, &str)> {
    let mut group = "";
    let mut all = Vec::new();
    for (at, line) in text.lines().enumerate() {
        if let Some(name) = header(line) {
            group = name;
        } else if let Some((key, value)) = line.split_once('=').filter(|_| !line.trim_start().starts_with(['#', ';'])) {
            all.push((at, group, key.trim(), value.trim()));
        }
    }
    all.into_iter()
}

/// The one that counts, which is the last.
fn find<'a>(text: &'a str, group: &str, key: &str) -> Option<(usize, &'a str)> {
    entries(text).rfind(|(_, of, name, _)| (*of, *name) == (group, key)).map(|(at, .., value)| (at, value))
}

fn value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    find(text, group, key).map(|(_, value)| value)
}

/// The text with a value in it, or without the key.
fn with(text: &str, Entry { group, key, value }: &Entry, there: bool) -> String {
    let mut lines: Vec<_> = text.split_inclusive('\n').map(ToOwned::to_owned).collect();
    let line = format!("{key}={value}\n");
    match (find(text, group, key), there) {
        (Some((at, _)), true) => lines[at] = line,
        (Some((at, _)), false) => drop(lines.remove(at)),
        (None, false) => {}
        (None, true) => {
            if let Some(last) = lines.last_mut().filter(|last| !last.ends_with('\n')) {
                last.push('\n');
            }
            let start = lines.iter().rposition(|line| header(line) == Some(group));
            match start {
                Some(start) => {
                    let ends = lines[start + 1..].iter().position(|line| header(line).is_some());
                    let end = ends.map_or(lines.len(), |after| start + 1 + after);
                    let last = lines[start..end].iter().rposition(|line| !line.trim().is_empty()).unwrap_or(0);
                    lines.insert(start + last + 1, line);
                }
                None => {
                    if !lines.is_empty() {
                        lines.push("\n".into());
                    }
                    lines.extend([format!("[{group}]\n"), line]);
                }
            }
        }
    }
    lines.concat()
}

fn merged(before: &str, ours: &[Entry]) -> String {
    ours.iter().fold(before.to_owned(), |text, entry| with(&text, entry, true))
}

/// Takes groups away that have nothing in them, and had not been there before.
fn without_empty_groups(text: &str, before: &str) -> String {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let is_empty =
        |at: usize| lines[at + 1..].iter().find(|line| !line.trim().is_empty()).is_none_or(|l| header(l).is_some());
    let had = |group| before.lines().any(|line| header(line) == Some(group));
    let mut kept = String::new();
    let mut skips = false;
    for (at, line) in lines.iter().enumerate() {
        if let Some(group) = header(line) {
            skips = is_empty(at) && !had(group);
        }
        if !skips {
            kept.push_str(line);
        }
    }
    kept
}

fn read(file: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        text => text.map(Some),
    }
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Writes a file whole or not at all, with the rights that it had. It is on the disk when this returns.
fn replace(file: &Path, text: &str) -> io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(folder)?;
    let mut hidden = OsString::from(".");
    hidden.push(file.file_name().unwrap_or_default());
    hidden.push(".dwerg-new");
    let new = folder.join(hidden);
    let mut out = File::create(&new)?;
    if let Ok(there) = fs::metadata(file) {
        out.set_permissions(there.permissions())?;
    }
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    fs::rename(&new, file)?;
    File::open(folder)?.sync_all()
}

/// A file that Dwerg writes in, and the folder where it is written down what was there.
struct Lent {
    file: PathBuf,
    kept: PathBuf,
}

/// What is written down of it.
#[derive(Default)]
struct Kept {
    /// The file as it was. Nothing is one that did not exist.
    before: Option<String>,
    /// What Dwerg has put in. There are two while one takes the place of the other, since a crash can leave either.
    ours: Vec<Vec<Entry>>,
    /// Whether the last write was not finished.
    broken: bool,
}

impl Kept {
    /// The file without what is Dwerg's. A key that somebody has changed since is theirs.
    fn undo(&self, now: Option<String>) -> Option<String> {
        let before = self.before.as_deref().unwrap_or_default();
        let mut text = now?;
        if self.ours.is_empty() || self.ours.iter().any(|ours| merged(before, ours) == text) {
            return if self.ours.is_empty() { Some(text) } else { self.before.clone() };
        }
        for ours in self.ours.iter().flatten() {
            let is_ours = |entry: &Entry| (&*entry.group, &*entry.key) == (&*ours.group, &*ours.key);
            let now = value(&text, &ours.group, &ours.key).map(ToOwned::to_owned);
            let wrote = self
                .ours
                .iter()
                .flatten()
                .filter(|entry| is_ours(entry))
                .any(|entry| Some(&entry.value) == now.as_ref());
            if wrote {
                let had = value(before, &ours.group, &ours.key);
                text = with(&text, &entry(&ours.group, &ours.key, had.unwrap_or_default()), had.is_some());
            }
        }
        text = without_empty_groups(&text, before);
        (self.before.is_some() || !text.trim().is_empty()).then_some(text)
    }
}

impl Lent {
    /// The file itself, where the user has a link to it, as many have in a folder of dotfiles.
    fn real(&self) -> io::Result<PathBuf> {
        let file = if self.file.is_symlink() { fs::canonicalize(&self.file)? } else { self.file.clone() };
        if fs::metadata(&file).is_ok_and(|there| there.permissions().readonly()) {
            return Err(io::Error::new(ErrorKind::PermissionDenied, "it is read-only"));
        }
        Ok(file)
    }

    fn kept(&self) -> io::Result<Kept> {
        let read = |name: &str| read(&self.kept.join(name));
        let list = |text: String| entries(&text).map(|(_, group, key, value)| entry(group, key, value)).collect();
        let (ours, next) = (read("ours")?, read("next")?);
        if ours.is_none() && next.is_none() {
            return Ok(Kept::default());
        }
        let broken = next.is_some();
        Ok(Kept { before: read("before")?, ours: ours.into_iter().chain(next).map(list).collect(), broken })
    }

    /// Puts entries into the file, and returns whether it was written. `wanted` is told what the user has in it. What they
    /// have changed since stays until Dwerg has something else to say.
    fn lend(&self, wanted: impl Fn(&str) -> Vec<Entry>) -> io::Result<bool> {
        let kept = self.kept()?;
        let file = if self.file.exists() || self.file.is_symlink() { self.real()? } else { self.file.clone() };
        let user = kept.undo(read(&file)?);
        let text = user.as_deref().unwrap_or_default();
        let wanted = wanted(text);
        if !kept.broken && kept.ours.first() == Some(&wanted) {
            return Ok(false);
        }
        if user != kept.before || kept.ours.is_empty() {
            match &user {
                Some(user) => replace(&self.kept.join("before"), user)?,
                None => remove(&self.kept.join("before"))?,
            }
        }
        replace(&self.kept.join("next"), &merged("", &wanted))?;
        replace(&file, &merged(text, &wanted))?;
        fs::rename(self.kept.join("next"), self.kept.join("ours"))?;
        Ok(true)
    }

    /// Has a program that watches the folder read the file again.
    fn touch(&self) -> io::Result<()> {
        let file = self.real()?;
        read(&file)?.map_or(Ok(()), |text| replace(&file, &text))
    }

    /// Puts back what was there, and returns whether anything was lent.
    fn give_back(&self) -> io::Result<bool> {
        let kept = self.kept()?;
        if kept.ours.is_empty() {
            return Ok(false);
        }
        // One that is gone was taken away by the user.
        if self.file.exists() {
            let file = self.real()?;
            match kept.undo(read(&file)?) {
                Some(text) => replace(&file, &text)?,
                None => remove(&file)?,
            }
        }
        for name in ["ours", "next", "before"] {
            remove(&self.kept.join(name))?;
        }
        Ok(true)
    }
}

/// What the Qt of one version has beside its own platform themes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Themes {
    /// qt5ct for Qt 5, qt6ct for Qt 6.
    pub ct: bool,
    /// Plasma's.
    pub plasma: bool,
}

/// The versions of Qt that are installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    /// Qt 5, if it is there.
    pub qt5: Option<Themes>,
    /// Qt 6, if it is there.
    pub qt6: Option<Themes>,
}

impl Installed {
    /// Looks where the distributions have Qt's plugins, below `root`, and in the folders of `QT_PLUGIN_PATH`.
    pub fn find(root: &Path, plugin_path: Option<&OsStr>) -> Self {
        let own: Vec<_> = std::env::split_paths(plugin_path.unwrap_or_default()).collect();
        let libraries = ["lib".into(), "lib64".into(), format!("lib/{}-linux-gnu", std::env::consts::ARCH)];
        let of = |names: &[&str], ct: &str, plasma: &[&str]| {
            let usual = libraries.iter().flat_map(|folder| {
                names.iter().map(move |name| root.join("usr").join(folder).join(name).join("plugins"))
            });
            let usual: Vec<_> = usual.filter(|folder| folder.is_dir()).collect();
            let has =
                |file: &str| usual.iter().chain(&own).any(|folder| folder.join("platformthemes").join(file).is_file());
            let themes = Themes { ct: has(ct), plasma: plasma.iter().any(|file| has(file)) };
            (!usual.is_empty() || themes != Themes::default()).then_some(themes)
        };
        Self {
            // Arch has Qt 5 in a folder without a number.
            qt5: of(&["qt5", "qt"], "libqt5ct.so", &["KDEPlasmaPlatformTheme5.so", "KDEPlasmaPlatformTheme.so"]),
            qt6: of(&["qt6"], "libqt6ct.so", &["KDEPlasmaPlatformTheme6.so"]),
        }
    }

    /// The value for `QT_QPA_PLATFORMTHEME`, which is one name for every version of Qt.
    ///
    /// Each Qt has a theme `kde` of its own, which reads `kdeglobals`, and Plasma's takes its place where it is installed. An
    /// app without the theme that is named has no colours at all, so qt5ct and qt6ct are named only when no version is without
    /// its own.
    pub fn platform_theme(self) -> &'static str {
        let mut all = [self.qt5, self.qt6].into_iter().flatten().peekable();
        let is_ct = all.peek().is_some() && all.all(|themes| themes.ct && !themes.plasma);
        match self.qt5 {
            _ if !is_ct => "kde",
            // qt6ct answers to this name as well.
            Some(_) => "qt5ct",
            None => "qt6ct",
        }
    }
}

/// Where all of this is.
#[derive(Debug)]
struct Places {
    config: PathBuf,
    data: PathBuf,
    kept: PathBuf,
    /// Locked by each session for as long as it lives.
    session: Option<PathBuf>,
}

impl Places {
    fn of(variable: &impl Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let set = |name: &str| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
        let folder = |name: &str, usual: &str| {
            let folder = set(name).or_else(|| Some(set("HOME")?.join(usual)));
            folder.ok_or_else(|| io::Error::new(ErrorKind::NotFound, format!("neither {name} nor HOME is set")))
        };
        Ok(Self {
            config: folder("XDG_CONFIG_HOME", ".config")?,
            data: folder("XDG_DATA_HOME", ".local/share")?,
            kept: folder("XDG_STATE_HOME", ".local/state")?.join("dwerg/qt"),
            session: set("XDG_RUNTIME_DIR").map(|folder| folder.join("dwerg-qt.lock")),
        })
    }

    fn session(&self) -> io::Result<File> {
        let missing = || io::Error::new(ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set");
        File::options().create(true).truncate(false).write(true).open(self.session.as_ref().ok_or_else(missing)?)
    }

    /// Only one at a time looks at the files and changes them.
    fn lock(&self) -> io::Result<File> {
        fs::create_dir_all(&self.kept)?;
        let folder = File::open(&self.kept)?;
        folder.lock()?;
        Ok(folder)
    }

    fn lent(&self, name: &str, file: PathBuf) -> Lent {
        Lent { file, kept: self.kept.join(name) }
    }

    fn scheme(&self, dark: bool) -> Lent {
        self.lent(name(dark), self.data.join(format!("color-schemes/{}.colors", name(dark))))
    }

    fn kdeglobals(&self) -> Lent {
        self.lent(KDEGLOBALS, self.config.join("kdeglobals"))
    }

    /// The colours and the file of qt5ct or qt6ct.
    fn ct(&self, name: &str) -> [Lent; 2] {
        let folder = self.config.join(name);
        [
            self.lent(&format!("{name}-colours"), folder.join("colors/dwerg.conf")),
            self.lent(name, folder.join(format!("{name}.conf"))),
        ]
    }

    fn all(&self) -> impl Iterator<Item = Lent> {
        let ct = CT.into_iter().flat_map(|name| self.ct(name));
        [self.kdeglobals(), self.scheme(false), self.scheme(true)].into_iter().chain(ct)
    }
}

const KDEGLOBALS: &str = "kdeglobals";
const CT: [&str; 2] = ["qt5ct", "qt6ct"];

/// The folder in which a file `ours` is put in place each time that `kdeglobals` has other colours, after they are in it.
/// `variable` is the environment.
pub fn told_folder(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(Places::of(&variable).ok()?.kept.join(KDEGLOBALS))
}

/// One error for all files that were not written, each with its name.
fn told(failed: Vec<(PathBuf, io::Error)>) -> io::Result<()> {
    if failed.is_empty() {
        return Ok(());
    }
    let each: Vec<_> = failed.iter().map(|(file, error)| format!("{}: {error}", file.display())).collect();
    Err(io::Error::other(each.join(", ")))
}

/// A session of Dwerg's that writes in the files of Qt's apps.
#[derive(Debug)]
pub struct Writer {
    places: Places,
    /// As long as somebody has this lock, nobody gives anything back.
    _session: File,
}

impl Writer {
    /// Begins, or does nothing outside of a session of Dwerg's. `variable` is the environment.
    pub fn start(variable: impl Fn(&str) -> Option<OsString>) -> io::Result<Option<Self>> {
        let desktops = variable("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let is_ours = desktops.to_string_lossy().split(':').any(|name| name == "Dwerg");
        if !is_ours || variable("XDG_RUNTIME_DIR").is_none() {
            return Ok(None);
        }
        let places = Places::of(&variable)?;
        let session = places.session()?;
        session.lock_shared()?;
        Ok(Some(Self { places, _session: session }))
    }

    /// Writes the files of what is installed, where they would be others, and gives back those of what no longer is. A file
    /// that cannot be written keeps no other from its turn.
    pub fn tell(&self, look: &Look, installed: Installed) -> io::Result<()> {
        let _lock = self.places.lock()?;
        let mut failed = Vec::new();
        let lend = |failed: &mut Vec<_>, lent: &Lent, wanted: &dyn Fn(&str) -> Vec<Entry>| {
            lent.lend(wanted).unwrap_or_else(|error| {
                failed.push((lent.file.clone(), error));
                false
            })
        };
        for dark in [false, true] {
            lend(&mut failed, &self.places.scheme(dark), &|_| look.scheme(dark));
        }
        lend(&mut failed, &self.places.kdeglobals(), &|before| look.kdeglobals(before));
        for (name, themes) in CT.into_iter().zip([installed.qt5, installed.qt6]) {
            let [colours, file] = self.places.ct(name);
            let done = if themes.is_some_and(|themes| themes.ct) {
                let is_new = lend(&mut failed, &colours, &|_| look.colours(look.dark).ct());
                // Only the folder of this one is watched.
                let is_told = lend(&mut failed, &file, &|before| look.ct(before, &colours.file));
                if is_new && !is_told { file.touch() } else { Ok(()) }
            } else {
                file.give_back().and_then(|_| colours.give_back()).map(drop)
            };
            if let Err(error) = done {
                failed.push((file.file, error));
            }
        }
        told(failed)
    }
}

/// Gives all files back, and returns how many those were. While a session of Dwerg's lives it does and returns nothing.
/// `variable` is the environment.
pub fn give_back(variable: impl Fn(&str) -> Option<OsString>) -> io::Result<Option<usize>> {
    let places = Places::of(&variable)?;
    if !places.kept.exists() {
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
    let _lock = places.lock()?;
    let (mut count, mut failed) = (0, Vec::new());
    // The colours of qt5ct and qt6ct are named by the file that comes after them, which is the first to go.
    for lent in places.all().collect::<Vec<_>>().into_iter().rev() {
        match lent.give_back() {
            Ok(was_lent) => count += usize::from(was_lent),
            Err(error) => failed.push((lent.file, error)),
        }
    }
    told(failed)?;
    Ok(Some(count))
}
