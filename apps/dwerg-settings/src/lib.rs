//! The Settings app: a page for each kind of setting, made from the records of `dwerg-settings`. It reads back changes to
//! the user's settings file. Local plugins are managed separately in the user's data directory.

mod about;
mod about_data;
mod appearance;
mod bar;
mod battery;
pub mod battery_data;
mod bluetooth;
mod cider;
mod control;
mod displays;
mod fingers;
mod gallery;
mod gestures;
mod headphones;
mod installed;
mod instance;
mod keyboard;
mod machine;
mod model;
mod nearby;
mod network;
mod outputs;
mod pages;
mod plugins;
mod prefs;
mod providers;
mod reader;
mod row;
mod session;
mod shares;
mod shortcuts;
mod sound;
mod strip;
mod updates;
mod window;
mod windows;
mod words;
mod workspaces;
mod writer;

use std::{cell::OnceCell, rc::Rc};

pub use about_data::SystemInfo;
pub use bar::{Pin, Program};
pub use bluetooth::CODE;
use dwerg_settings::{Level, Page, records};
pub use fingers::AddFinger;
pub use headphones::headphone_pictures;
pub use installed::{Family, Installed, Theme};
pub use keyboard::{MoveLayout, RemoveLayout};
pub use machine::{Machine, Request, Voice};
pub use model::{Adding, Model, News};
use nd::prelude::*;
pub use nearby::{Now, Protocol, Sharing};
pub use network::PASSWORD;
pub use outputs::{Mode, Output, Showing};
pub use pages::{PAGES, Place, homes, place, short_title, working};
pub use plugins::Keyring;
pub use reader::{End, Hint, Reader, Step};
pub use shares::{Recorded, Share};
pub use shortcuts::{EditCommand, TakeAway};
pub use strip::MoveItem;
pub use updates::UpdateStatus;
pub use window::printers::{PrintRequest, PrintState};
pub use window::{Choose, Find, Leave, Put, Shown, UseDefault, UseDisplayDefault, View};
pub use windows::{EditRule, MoveRule, RemoveRule, UseDefaultLayout};
pub use writer::Asked;

/// Runs the app until its window is closed, first with a page by its id or at a setting by its key. A window that is open
/// already shows that instead, and what is only in the file opens the file.
///
/// NativeDesktop opens pictures in a second process of this program, which has no home folder and never gets past
/// `run`. So everything that is the app's own happens in there.
pub fn run(first: Option<&str>) -> nd::Result<()> {
    let first = first.map(ToOwned::to_owned);
    let writer = Rc::new(OnceCell::new());
    let started = writer.clone();
    let end = Application::new(nd::manifest!()).run(move |cx| {
        let Some(file) = dwerg_settings::user_file(|name| std::env::var_os(name)) else {
            tracing::error!("there is no home folder, so there are no settings");
            std::process::exit(1);
        };
        if first.as_deref().is_some_and(is_in_the_file) {
            let opened = dwerg_settings::make(&file).map_err(|error| error.to_string());
            if let Err(error) = opened.and_then(|_| nd::system::open_path(&file).map_err(|error| error.to_string())) {
                tracing::error!("{} is not opened: {error}", file.display());
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        let Some(wishes) = instance::begin(first.as_deref()) else { std::process::exit(0) };
        let kept = dwerg_settings::kept_file(|name| std::env::var_os(name));
        let (mut model, news) = Model::open(&file, kept);
        model.load_wallpapers(dwerg_settings::BACKGROUNDS.as_ref());
        started.set(model.writer()).ok();
        model.follow_outputs();
        model.follow_reader();
        model.follow_services();
        model.follow_shares();
        model.follow_nearby();
        let model = cx.new(|_| model);
        follow(&model, news);
        model.update(cx, Model::read_power);
        let window = open(cx, model.clone(), Page::Appearance);
        if let Some(first) = &first {
            window.root().update(cx, |view, cx| view.open(first, cx));
        }
        obey(window, model, wishes);
    });
    // The last change may still be on its way.
    if let Some(writer) = writer.get() {
        writer.finish();
    }
    end
}

/// Opens the window on a page.
pub fn open(cx: &mut App, model: Entity<Model>, first: Page) -> WindowHandle<View> {
    cx.set_global(dwerg_setup_ui::chooser::Helper(Box::new(|| std::process::Command::new("/proc/self/exe"))));
    window::bind_keys(cx);
    fingers::register();
    open_window(cx, model, first)
}

fn open_window(cx: &mut App, model: Entity<Model>, first: Page) -> WindowHandle<View> {
    let options = WindowOptions::main("main")
        .title("Settings")
        .size(size(px(1040.), px(760.)))
        .min_size(size(px(320.), px(400.)));
    cx.open_window(options, |window, cx| cx.new(|cx| View::new(model, first, window, cx)))
}

/// Whether a setting is only in the file.
fn is_in_the_file(key: &str) -> bool {
    records().iter().any(|record| record.key == key && record.about.level == Level::File)
}

/// Shows what other starts of the app ask for.
fn obey(mut window: WindowHandle<View>, model: Entity<Model>, wishes: instance::Wishes) {
    let next = wishes.asked.clone();
    nd::system::spawn(async move { next.recv().await }, move |wish, cx| {
        let Ok(wish) = wish else { return };
        if !cx.window_ids().any(|id| id == window.id()) {
            window = open_window(cx, model.clone(), Page::About);
        }
        if let Some(wish) = wish {
            window.root().update(cx, |view, cx| view.open(&wish, cx));
        }
        cx.activate_window(window.id());
        obey(window, model, wishes);
    });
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
