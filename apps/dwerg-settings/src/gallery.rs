//! The wallpaper folder is read off the UI thread. NativeDesktop loads the pictures at thumbnail size.

use std::{
    fs,
    path::{Path, PathBuf},
};

use dwerg_settings::PICTURES;
use nd::{components::media::ImageSource, prelude::*};
use toml::Value;

use crate::{
    Model, News,
    control::{Now, Set, check},
    prefs,
};

pub const FOLDER: &str = "appearance.wallpaper-folder";
const BATCH: usize = 24;
const SOURCES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/backgrounds");

#[derive(Default)]
pub struct Gallery {
    builtins: Vec<PathBuf>,
    folder: Option<PathBuf>,
    scan: u64,
    files: Option<Result<Vec<PathBuf>, String>>,
    shown: usize,
}

fn pictures(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(dir) = folders.pop() {
        let entries = match fs::read_dir(&dir) {
            Err(error) if dir == folder => return Err(error),
            Err(_) => continue,
            Ok(entries) => entries,
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            if name.starts_with('.') {
                continue;
            }
            // Include collections like Wallpapers/Light and Wallpapers/Dark without walking a whole home directory.
            if kind.is_dir() && dir == folder {
                folders.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| PICTURES.iter().any(|known| ext.eq_ignore_ascii_case(known)))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

impl Model {
    pub(crate) fn scan_wallpapers(&mut self, open: bool) {
        let folder = self.now(FOLDER).and_then(Value::as_str).map(PathBuf::from);
        if !open && (self.gallery.scan == 0 || self.gallery.folder == folder) {
            return;
        }
        let scan = self.gallery.scan + 1;
        self.gallery.scan = scan;
        self.gallery.folder = folder.clone();
        self.gallery.files = None;
        self.gallery.shown = BATCH;
        let Some(folder) = folder else { return };
        let news = self.writer().news();
        std::thread::spawn(move || {
            let result = pictures(&folder).map_err(|error| error.to_string());
            news.send_blocking(News::Wallpapers(scan, result)).ok();
        });
    }
}

impl Gallery {
    pub fn defaults(&mut self, folder: &Path) {
        // A development build can run from the checkout before the package is installed.
        let folder = if cfg!(debug_assertions) && !folder.is_dir() { Path::new(SOURCES) } else { folder };
        self.builtins = ["loom", "caldera", "strait", "dunes"]
            .into_iter()
            .flat_map(|name| ["light", "dark"].map(|style| folder.join(format!("{name}-{style}.webp"))))
            .filter(|file| file.is_file())
            .collect();
    }

    pub fn loaded(&mut self, scan: u64, files: Result<Vec<PathBuf>, String>) {
        if scan == self.scan {
            self.files = Some(files);
        }
    }

    pub fn sections(
        &self,
        now: &Now<'_>,
        set: &Set,
        model: &Entity<Model>,
        columns: usize,
        cx: &App,
    ) -> Vec<AnyElement> {
        let current = crate::appearance::Backdrop::of(now.key, model.read(cx)).picture;
        let tiles =
            |files: &[PathBuf], builtin| grid(files, builtin, columns, current.as_deref(), now.disabled, set, cx);
        let mut sections = Vec::new();
        if !self.builtins.is_empty() {
            let tiles = tiles(&self.builtins, true);
            sections.push(prefs::group(Some("Dwerg Wallpapers".into())).above(tiles).build(cx));
        }
        let Some(folder) = &self.folder else { return sections };
        let message =
            |line: String| text(line).text_size(px(13.)).text_color(cx.theme().text.secondary).into_any_element();
        let gallery = match &self.files {
            None => message("Loading pictures…".into()),
            Some(Err(error)) => message(format!("Couldn’t open this folder. {error}")),
            Some(Ok(files)) if files.is_empty() => message("No pictures in this folder.".into()),
            Some(Ok(files)) => {
                let tiles = tiles(&files[..self.shown.min(files.len())], false);
                let more = (self.shown < files.len()).then(|| {
                    let model = model.clone();
                    button("more-wallpapers", "Show More").focusable().on_click(move |_: &ClickEvent, _, cx| {
                        model.update(cx, |model, cx| {
                            model.gallery.shown += BATCH;
                            cx.notify();
                        });
                    })
                });
                v_flex().w_full().items_center().gap(px(14.)).child(tiles).children(more).into_any_element()
            }
        };
        let title = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        sections.push(prefs::group(Some(title.into())).above(gallery).build(cx));
        sections
    }
}

fn grid(
    files: &[PathBuf],
    builtin: bool,
    columns: usize,
    selected: Option<&Path>,
    disabled: bool,
    set: &Set,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let tile = |file: &Path| {
        let path = file.to_string_lossy().into_owned();
        let label = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let picked = selected == Some(file);
        let preview = if builtin {
            file.with_file_name("thumbnails").join(file.file_name().unwrap_or_default())
        } else {
            file.to_owned()
        };
        let set = set.clone();
        let key = format!("wallpaper-{builtin}-{path}");
        let button = icon_button(key.clone(), Icon::Image)
            .tooltip(label)
            .checked(picked)
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(move |_: &ClickEvent, _, cx| set(Ok(Some(path.clone().into())), cx));
        let picture = image(ImageSource::file(preview)).still().size_full().rounded(px(8.));
        let mark = div().absolute().bottom(px(6.)).right(px(6.)).child(check(theme.accent, theme.text.on_accent, 20.));
        let face = div()
            .relative()
            .size_full()
            .rounded(px(8.))
            .bg(theme.surface.raised)
            .child(picture)
            .children(picked.then_some(mark));
        let ring = div().absolute().inset_0().rounded(px(12.)).border(px(2.)).border_color(theme.accent);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(92.))
            .children(picked.then_some(ring))
            .child(div().absolute().inset(px(4.)).child(prefs::preview_button(key, button, face).size_full()))
    };
    let rows = files.chunks(columns).map(|row| {
        h_flex()
            .w_full()
            .gap(px(4.))
            .children(row.iter().map(|file| tile(file)))
            .children((row.len()..columns).map(|_| div().flex_1()))
    });
    v_flex().w_full().gap(px(4.)).children(rows).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_collection_and_its_previews_are_independent_of_the_chosen_folder() {
        let root = Path::new(SOURCES);
        let mut gallery = Gallery::default();
        gallery.defaults(root);
        assert_eq!(gallery.builtins.len(), 8);
        let collection = gallery.builtins.clone();
        for file in &collection {
            assert!(root.join("thumbnails").join(file.file_name().unwrap()).is_file());
        }
        gallery.folder = Some("/photos".into());
        gallery.scan = 2;
        gallery.loaded(2, Ok(vec!["/photos/day.jpg".into()]));
        gallery.loaded(1, Err("stale".into()));
        assert!(matches!(gallery.files, Some(Ok(_))));
        assert_eq!(gallery.builtins, collection);
    }
}
