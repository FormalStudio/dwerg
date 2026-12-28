//! The fonts and the themes that are installed, for the lists to choose from.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use dwerg_settings::theme_folders;
use fontdb::{FaceInfo, Stretch};
use nd::components::media::ImageSource;

/// What there is to choose from.
#[derive(Debug, Default)]
pub struct Installed {
    /// By their names.
    pub fonts: Vec<Family>,
    /// By their names.
    pub icons: Vec<Theme>,
    /// By their names.
    pub cursors: Vec<Theme>,
    /// Built-in and installed GTK 3 themes.
    pub gtk: Vec<Theme>,
}

/// A family of fonts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    /// Its name.
    pub name: String,
    /// Whether all its letters are as wide.
    pub is_monospaced: bool,
    /// Its styles in Pango's words, from thin to heavy. The regular one has none.
    pub styles: Vec<String>,
}

/// A theme.
#[derive(Clone, Debug)]
pub struct Theme {
    /// The name of its folder, which is what the settings have.
    pub id: String,
    /// What it calls itself.
    pub name: String,
    /// Some pictures of it.
    pub samples: Vec<ImageSource>,
}

impl Installed {
    /// Looks for all of it, with pictures of cursors for a size. It reads many files.
    pub fn read(cursor: u32) -> Self {
        let folders = theme_folders("icons");
        Self {
            fonts: fonts(),
            icons: icons(&folders),
            cursors: cursors(&folders, cursor),
            gtk: gtk(&theme_folders("themes")),
        }
    }
}

/// The weights with Pango's names for them.
const WEIGHTS: [(u16, &str); 12] = [
    (100, "Thin"),
    (200, "Ultra-Light"),
    (300, "Light"),
    (350, "Semi-Light"),
    (380, "Book"),
    (400, ""),
    (500, "Medium"),
    (600, "Semi-Bold"),
    (700, "Bold"),
    (800, "Ultra-Bold"),
    (900, "Heavy"),
    (1000, "Ultra-Heavy"),
];

/// How heavy a style is.
pub fn weight(style: &str) -> u16 {
    let has = |name: &str| !name.is_empty() && style.split_whitespace().any(|word| word.eq_ignore_ascii_case(name));
    WEIGHTS.iter().find(|(_, name)| has(name)).map_or(400, |(weight, _)| *weight)
}

fn style(face: &FaceInfo) -> String {
    let nearest = WEIGHTS.iter().min_by_key(|(weight, _)| weight.abs_diff(face.weight.0));
    let slope = match face.style {
        fontdb::Style::Normal => "",
        fontdb::Style::Italic => "Italic",
        fontdb::Style::Oblique => "Oblique",
    };
    let width = match face.stretch {
        Stretch::UltraCondensed => "Ultra-Condensed",
        Stretch::ExtraCondensed => "Extra-Condensed",
        Stretch::Condensed => "Condensed",
        Stretch::SemiCondensed => "Semi-Condensed",
        Stretch::Normal => "",
        Stretch::SemiExpanded => "Semi-Expanded",
        Stretch::Expanded => "Expanded",
        Stretch::ExtraExpanded => "Extra-Expanded",
        Stretch::UltraExpanded => "Ultra-Expanded",
    };
    let words = [nearest.map_or("", |(_, name)| name), slope, width];
    words.into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

fn fonts() -> Vec<Family> {
    let mut all = fontdb::Database::new();
    all.load_system_fonts();
    let mut families: BTreeMap<&str, (bool, BTreeSet<_>)> = BTreeMap::new();
    for face in all.faces() {
        // The first name is the English one. A dot is before those that are for the system alone.
        let Some((name, _)) = face.families.first().filter(|(name, _)| !name.starts_with('.')) else { continue };
        let (is_monospaced, styles) = families.entry(name).or_insert((true, BTreeSet::new()));
        *is_monospaced &= face.monospaced;
        styles.insert((face.stretch != Stretch::Normal, face.weight, face.style != fontdb::Style::Normal, style(face)));
    }
    let mut families: Vec<_> = families
        .into_iter()
        .map(|(name, (is_monospaced, styles))| Family {
            name: name.to_owned(),
            is_monospaced,
            styles: styles.into_iter().map(|(.., style)| style).collect(),
        })
        .collect();
    families.sort_by_cached_key(|family| family.name.to_lowercase());
    families
}

/// The groups of a file of a theme, each with its keys.
type Index = BTreeMap<String, BTreeMap<String, String>>;

fn index(folder: &Path) -> Index {
    let text = fs::read_to_string(folder.join("index.theme")).unwrap_or_default();
    let mut index = Index::new();
    let mut group = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            name.clone_into(&mut group);
        } else if let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) {
            index.entry(group.clone()).or_default().insert(key.trim().into(), value.trim().into());
        }
    }
    index
}

fn said<'a>(index: &'a Index, group: &str, key: &str) -> &'a str {
    index.get(group).and_then(|group| group.get(key)).map_or("", String::as_str)
}

/// The folders of all themes with the names they have there, those of the first folder first. Of two that have what is
/// looked for the first counts.
fn themes(folders: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut themes = Vec::new();
    for entry in folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten() {
        if let (Ok(name), true) = (entry.file_name().into_string(), entry.path().is_dir()) {
            themes.push((name, entry.path()));
        }
    }
    themes
}

fn theme(id: String, index: &Index, samples: Vec<ImageSource>) -> Theme {
    let name = said(index, "Icon Theme", "Name");
    Theme { name: if name.is_empty() { id.clone() } else { name.to_owned() }, id, samples }
}

fn sorted(mut themes: Vec<Theme>) -> Vec<Theme> {
    themes.sort_by_cached_key(|theme| (theme.name.to_lowercase(), theme.id.clone()));
    themes
}

fn gtk(folders: &[PathBuf]) -> Vec<Theme> {
    // These are bundled into GTK itself even when no theme package is installed.
    let mut names = BTreeSet::from(["Adwaita".to_owned(), "HighContrast".to_owned(), "HighContrastInverse".to_owned()]);
    for (id, folder) in themes(folders) {
        if id.starts_with('.') {
            continue;
        }
        if (0..=24).step_by(2).any(|minor| folder.join(format!("gtk-3.{minor}/gtk.css")).is_file()) {
            names.insert(id);
        }
    }
    sorted(names.into_iter().map(|id| Theme { name: id.clone(), id, samples: Vec::new() }).collect())
}

fn icons(folders: &[PathBuf]) -> Vec<Theme> {
    let (mut icons, mut seen) = (Vec::new(), BTreeSet::new());
    for (id, folder) in themes(folders) {
        let index = index(&folder);
        let is_one = !said(&index, "Icon Theme", "Directories").is_empty() && seen.insert(id.clone());
        if !is_one || said(&index, "Icon Theme", "Hidden") == "true" {
            continue;
        }
        let names = ["folder", "text-x-generic", "application-x-executable"];
        let samples = names.iter().filter_map(|name| icon(folders, &folder, &index, name, 4)).map(ImageSource::path);
        icons.push(theme(id, &index, samples.collect()));
    }
    sorted(icons)
}

/// The file of an icon about 48 pixels large, in a theme or in one that it builds on.
fn icon(folders: &[PathBuf], theme: &Path, index: &Index, name: &str, deep: u8) -> Option<PathBuf> {
    let mut places: Vec<_> = said(index, "Icon Theme", "Directories").split(',').map(str::trim).collect();
    places.sort_by_key(|place| {
        let number = |key| said(index, place, key).parse::<i64>().ok();
        ((number("Size").unwrap_or(0) - 48).abs(), number("Scale").unwrap_or(1))
    });
    let files =
        places.iter().flat_map(|place| ["svg", "png"].map(|end| theme.join(place).join(format!("{name}.{end}"))));
    let beneath = || {
        let names = said(index, "Icon Theme", "Inherits").split(',').map(str::trim).filter(|name| !name.is_empty());
        names.take(4).find_map(|parent| {
            let parent = folders.iter().map(|folder| folder.join(parent)).find(|parent| parent.is_dir())?;
            icon(folders, &parent, &self::index(&parent), name, deep.checked_sub(1)?)
        })
    };
    files.into_iter().find(|file| file.is_file()).or_else(beneath)
}

fn cursors(folders: &[PathBuf], size: u32) -> Vec<Theme> {
    let (mut cursors, mut seen) = (Vec::new(), BTreeSet::new());
    for (id, folder) in themes(folders) {
        if !folder.join("cursors").is_dir() || !seen.insert(id.clone()) {
            continue;
        }
        let names = [["default", "left_ptr"], ["pointer", "hand2"], ["text", "xterm"]];
        let sample = |names: &[&str; 2]| names.iter().find_map(|name| cursor(&folder.join("cursors").join(name), size));
        let samples = names.iter().filter_map(sample).collect();
        let index = index(&folder);
        cursors.push(theme(id, &index, samples));
    }
    sorted(cursors)
}

/// The first picture of a cursor, sharp on a display at 2x.
fn cursor(file: &Path, size: u32) -> Option<ImageSource> {
    let images = xcursor::parser::parse_xcursor(&fs::read(file).ok()?)?;
    let image = images.into_iter().min_by_key(|image| image.size.abs_diff(size * 2))?;
    let mut pixels = image.pixels_rgba;
    // The file has blue first, and colours that are multiplied with how much of them is seen.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        let alpha = u32::from(pixel[3]);
        for part in &mut pixel[..3] {
            *part = (u32::from(*part) * 255).checked_div(alpha).unwrap_or(0).min(255) as u8;
        }
    }
    let image = image::RgbaImage::from_raw(image.width, image.height, pixels)?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(ImageSource::bytes(format!("{}@{size}", file.display()), png.into_inner()))
}

/// os-release LOGO is an icon name. Some distributions install it outside the theme tree.
pub(crate) fn distribution_icon(name: &str) -> Option<PathBuf> {
    let folders = theme_folders("icons");
    for folder in &folders {
        for theme in ["hicolor", "Adwaita"] {
            let at = folder.join(theme);
            if let Some(path) = icon(&folders, &at, &index(&at), name, 1) {
                return Some(path);
            }
        }
        for directory in [folder.clone(), folder.with_file_name("pixmaps")] {
            for suffix in ["svg", "png"] {
                let file = directory.join(format!("{name}.{suffix}"));
                if file.is_file() {
                    return Some(file);
                }
            }
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn a_theme_is_found_with_its_name_and_has_what_it_builds_on() {
        let folder = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| {
            let file = folder.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        write(
            "Mine/index.theme",
            "[Icon Theme]\nName = My Icons\nInherits=Base\nDirectories=16,48\n[16]\nSize=16\n[48]\nSize=48\n",
        );
        write("Mine/16/folder.png", "");
        write("Mine/48/folder.svg", "");
        write("Base/index.theme", "[Icon Theme]\nName=Base\nHidden=true\nDirectories=48\n[48]\nSize=48\n");
        write("Base/48/text-x-generic.svg", "");
        write("Points/cursors/default", "");
        // One of the user's that lacks what is looked for does not hide the system's.
        write("own/Mine/cursors.txt", "");
        write("own/Points/index.theme", "[Icon Theme]\nName=Half\n");
        let folders = [folder.path().join("own"), folder.path().join("none"), folder.path().to_owned()];
        let [mine] = &icons(&folders)[..] else { panic!("only one can be chosen") };
        assert_eq!((&*mine.id, &*mine.name), ("Mine", "My Icons"));
        let files = ["Mine/48/folder.svg", "Base/48/text-x-generic.svg"];
        assert_eq!(mine.samples, files.map(|file| ImageSource::path(folder.path().join(file))));
        let [points] = &cursors(&folders, 24)[..] else { panic!("only one has cursors") };
        assert_eq!((&*points.id, &*points.name, points.samples.len()), ("Points", "Points", 0));
    }

    #[test]
    fn only_gtk_three_themes_are_offered_once_alongside_the_builtins() {
        let home = tempfile::tempdir().unwrap();
        let folders = [home.path().join("user"), home.path().join("system")];
        for name in
            ["user/Custom/gtk-3.0", "system/Custom/gtk-3.0", "system/Four/gtk-4.0", "system/Custom-dark/gtk-3.24"]
        {
            let at = home.path().join(name);
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("gtk.css"), "").unwrap();
        }
        let ids = gtk(&folders).into_iter().map(|theme| theme.id).collect::<Vec<_>>();
        assert_eq!(ids, ["Adwaita", "Custom", "Custom-dark", "HighContrast", "HighContrastInverse"]);
    }

    #[test]
    fn a_style_has_its_weight() {
        for (style, wanted) in [("", 400), ("Italic", 400), ("Semi-Bold Italic", 600), ("Bold", 700)] {
            assert_eq!(weight(style), wanted, "{style}");
        }
    }
}
