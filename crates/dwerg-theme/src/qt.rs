//! The palette for Qt 5, Qt 6 and the apps of KDE, in the files that they read, and how the user gets those back.
//!
//! `kdeglobals`, `qt5ct.conf` and `qt6ct.conf` are the user's own. Dwerg puts its keys among theirs, and before that
//! writes down in the state folder what the file was. A file that nobody else has touched since is byte for byte as it was
//! afterwards. In one that somebody has, only the keys that still have Dwerg's value go back.
//!
//! Qt 6 and KDE's apps read `kdeglobals` again after the portal's signal for `org.kde.kdeglobals.General`, `ColorScheme`.
//! qt5ct and qt6ct watch the folder of their file. A Qt 5 app without qt5ct has the colours of its start.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, ErrorKind, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use lock::{Lock, WAIT, late, locked};

mod lock;

/// How long a session's lock can outlive it: a program that it was just starting has all of its files until it runs.
const FORKS: Duration = Duration::from_secs(1);
/// How often a file may be another one by the time that Dwerg's is ready.
const TRIES: usize = 20;
/// How many letters of a new file's name are by chance.
const LETTERS: usize = 6;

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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

/// Whether the value goes on in the next line. Inside of quotes only `QSettings` reads on.
fn goes_on(value: &str, of_qt: bool) -> bool {
    let (mut is_quoted, mut is_escaped) = (false, false);
    for letter in value.chars() {
        match letter {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => is_quoted = !is_quoted,
            _ => {}
        }
    }
    is_escaped || of_qt && is_quoted
}

/// Whether it is a line of its own that [`entries`] sees as KConfig or `QSettings` does.
fn is_known(line: &str, of_qt: bool) -> bool {
    let text = line.trim();
    if text.is_empty() || text.starts_with(['#', ';']) {
        return true;
    }
    if text.starts_with('[') {
        let is_name = |part: &str| !part.is_empty() && !part.contains(['[', ']']);
        return header(text).is_some_and(|name| name.split("][").all(is_name));
    }
    match line.split_once('=') {
        Some((key, value)) => !key.trim().is_empty() && !goes_on(value, of_qt),
        // So KConfig writes a key that is deleted.
        None => {
            text.strip_suffix(']').and_then(|text| text.rsplit_once("[$")).is_some_and(|(_, marks)| marks.contains('d'))
        }
    }
}

/// An error for a text in which a key can be in another group, or be none, for whoever else reads it.
fn known(text: &str, of_qt: bool) -> io::Result<()> {
    match text.lines().position(|line| !is_known(line, of_qt)) {
        Some(at) => {
            let told = format!("line {} is none that KDE or Qt writes, so the file stays as it is", at + 1);
            Err(io::Error::new(ErrorKind::InvalidData, told))
        }
        None => Ok(()),
    }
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

/// What can go wrong while a file is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Write,
    Sync,
    Rename,
    SyncFolder,
}

/// A test has one of them go wrong, which no file system does when it is asked to.
#[cfg(not(test))]
fn reach(_: Step) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
use tests::reach;

/// Whether a file that is in its place would also be there after the power went.
type Stored = io::Result<()>;

/// Makes a file with a name that nobody has, which only the user can read.
fn unused(file: &Path, letters: usize) -> io::Result<NamedTempFile> {
    let mut hidden = OsString::from(".");
    hidden.push(file.file_name().unwrap_or_default());
    hidden.push(".dwerg-");
    tempfile::Builder::new().prefix(&hidden).rand_bytes(letters).tempfile_in(folder(file))
}

/// Makes the file that is to take the place of another. It is on the disk when this returns. Without `rights` only the user
/// can read it.
fn beside(file: &Path, text: &str, rights: Option<fs::Permissions>) -> io::Result<NamedTempFile> {
    let mut new = unused(file, LETTERS)?;
    if let Some(rights) = rights {
        new.as_file().set_permissions(rights)?;
    }
    reach(Step::Write)?;
    new.write_all(text.as_bytes())?;
    reach(Step::Sync)?;
    new.as_file().sync_all()?;
    Ok(new)
}

fn rights(file: &Path) -> Option<fs::Permissions> {
    fs::metadata(file).ok().map(|there| there.permissions())
}

/// Puts `new` in the place of the file, or takes the file away. After an error the file is as it was. `within` is its folder,
/// open from before that: one that cannot be opened cannot be made safe afterwards.
fn put(new: Option<NamedTempFile>, file: &Path, within: &File) -> io::Result<Stored> {
    reach(Step::Rename)?;
    match new {
        Some(new) => drop(new.persist(file)?),
        None => remove(file)?,
    }
    let stored = reach(Step::SyncFolder).and_then(|()| within.sync_all());
    let told = |error: io::Error| io::Error::new(error.kind(), format!("written, but maybe not to stay: {error}"));
    Ok(stored.map_err(told))
}

/// Writes a file that only Dwerg has. What it was before can have been a file with more rights than the user's own has, of
/// which this one is a copy.
fn replace(file: &Path, text: &str) -> io::Result<()> {
    make(folder(file))?;
    let within = File::open(folder(file))?;
    put(Some(beside(file, text, None)?), file, &within)?
}

/// Makes a folder that would also be there after the power went, and those above it.
fn make(new: &Path) -> io::Result<()> {
    if new.is_dir() {
        return Ok(());
    }
    make(folder(new))?;
    match fs::create_dir(new) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists && new.is_dir() => {}
        done => done?,
    }
    File::open(folder(new))?.sync_all()
}

/// Whether the user has taken the file away. What cannot be looked at may still be there, and so may what a link leads to
/// that leads nowhere now, be it the file or a folder above it.
fn is_gone(file: &Path) -> io::Result<bool> {
    for path in file.ancestors() {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            there => {
                there?;
                fs::metadata(path)?;
                return Ok(path != file);
            }
        }
    }
    Ok(true)
}

fn folder(file: &Path) -> &Path {
    file.parent().unwrap_or(Path::new("/"))
}

/// A file that Dwerg writes in.
struct Lent {
    file: PathBuf,
    /// Where it is written down what was there.
    record: PathBuf,
    /// Whether `QSettings` reads it, and not KConfig.
    of_qt: bool,
    /// How long others are waited for.
    until: Instant,
}

/// What is written down of it, all in one file. It is on the disk before the settings change, and forgets nothing that can
/// still be in them until the disk has what came after that.
#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// The file as it was. Nothing is one that did not exist.
    before: Option<String>,
    /// What Dwerg may have put in, the newest last.
    ours: Vec<Vec<Entry>>,
    /// Whether the newest is in, on the disk, and told to whoever has to hear of it. Until then all of that is done again.
    is_done: bool,
}

impl Record {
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

    fn record(&self) -> io::Result<Record> {
        let text = read(&self.record)?;
        text.map_or_else(|| Ok(Record::default()), |text| serde_json::from_str(&text).map_err(Into::into))
    }

    fn write_down(&self, record: &Record) -> io::Result<()> {
        replace(&self.record, &serde_json::to_string(record)?)
    }

    /// Makes `next` of what is in the file, or takes the file away. No change that somebody else makes meanwhile is lost: KDE's
    /// and Qt's programs wait for the lock, and since an editor knows nothing of that, `next` is asked again when the file is
    /// another by the time that the new one is ready. After an error the file is as it was, and so is one with a line in it that is
    /// not [`known`].
    fn change(&self, mut next: impl FnMut(Option<String>) -> io::Result<Option<String>>) -> io::Result<Stored> {
        let file = if is_gone(&self.file)? { self.file.clone() } else { self.real()? };
        fs::create_dir_all(folder(&file))?;
        let within = File::open(folder(&file))?;
        // KDE's have the lock beside the file itself, and Qt's beside the link.
        let _lock = Lock::take(&self.file, self.until)?;
        let _of_real = (file != self.file).then(|| Lock::take(&file, self.until)).transpose()?;
        for _ in 0..TRIES {
            let there = read(&file)?;
            known(there.as_deref().unwrap_or_default(), self.of_qt)?;
            let new = next(there.clone())?.map(|text| beside(&file, &text, rights(&file))).transpose()?;
            if read(&file)? == there {
                return put(new, &file, &within);
            }
        }
        Err(io::Error::new(ErrorKind::ResourceBusy, "somebody else writes in it all the time"))
    }

    /// Puts entries into the file, and returns nothing if they are there already. `wanted` is told what the user has in it. What they
    /// have changed since stays until Dwerg has something else to say. `tell` lets others know once the file is in place, and
    /// returns whether they do.
    fn lend(&self, wanted: impl Fn(&str) -> Vec<Entry>, tell: impl FnOnce() -> bool) -> io::Result<Option<Stored>> {
        let mut record = self.record()?;
        // Without the lock, since qt5ct and qt6ct look again for every file that is made in their folder.
        let user = record.undo(read(&self.file)?);
        if record.is_done && record.ours.last() == Some(&wanted(user.as_deref().unwrap_or_default())) {
            return Ok(None);
        }
        record.is_done = false;
        let stored = self.change(|now| {
            record.before = record.undo(now);
            let text = record.before.as_deref().unwrap_or_default();
            let ours = wanted(text);
            let new = merged(text, &ours);
            if record.ours.last() != Some(&ours) {
                record.ours.push(ours);
            }
            self.write_down(&record)?;
            Ok(Some(new))
        })?;
        let is_told = tell();
        if stored.is_err() || !is_told {
            return Ok(Some(stored));
        }
        record.ours.drain(..record.ours.len() - 1);
        record.is_done = true;
        let told = |error: io::Error| io::Error::new(error.kind(), format!("written, but not noted down: {error}"));
        Ok(Some(self.write_down(&record).map_err(told)))
    }

    /// Has a program that watches the folder read the file again.
    fn touch(&self) -> io::Result<()> {
        self.change(Ok)?
    }

    /// Puts back what was there, forgets it once that is safe on the disk, and returns whether anything was lent.
    fn give_back(&self) -> io::Result<bool> {
        let record = self.record()?;
        if record.ours.is_empty() {
            return Ok(false);
        }
        if !is_gone(&self.file)? {
            self.change(|now| Ok(record.undo(now)))??;
        }
        put(None, &self.record, &File::open(folder(&self.record))?)??;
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

    /// Waits until then for whoever changes the files now.
    fn turn(&self, until: Instant) -> io::Result<Turn<'_>> {
        make(&self.kept)?;
        let folder = File::open(&self.kept)?;
        // In it are copies of files that can be private.
        folder.set_permissions(fs::Permissions::from_mode(0o700))?;
        if !locked(until, || folder.try_lock())? {
            return Err(late(&self.kept));
        }
        Ok(Turn { places: self, until, _folder: folder })
    }

    /// Lets the portal know, which tells the apps.
    fn tell(&self) -> io::Result<()> {
        replace(&self.kept.join(KDEGLOBALS).join("ours"), "")
    }
}

/// Only one at a time looks at the files and changes them.
struct Turn<'a> {
    places: &'a Places,
    until: Instant,
    _folder: File,
}

impl Turn<'_> {
    fn lent(&self, name: &str, file: PathBuf) -> Lent {
        Lent {
            file,
            record: self.places.kept.join(format!("{name}.json")),
            of_qt: CT.iter().any(|ct| name.starts_with(ct)),
            until: self.until,
        }
    }

    fn scheme(&self, dark: bool) -> Lent {
        self.lent(name(dark), self.places.data.join(format!("color-schemes/{}.colors", name(dark))))
    }

    fn kdeglobals(&self) -> Lent {
        self.lent(KDEGLOBALS, self.places.config.join("kdeglobals"))
    }

    /// The colours and the file of qt5ct or qt6ct.
    fn ct(&self, name: &str) -> [Lent; 2] {
        let folder = self.places.config.join(name);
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

/// One error for all files with which something is left to do, each with its name.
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
    /// As long as somebody has this locked, nobody gives anything back.
    session: File,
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
        // Whoever gives back has it for longer than a session may wait to begin, and `tell` tries again.
        locked(Instant::now(), || session.try_lock_shared())?;
        Ok(Some(Self { places, session }))
    }

    /// Writes the files of what is installed, where they would be others, and gives back those of what no longer is. A file
    /// that cannot be written keeps no other from its turn, and one that another program has is waited for a few seconds only.
    /// After an error the next call does all of it again that was not done to the end, also when nothing else is new.
    pub fn tell(&self, look: &Look, installed: Installed) -> io::Result<()> {
        let until = Instant::now() + WAIT;
        if !locked(until, || self.session.try_lock_shared())? {
            return Err(late(&self.places.kept));
        }
        let turn = self.places.turn(until)?;
        let failed = RefCell::new(Vec::new());
        let is_ok = |lent: &Lent, done: io::Result<()>| {
            done.map_err(|error| failed.borrow_mut().push((lent.file.clone(), error))).is_ok()
        };
        let is_lent = |lent: &Lent, done: io::Result<Option<Stored>>| {
            is_ok(lent, done.and_then(|stored| stored.unwrap_or(Ok(()))))
        };
        for dark in [false, true] {
            let scheme = turn.scheme(dark);
            is_lent(&scheme, scheme.lend(|_| look.scheme(dark), || true));
        }
        let file = turn.kdeglobals();
        is_lent(&file, file.lend(|before| look.kdeglobals(before), || is_ok(&file, self.places.tell())));
        for (name, themes) in CT.into_iter().zip([installed.qt5, installed.qt6]) {
            let [colours, file] = turn.ct(name);
            if !themes.is_some_and(|themes| themes.ct) {
                is_ok(&file, file.give_back().and_then(|_| colours.give_back()).map(drop));
                continue;
            }
            let had_turn = Cell::new(false);
            // Only the folder of this one is watched, so it is written again for other colours alone.
            let settings = |is_new: bool| {
                had_turn.set(true);
                let done = file.lend(|before| look.ct(before, &colours.file), || true);
                is_lent(
                    &file,
                    done.and_then(|lent| if lent.is_none() && is_new { file.touch().map(|()| None) } else { Ok(lent) }),
                )
            };
            is_lent(&colours, colours.lend(|_| look.colours(look.dark).ct(), || settings(true)));
            if !had_turn.get() {
                settings(false);
            }
        }
        told(failed.into_inner())
    }
}

/// Gives all files back, and returns how many those were. While a session of Dwerg's lives it does and returns nothing.
/// `variable` is the environment.
pub fn give_back(variable: impl Fn(&str) -> Option<OsString>) -> io::Result<Option<usize>> {
    let places = Places::of(&variable)?;
    if is_gone(&places.kept)? {
        return Ok(Some(0));
    }
    let session = places.session()?;
    if !locked(Instant::now() + FORKS, || session.try_lock())? {
        return Ok(None);
    }
    let turn = places.turn(Instant::now() + WAIT)?;
    let (mut count, mut failed) = (0, Vec::new());
    // The colours of qt5ct and qt6ct are named by the file that comes after them, which is the first to go.
    for lent in turn.all().collect::<Vec<_>>().into_iter().rev() {
        match lent.give_back() {
            Ok(was_lent) => count += usize::from(was_lent),
            Err(error) => failed.push((lent.file, error)),
        }
    }
    told(failed)?;
    Ok(Some(count))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    thread_local! {
        /// The step that goes wrong, after so many of that kind have not.
        static FAILS: Cell<Option<(Step, usize)>> = const { Cell::new(None) };
    }

    pub(super) fn reach(step: Step) -> io::Result<()> {
        match FAILS.get() {
            Some((fails, after)) if fails == step => {
                FAILS.set(after.checked_sub(1).map(|after| (step, after)));
                if after == 0 { Err(io::Error::other("the disk is broken")) } else { Ok(()) }
            }
            _ => Ok(()),
        }
    }

    const KEY: &str = "\n[KFileDialog Settings]\nSort by=Date\n";

    fn lent(folder: &Path) -> Lent {
        let [file, record] = ["kdeglobals", "record"].map(|name| folder.join(name));
        Lent { file, record, of_qt: false, until: Instant::now() + WAIT }
    }

    const OWN: &str = "[General]\nfont=Mine\n";

    fn font(name: &str) -> Vec<Entry> {
        vec![entry("General", "font", name)]
    }

    fn font_of(lent: &Lent) -> io::Result<Option<String>> {
        Ok(read(&lent.file)?.and_then(|text| value(&text, "General", "font").map(ToOwned::to_owned)))
    }

    /// Runs `save` the first time that it is asked, which is after the file was read to be changed.
    fn once(save: impl Fn()) -> impl Fn() {
        let is_saved = Cell::new(false);
        move || {
            if !is_saved.replace(true) {
                save();
            }
        }
    }

    #[test]
    fn what_an_editor_saves_between_the_reading_and_the_writing_stays() -> io::Result<()> {
        for own in [None, Some("[General]\nfont=Mine\n")] {
            let folder = tempfile::tempdir()?;
            let lent = lent(folder.path());
            if let Some(own) = own {
                fs::write(&lent.file, own)?;
            }
            let theirs = own.unwrap_or_default().to_owned() + KEY;
            let save = once(|| fs::write(&lent.file, &theirs).unwrap_or_else(|error| panic!("{error}")));
            let wanted = |_: &str| {
                save();
                font("Dwerg's")
            };
            let is_new = lent.lend(wanted, || true)?;
            let now = read(&lent.file)?.unwrap_or_default();
            assert!(matches!(is_new, Some(Ok(()))));
            assert_eq!(value(&now, "General", "font"), Some("Dwerg's"));
            assert_eq!(value(&now, "KFileDialog Settings", "Sort by"), Some("Date"));
            assert!(lent.give_back()?);
            assert_eq!(read(&lent.file)?.as_ref(), Some(&theirs));
        }
        Ok(())
    }

    #[test]
    fn what_is_saved_while_it_is_touched_or_given_back_stays() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let lent = lent(folder.path());
        for gives_back in [false, true] {
            fs::write(&lent.file, "[General]\nfont=Mine\n")?;
            lent.lend(|_| font("Dwerg's"), || true)?.transpose()?;
            let record = lent.record()?;
            let is_saved = Cell::new(false);
            lent.change(|text| {
                if !is_saved.replace(true) {
                    fs::write(&lent.file, text.clone().unwrap_or_default() + KEY)?;
                }
                Ok(if gives_back { record.undo(text) } else { text })
            })??;
            assert!(read(&lent.file)?.is_some_and(|text| text.ends_with(KEY)));
            lent.give_back()?;
        }
        Ok(())
    }

    #[test]
    fn the_lock_of_kde_and_that_of_qt_are_there_while_it_writes() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let lent = lent(folder.path());
        let real = folder.path().join("dotfile");
        fs::write(&real, "")?;
        symlink(&real, &lent.file)?;
        let locks = ["kdeglobals.lock", "dotfile.lock"].map(|name| folder.path().join(name));
        lent.change(|text| {
            assert!(locks.iter().all(|lock| lock.exists()));
            Ok(text)
        })??;
        assert!(!locks.iter().any(|lock| lock.exists()));
        Ok(())
    }

    #[test]
    fn a_file_that_changes_all_the_time_is_left_as_it_is() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let lent = lent(folder.path());
        let count = Cell::new(0);
        let done = lent.change(|_| {
            count.set(count.get() + 1);
            fs::write(&lent.file, format!("a={}", count.get()))?;
            Ok(Some("Dwerg's".into()))
        });
        assert_eq!(done.map(drop).map_err(|error| error.kind()), Err(ErrorKind::ResourceBusy));
        assert_eq!(read(&lent.file)?, Some(format!("a={TRIES}")));
        assert_eq!(fs::read_dir(folder.path())?.count(), 1, "nothing is left beside it");
        Ok(())
    }

    fn names(folder: &Path) -> io::Result<Vec<OsString>> {
        let mut names = fs::read_dir(folder)?.map(|file| Ok(file?.file_name())).collect::<io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    /// The names are the very ones that a new file can have, but for one of them.
    #[test]
    fn a_name_that_a_file_a_folder_or_a_link_has_is_not_taken() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("kdeglobals");
        let other = folder.path().join("other");
        fs::write(&other, "mine")?;
        let name = |letter: char| folder.path().join(format!(".kdeglobals.dwerg-{letter}"));
        let letters = ('a'..='z').chain('A'..='Z').chain('0'..='9').filter(|letter| *letter != 'k');
        for (at, letter) in letters.clone().enumerate() {
            match at % 4 {
                0 => fs::write(name(letter), "mine")?,
                1 => fs::create_dir(name(letter))?,
                2 => symlink(&other, name(letter))?,
                _ => symlink("no-such", name(letter))?,
            }
        }
        let before = names(folder.path())?;
        for _ in 0..20 {
            let mut new = unused(&file, 1)?;
            assert_eq!(new.path(), name('k'));
            new.write_all(b"Dwerg's")?;
            assert_eq!(new.as_file().metadata()?.permissions().mode() & 0o077, 0);
        }
        assert_eq!(names(folder.path())?, before);
        assert_eq!(fs::read_to_string(&other)?, "mine");
        for (_, letter) in letters.enumerate().filter(|(at, _)| at % 4 == 0) {
            assert_eq!(fs::read_to_string(name(letter))?, "mine");
        }
        Ok(())
    }

    #[test]
    fn what_goes_wrong_before_the_new_file_is_in_place_leaves_the_old_one() -> io::Result<()> {
        // Before the settings themselves comes the record.
        let steps = [Step::Write, Step::Sync, Step::Rename].into_iter();
        for (step, after) in steps.flat_map(|step| [(step, 0), (step, 1)]).chain([(Step::SyncFolder, 0)]) {
            let folder = tempfile::tempdir()?;
            let lent = lent(folder.path());
            fs::write(&lent.file, OWN)?;
            FAILS.set(Some((step, after)));
            let done = lent.lend(|_| font("Dwerg's"), || panic!("{step:?} {after}: there is nothing to tell"));
            assert_eq!(FAILS.take(), None, "{step:?} {after} was reached");
            assert!(done.is_err(), "{step:?} {after}");
            assert_eq!(fs::read_to_string(&lent.file)?, OWN, "{step:?} {after}");
            assert!(
                names(folder.path())?.iter().all(|name| name == "kdeglobals" || name == "record"),
                "{step:?} {after}"
            );
            // And the next time it is as if nothing had been.
            assert!(matches!(lent.lend(|_| font("Dwerg's"), || true)?, Some(Ok(()))));
            assert_eq!(font_of(&lent)?.as_deref(), Some("Dwerg's"));
            assert!(lent.give_back()?);
            assert_eq!(fs::read_to_string(&lent.file)?, OWN);
            assert_eq!(names(folder.path())?, ["kdeglobals"]);
        }
        Ok(())
    }

    #[test]
    fn what_goes_wrong_once_the_file_is_in_place_is_told_and_done_again() -> io::Result<()> {
        // The last of them is that whoever has to hear of it does not.
        let steps = [(Step::SyncFolder, 1), (Step::Write, 2), (Step::Sync, 2), (Step::Rename, 2)].map(Some);
        for step in steps.into_iter().chain([None]) {
            let folder = tempfile::tempdir()?;
            let lent = lent(folder.path());
            fs::write(&lent.file, OWN)?;
            let count = Cell::new(0);
            let lend = |hears: bool| {
                let tell = || {
                    count.set(count.get() + 1);
                    hears
                };
                lent.lend(|_| font("Dwerg's"), tell)
            };
            FAILS.set(step);
            let done = lend(step.is_some())?;
            assert_eq!(FAILS.take(), None, "{step:?} was reached");
            assert!(done.is_some_and(|stored| stored.is_err() == step.is_some()), "{step:?}: it is in place");
            assert_eq!(font_of(&lent)?.as_deref(), Some("Dwerg's"), "{step:?}");
            assert_eq!(count.get(), 1, "{step:?}: apps can read it, so they hear of it");
            assert!(matches!(lend(true)?, Some(Ok(()))), "{step:?}: it is done again");
            assert_eq!(count.get(), 2, "{step:?}");
            assert!(lend(true)?.is_none(), "{step:?}: now there is nothing left to do");
            assert!(lent.give_back()?);
            assert_eq!(fs::read_to_string(&lent.file)?, OWN, "{step:?}");
        }
        Ok(())
    }

    /// Killed with the first colours in place and not noted down, and then the disk is full for the second ones.
    #[test]
    fn two_writes_that_are_cut_off_one_after_the_other_lose_nothing() -> io::Result<()> {
        for step in [Step::Write, Step::Sync, Step::Rename] {
            let folder = tempfile::tempdir()?;
            let lent = lent(folder.path());
            fs::write(&lent.file, OWN)?;
            FAILS.set(Some((Step::Rename, 2)));
            assert!(matches!(lent.lend(|_| font("Dark"), || true)?, Some(Err(_))));
            for name in ["Light", "Other"] {
                FAILS.set(Some((step, 1)));
                assert!(lent.lend(|_| font(name), || true).is_err());
                assert_eq!(FAILS.take(), None);
                assert_eq!(font_of(&lent)?.as_deref(), Some("Dark"));
            }
            // An app has saved since, so that the file is none that Dwerg has written.
            fs::write(&lent.file, fs::read_to_string(&lent.file)? + KEY)?;
            assert!(lent.give_back()?);
            assert_eq!(fs::read_to_string(&lent.file)?, OWN.to_owned() + KEY, "{step:?}");
        }
        Ok(())
    }

    #[test]
    fn what_goes_wrong_while_it_is_given_back_forgets_nothing() -> io::Result<()> {
        // The settings are written and synced, and then the record is taken away.
        let before = [Step::Write, Step::Sync, Step::Rename].map(|step| (step, 0, "Dwerg's"));
        let after = [(Step::SyncFolder, 0, "Mine"), (Step::Rename, 1, "Mine")];
        for (step, count, font_now) in before.into_iter().chain(after) {
            let folder = tempfile::tempdir()?;
            let lent = lent(folder.path());
            fs::write(&lent.file, OWN)?;
            lent.lend(|_| font("Dwerg's"), || true)?.transpose()?;
            FAILS.set(Some((step, count)));
            assert!(lent.give_back().is_err(), "{step:?} {count}");
            assert_eq!(FAILS.take(), None);
            assert_eq!(font_of(&lent)?.as_deref(), Some(font_now), "{step:?} {count}");
            assert!(lent.give_back()?, "{step:?} {count}: it is still written down");
            assert_eq!(fs::read_to_string(&lent.file)?, OWN);
            assert!(!lent.give_back()?);
        }
        Ok(())
    }

    #[test]
    fn a_line_that_kde_or_qt_writes_is_known_and_no_other() {
        let known = [
            "",
            "# [mine",
            "; mine",
            "[$Version]",
            "[$i]",
            "[Colors:Header][Inactive]",
            "[General][$i]",
            " [General] ",
            "font=",
            "font[$e]=$HOME/\\\\",
            "font[$d]",
            "a=[b",
            "general=\"Mono,10\"",
        ];
        let unknown =
            ["[Broken", "[Broken = no", "[a]b]", "[a] b", "[]", "Broken]", "font", "=Mine", "font=a\\", "\u{feff}[a]"];
        for of_qt in [false, true] {
            assert_eq!(known.iter().find(|line| !is_known(line, of_qt)), None);
            assert_eq!(unknown.iter().find(|line| is_known(line, of_qt)), None);
        }
        assert!(is_known("screen=17\"", false));
        assert!(!is_known("screen=\"17", true), "Qt reads on in the next line");
    }
}
