//! The Settings app: a page for each kind of setting, made from the records of `dwerg-settings`. It writes the user's
//! file and nothing else, and sees its own changes the way everybody does, by reading that file.

mod appearance;
mod control;
mod installed;
mod model;
mod pages;
mod prefs;
mod row;
mod window;
mod words;
mod writer;

use std::{cell::OnceCell, rc::Rc};

use dwerg_settings::Page;
pub use installed::{Family, Installed, Theme};
pub use model::{Model, News};
use nd::prelude::*;
pub use pages::{PAGES, Place, homes, place};
pub use window::{Choose, Find, Leave, Put, Shown, UseDefault, View};

/// Runs the app until its window is closed, first with the page of an id.
///
/// NativeDesktop opens pictures in a second process of this program, which has no home folder and never gets past
/// `run`. So everything that is the app's own happens in there.
pub fn run(first: Option<&str>) -> nd::Result<()> {
    let first = first.and_then(pages::page).unwrap_or(Page::Appearance);
    let writer = Rc::new(OnceCell::new());
    let started = writer.clone();
    let end = Application::new(nd::manifest!()).run(move |cx| {
        let Some(file) = dwerg_settings::user_file(|name| std::env::var_os(name)) else {
            tracing::error!("there is no home folder, so there are no settings");
            std::process::exit(1);
        };
        let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
        let (mut model, news) = Model::open(&file, kept);
        model.load_wallpapers(dwerg_settings::BACKGROUNDS.as_ref());
        started.set(model.writer()).ok();
        let model = cx.new(|_| model);
        follow(&model, news);
        open(cx, model, first);
    });
    // The last change may still be on its way.
    if let Some(writer) = writer.get() {
        writer.finish();
    }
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
