//! The Settings app: a page for each kind of setting, made from the records of `dwerg-settings`. It writes the user's
//! file and nothing else, and sees its own changes the way everybody does, by reading that file.

mod control;
mod model;
mod pages;
mod prefs;
mod row;
mod window;
mod words;
mod writer;

use std::path::{Path, PathBuf};

use dwerg_settings::Page;
pub use model::{Model, News};
use nd::prelude::*;
pub use pages::{PAGES, Place, homes, place};
pub use window::{Find, Leave, Shown, UseDefault, View};

/// Runs the app until its window is closed, first with the page of an id.
pub fn run(file: &Path, kept: Option<PathBuf>, first: Option<&str>) -> nd::Result<()> {
    let (model, news) = Model::open(file, kept);
    let first = first.and_then(pages::page).unwrap_or(Page::Appearance);
    let writer = model.writer();
    let end = Application::new(nd::manifest!()).run(move |cx| {
        let model = cx.new(|_| model);
        follow(&model, news);
        open(cx, model, first);
    });
    // The last change may still be on its way.
    writer.finish();
    end
}

/// Opens the window on a page.
pub fn open(cx: &mut App, model: Entity<Model>, first: Page) -> WindowHandle<View> {
    let options = WindowOptions::main("main")
        .title("Settings")
        .size(size(px(1040.), px(760.)))
        .min_size(size(px(320.), px(400.)));
    window::bind_keys(cx);
    cx.open_window(options, |window, cx| cx.new(|cx| View::new(model, first, window, cx)))
}

/// Tells the model what the other threads say.
fn follow(model: &Entity<Model>, news: async_channel::Receiver<News>) {
    let model = model.clone();
    let next = news.clone();
    nd::system::spawn(async move { next.recv().await }, move |new, cx| {
        let Ok(new) = new else { return };
        model.update(cx, |model, cx| model.hear(new, cx));
        follow(&model, news);
    });
}
