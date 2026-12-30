//! Search keeps the selection. Trove has the keyboard once its window is there.

use std::path::{Path, PathBuf};

use dwerg_ui::gpui::{App, AppContext, Bounds, Context, KeyDownEvent, Pixels};
use nd_adwaita::Glyph;
use nd_icons::Icon;
use nd_system::file_preview::{self, Event, Request};

use super::{Results, more::Row};
use crate::{
    search::Search,
    surface::{Origin, Surface},
};

#[derive(Default)]
pub(super) struct Preview {
    pub surface: Option<Surface>,
    pub place: Option<Bounds<Pixels>>,
    origin: Option<Origin>,
    open: bool,
    turn: u64,
    files: Vec<PathBuf>,
    index: usize,
}

impl Preview {
    pub(super) fn place(&mut self, bounds: Option<Bounds<Pixels>>, cx: &App) {
        if self.place == bounds {
            return;
        }
        self.place = bounds;
        if let Some(surface) = &self.surface {
            surface.prepare_file(bounds, cx);
        }
        if let Some(origin) = &self.origin {
            origin.place(bounds);
        }
    }

    fn close(&mut self) {
        if self.open {
            file_preview::close();
            self.closed();
        }
    }

    fn closed(&mut self) {
        self.turn += 1;
        self.origin = None;
        self.open = false;
        self.files.clear();
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.close();
    }
}

impl Results {
    pub(crate) fn file_surface(&mut self, surface: Surface) {
        self.preview.borrow_mut().surface = Some(surface);
    }

    pub(crate) fn clear_preview(&self, cx: &App) {
        let mut preview = self.preview.borrow_mut();
        preview.close();
        preview.place(None, cx);
    }

    pub(super) fn file_place(
        &self,
        i: usize,
    ) -> impl Fn(Vec<Bounds<Pixels>>, &mut dwerg_ui::gpui::Window, &mut App) + use<> {
        let preview = self.preview.clone();
        let selected = self.navigating && i + self.found.len() == self.selected && self.more[i].file().is_some();
        move |children, _, cx| {
            if selected {
                preview.borrow_mut().place(children.first().copied(), cx);
            }
        }
    }

    pub(super) fn selected_file(&self) -> Option<&Path> {
        self.more.get(self.selected.checked_sub(self.found.len())?)?.file()
    }

    pub(super) fn file_key(&mut self, event: &KeyDownEvent, rtl: bool, cx: &mut Context<Search>) -> bool {
        let key = &event.keystroke;
        if key.modifiers != Default::default() {
            return false;
        }
        let open = self.preview.borrow().open;
        match key.key.as_str() {
            "space" | "escape" if open => {
                if !event.is_held {
                    self.preview.borrow_mut().close();
                }
            }
            "space" if self.navigating && self.selected_file().is_some() => {
                if event.is_held {
                    return true;
                }
                let Some(surface) = self.preview.borrow().surface.clone() else { return false };
                let rows = self.more.iter().filter_map(Row::file);
                let mut preview = self.preview.borrow_mut();
                preview.files = rows.map(PathBuf::from).collect();
                preview.index = self.more[..self.selected - self.found.len()].iter().filter_map(Row::file).count();
                preview.open = true;
                preview.turn += 1;
                let turn = preview.turn;
                drop(preview);
                let search = cx.weak_entity();
                surface.file_token(cx, move |token, cx| {
                    let _ = search.update(cx, |search, cx| {
                        let results = &search.results;
                        if results.preview.borrow().turn != turn {
                            return;
                        }
                        results.send_preview(token, cx);
                    });
                });
            }
            "up" | "down" | "left" | "right" if open => {
                let next = key.key == "down" || key.key == if rtl { "left" } else { "right" };
                let mut preview = self.preview.borrow_mut();
                let n = preview.files.len();
                preview.index = (preview.index + if next { 1 } else { n - 1 }) % n;
                let index = preview.index;
                drop(preview);
                self.follow_file(index, cx);
                self.send_preview(None, cx);
            }
            _ => return false,
        }
        true
    }

    fn follow_file(&mut self, index: usize, cx: &mut Context<Search>) {
        let mut preview = self.preview.borrow_mut();
        let Some(file) = preview.files.get(index) else { return };
        let Some(i) = self.more.iter().position(|row| row.file() == Some(file.as_path())) else { return };
        preview.index = index;
        self.selected = self.found.len() + i;
        cx.notify();
    }

    fn send_preview(&self, activation_token: Option<String>, cx: &mut Context<Search>) {
        let mut preview = self.preview.borrow_mut();
        if let Some(token) = &activation_token
            && let Some(surface) = &preview.surface
        {
            preview.origin = surface.file_origin(token, cx);
            if let Some(origin) = &preview.origin {
                origin.place(preview.place);
            }
        }
        let request = Request { files: preview.files.clone(), index: preview.index, parent: None, activation_token };
        let turn = preview.turn;
        let (send, events) = async_channel::unbounded();
        file_preview::show(request, move |event| {
            let _ = send.try_send(event);
        });
        cx.spawn(async move |search, cx| {
            while let Ok(event) = events.recv().await {
                let heard = search.update(cx, |search, cx| {
                    let results = &mut search.results;
                    if results.preview.borrow().turn != turn {
                        return;
                    }
                    match event {
                        Event::Moved(index) => results.follow_file(index, cx),
                        Event::Closed | Event::NoViewer => results.preview.borrow_mut().closed(),
                    }
                });
                if heard.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn find_files(&mut self, text: &str, cx: &mut Context<Search>) {
        self.clear_preview(cx);
        self.listing = None;
        let Some((folder, prefix)) = directory(text) else { return };
        let read = cx.background_spawn(async move { files(&folder, &prefix) });
        let query = text.to_owned();
        self.listing = Some(cx.spawn(async move |search, cx| {
            let paths = read.await;
            let _ = search.update(cx, |search, cx| {
                if search.field().read(cx).text() != query {
                    return;
                }
                let both = search.results.has_both_sections();
                search.results.more.extend(paths.into_iter().map(Row::from_file));
                if both != search.results.has_both_sections() {
                    search.measure(cx);
                }
                cx.notify();
            });
        }));
    }
}

pub(super) fn symbol(path: &Path) -> Glyph {
    let kind = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    match kind.as_str() {
        "avif" | "heic" | "jpeg" | "jpg" | "png" | "webp" | "svg" | "gif" | "jxl" => {
            Glyph::symbolic(Icon::Image, "image-x-generic-symbolic")
        }
        "flac" | "mp3" | "m4a" | "ogg" | "wav" => Glyph::symbolic(Icon::Music, "audio-x-generic-symbolic"),
        "mp4" | "mkv" | "mov" | "webm" => Glyph::symbolic(Icon::Video, "video-x-generic-symbolic"),
        "zip" | "tar" | "gz" | "xz" | "7z" => Glyph::symbolic(Icon::Archive, "package-x-generic-symbolic"),
        _ => Glyph::symbolic(Icon::FileText, "text-x-generic-symbolic"),
    }
}

fn directory(text: &str) -> Option<(PathBuf, String)> {
    let (parent, name) = text.rsplit_once('/')?;
    let folder = if text.starts_with('/') {
        PathBuf::from(format!("{parent}/"))
    } else if text.starts_with("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(parent.trim_start_matches('~').trim_start_matches('/'))
    } else {
        return None;
    };
    Some((folder, name.to_lowercase()))
}

fn files(folder: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(items) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<_> = items
        .take(10_000)
        .flatten()
        .filter(|item| {
            let name = item.file_name().to_string_lossy().to_lowercase();
            name.starts_with(prefix) && (prefix.starts_with('.') || !name.starts_with('.'))
        })
        .map(|item| item.path())
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_results_keep_the_original_paths_in_selection_order() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        for name in ["Notes b", "Notes a", "Other", ".private"] {
            std::fs::write(folder.path().join(name), "")?;
        }
        let query = format!("{}/note", folder.path().display());
        let Some((parent, prefix)) = directory(&query) else { panic!("absolute path") };
        let rows = files(&parent, &prefix);
        assert_eq!(rows, [parent.join("Notes a"), parent.join("Notes b")]);
        assert_eq!(files(&parent, "").len(), 3);
        assert!(directory("an ordinary query").is_none());
        Ok(())
    }
}
