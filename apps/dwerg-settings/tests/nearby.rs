//! AirDrop and Quick Share on the page of privacy, with a PolyDrop of the test's own.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

#[path = "../../../crates/dwerg-services/tests/polydrop/mod.rs"]
mod polydrop;

use std::{
    fs,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use async_channel::Receiver;
use async_io::block_on;
use dwerg_settings::Page;
use dwerg_settings_app::{Model, News, Now, View, place};
use nd::{
    prelude::*,
    test::{TestApp, by_test_id, click, text},
};
use polydrop::{NAME, PolyDrop, installs};

struct Daemon {
    process: Child,
    address: String,
}

impl Daemon {
    fn start() -> Self {
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address"]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut process = command.stdout(Stdio::piped()).spawn().unwrap();
        let mut address = String::new();
        BufReader::new(process.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Self { process, address: address.trim().to_owned() }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

struct App<'a> {
    cx: &'a mut TestApp,
    model: Entity<Model>,
    news: Receiver<News>,
    window: WindowHandle<View>,
    bus: Daemon,
    file: PathBuf,
    _folder: tempfile::TempDir,
}

impl<'a> App<'a> {
    fn open(cx: &'a mut TestApp, page: Page) -> Self {
        Self::open_with(cx, page, "")
    }

    fn open_with(cx: &'a mut TestApp, page: Page, settings: &str) -> Self {
        let bus = Daemon::start();
        // SAFETY: nextest gives each test a process, and nothing in this one reads the environment yet.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address) };
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(&file, settings).unwrap();
        let (mut model, news) = Model::open(&file, None);
        model.follow_nearby();
        let model = cx.new(|_| model);
        let window = dwerg_settings_app::open(cx, model.clone(), page);
        Self { cx, model, news, window, bus, file, _folder: folder }
    }

    fn polydrop(&self) -> PolyDrop {
        let bus = zbus::connection::Builder::address(&*self.bus.address).unwrap();
        block_on(async { PolyDrop::new(bus.build().await.unwrap()).await })
    }

    /// Takes in the news until PolyDrop does so.
    fn until(&mut self, what: &str, is: impl Fn(&Now, Option<&str>) -> bool) {
        let begin = Instant::now();
        loop {
            assert!(begin.elapsed() < Duration::from_secs(20), "{what} does not come");
            let Ok(news) = self.news.try_recv() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            let is_it = matches!(&news, News::Nearby(now, wrong) if is(now, wrong.as_deref()));
            self.model.update(self.cx, |model, cx| model.hear(news, cx));
            if is_it {
                return self.cx.run_until_idle();
            }
        }
    }

    /// The settings as they are in the file, once every change is there.
    fn saved(&mut self) -> String {
        let begin = Instant::now();
        while !self.model.read(self.cx).is_settled() {
            assert!(begin.elapsed() < Duration::from_secs(20), "the settings are not saved");
            match self.news.try_recv() {
                Ok(news) => self.model.update(self.cx, |model, cx| model.hear(news, cx)),
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        self.cx.run_until_idle();
        fs::read_to_string(&self.file).unwrap()
    }

    fn click(&mut self, id: &str) {
        click(self.cx, self.window.id(), id);
        self.cx.run_until_idle();
    }

    /// Gives the computer another name.
    fn names(&mut self, name: &str) {
        let field = by_test_id(self.cx, self.window.id(), "nearby-name").unwrap();
        self.cx.emit(field.id, TextEditingEnded { text: name.into() });
        self.cx.run_until_idle();
    }

    fn page(&mut self, page: Page) {
        let list = by_test_id(self.cx, self.window.id(), "pages").unwrap();
        self.cx.emit(list.id, SourceSelected { id: place(page).id.into() });
        self.cx.run_until_idle();
    }

    /// What a row says, or nothing where there is none.
    fn said(&mut self, id: &str) -> Option<String> {
        by_test_id(self.cx, self.window.id(), id).map(|node| node.subtree_text())
    }

    fn says(&mut self, id: &str, what: &str) {
        let said = self.said(id).unwrap_or_else(|| panic!("there is no {id}"));
        assert!(said.contains(what), "{said}");
    }
}

#[nd::test]
fn each_protocol_the_name_and_the_folder_are_polydrops_own(cx: &mut TestApp) {
    let mut app = App::open(cx, Page::Privacy);
    let polydrop = app.polydrop();
    block_on(polydrop.is(|mock| mock.is_on = [false, true]));
    block_on(polydrop.runs());
    app.until("PolyDrop", |now, _| matches!(now, Now::Runs(_)));
    assert!(text(app.cx, app.window.id()).contains("Nearby Sharing"));
    // One that cannot run here says why, and has nothing to switch.
    app.says("nearby-airdrop-row", "There is no awdl0.");
    assert!(app.said("nearby-airdrop").is_none());
    app.says("nearby-folder-row", "/home/user/Downloads");
    app.click("nearby-quick-share");
    app.until("the switch", |now, _| matches!(now, Now::Runs(sharing) if !sharing.quick_share.is_on));

    app.names(" Atelier ");
    app.until("the name", |now, wrong| {
        matches!(now, Now::Runs(sharing) if sharing.name == "Atelier") && wrong.is_none()
    });
    assert_eq!(by_test_id(app.cx, app.window.id(), "nearby-name").unwrap().value.as_deref(), Some("Atelier"));
}

#[nd::test]
fn what_polydrop_refuses_is_said_in_its_words(cx: &mut TestApp) {
    let mut app = App::open(cx, Page::Privacy);
    let polydrop = app.polydrop();
    block_on(polydrop.runs());
    app.until("PolyDrop", |now, _| matches!(now, Now::Runs(_)));
    assert!(app.said("nearby-trouble-row").is_none());
    app.names("");
    app.until("a sentence", |_, wrong| wrong.is_some());
    app.says("nearby-trouble-row", "The name is empty.");
    app.says("nearby-airdrop-row", "Apple devices");
}

#[nd::test]
fn a_release_of_another_form_is_named_and_has_no_switches(cx: &mut TestApp) {
    let mut app = App::open(cx, Page::Privacy);
    let polydrop = app.polydrop();
    block_on(polydrop.is(|mock| mock.is_new = true));
    block_on(polydrop.runs());
    app.until("a release that is not known", |now, _| *now == Now::Unsupported);
    app.says("nearby-trouble-row", "This version of PolyDrop is not supported");
    assert!(app.said("nearby-quick-share-row").is_none());
}

#[nd::test]
fn without_polydrop_there_is_no_group(cx: &mut TestApp) {
    let mut app = App::open(cx, Page::Privacy);
    app.until("that there is none", |now, _| *now == Now::Absent);
    assert!(!text(app.cx, app.window.id()).contains("Nearby Sharing"));
}

#[nd::test]
fn its_tile_is_in_the_list_where_polydrop_is_and_keeps_its_place_where_it_is_not(cx: &mut TestApp) {
    let mut app = App::open_with(cx, Page::Bar, "quick-settings.tiles = ['wi-fi', 'nearby', 'bluetooth']\n");
    app.until("that there is none", |now, _| *now == Now::Absent);
    app.says("quick-settings.tiles-row", "2 Tiles");
    app.click("quick-settings.tiles");
    assert!(app.said("tile-nearby-row").is_none());
    app.click("tile-bluetooth-up");
    assert_eq!(app.saved(), "quick-settings.tiles = ['bluetooth', 'nearby', 'wi-fi']\n");

    let polydrop = app.polydrop();
    block_on(polydrop.runs());
    app.until("PolyDrop", |now, _| matches!(now, Now::Runs(_)));
    app.says("tile-nearby-row", "Nearby");
    app.click("back");
    app.says("quick-settings.tiles-row", "3 Tiles");
}

#[nd::test]
fn it_starts_when_its_page_is_shown_and_not_before(cx: &mut TestApp) {
    let folder = tempfile::tempdir().unwrap();
    let installed = installs(folder.path());
    let mut app = App::open(cx, Page::Power);
    app.until("that it rests", |now, _| *now == Now::Rests);
    app.page(Page::Appearance);
    // Whoever follows it takes in what the page wants before it can say any of this.
    let polydrop = app.polydrop();
    block_on(polydrop.runs());
    app.until("PolyDrop", |now, _| matches!(now, Now::Runs(_)));
    block_on(polydrop.bus.release_name(NAME)).unwrap();
    app.until("that it rests again", |now, _| *now == Now::Rests);
    assert!(!installed.is_started());
    app.page(Page::Privacy);
    let begin = Instant::now();
    while !installed.is_started() {
        assert!(begin.elapsed() < Duration::from_secs(20), "nobody starts it");
        std::thread::sleep(Duration::from_millis(5));
    }
    block_on(polydrop.runs());
    app.until("PolyDrop", |now, _| matches!(now, Now::Runs(_)));
    app.says("nearby-quick-share-row", "Android and Windows devices");
}
