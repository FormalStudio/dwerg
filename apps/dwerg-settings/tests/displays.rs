//! The page of the displays, with displays that are only told of.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

use std::{
    fs,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use dwerg_settings::{Kind, Level, Monitor, Page, Place, Size, Turn, records};
use dwerg_settings_app::{Mode, Model, News, Output, Showing, UseDisplayDefault, View};
use nd::{
    components::{
        Alert, AlertResponse, ContextMenu, Menu, OpenDialog, SaveDialog,
        services::{AlertCallback, Chrome, ChromeServices, OpenCallback, SaveCallback},
    },
    core::{NodeId, WindowId},
    prelude::*,
    test::{SemanticNode, TestApp, by_test_id, click},
};

/// So long that no test comes to its end by itself.
const LONG: Duration = Duration::from_secs(600);

/// Somebody who says yes to whatever is asked.
struct Yes;

impl ChromeServices for Yes {
    fn set_menus(&self, _: &mut App, _: Vec<Menu>) {}
    fn show_context_menu(&self, _: &mut App, _: WindowId, _: NodeId, _: f32, _: f32, _: ContextMenu) {}
    fn alert(&self, cx: &mut App, _: WindowId, _: Alert, done: AlertCallback) {
        done(AlertResponse::Button(0), cx);
    }
    fn open_dialog(&self, _: &mut App, _: WindowId, _: OpenDialog, _: OpenCallback) {}
    fn save_dialog(&self, _: &mut App, _: WindowId, _: SaveDialog, _: SaveCallback) {}
}

struct Settings<'a> {
    cx: &'a mut TestApp,
    window: WindowHandle<View>,
    model: Entity<Model>,
    news: Receiver<News>,
    file: PathBuf,
    _folder: tempfile::TempDir,
}

fn mode(width: u16, height: u16, rate: u32, is_preferred: bool) -> Mode {
    Mode { size: Size { width, height }, rate, is_preferred }
}

fn display(model: &str, connector: &str, x: i32) -> Output {
    let modes = vec![mode(1920, 1080, 60_000, true), mode(1920, 1080, 144_000, false), mode(1280, 720, 60_000, false)];
    let showing = Showing { mode: Some(modes[0]), place: Place(x, 0), turn: Turn::Normal, scale: 1., varies: true };
    let monitor = Monitor { make: "Dell".into(), model: model.into(), serial: "1".into(), connector: connector.into() };
    Output { monitor, modes, showing: Some(showing) }
}

fn two() -> Vec<Output> {
    vec![display("One", "DP-1", 0), display("Two", "DP-2", 1920)]
}

impl<'a> Settings<'a> {
    fn open(cx: &'a mut TestApp, text: &str, outputs: Vec<Output>, time: Duration) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let (model, news) = Model::open_for(&file, None, time);
        let model = cx.new(|_| model);
        let window = dwerg_settings_app::open(cx, model.clone(), Page::Displays);
        model.update(cx, |model, cx| model.hear(News::Outputs(outputs), cx));
        cx.run_until_idle();
        Self { cx, window, model, news, file, _folder: folder }
    }

    fn node(&mut self, id: &str) -> Option<SemanticNode> {
        by_test_id(self.cx, self.window.id(), id)
    }

    /// What a list says.
    fn value(&mut self, id: &str) -> String {
        self.node(id).and_then(|node| node.value).unwrap_or_else(|| panic!("nothing is picked in {id}"))
    }

    fn text(&mut self) -> String {
        nd::test::text(self.cx, self.window.id())
    }

    fn press(&mut self, id: &str) {
        click(self.cx, self.window.id(), id);
    }

    fn choose(&mut self, id: &str, index: usize) {
        let node = self.node(id).unwrap_or_else(|| panic!("there is no {id}"));
        self.cx.emit(node.id, SelectChanged { index });
        self.cx.run_until_idle();
    }

    fn wait(&mut self, what: &str, is: impl Fn(&mut Self) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            while let Ok(news) = self.news.try_recv() {
                self.model.update(self.cx, |model, cx| model.hear(news, cx));
            }
            self.cx.run_until_idle();
            if is(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never: {what}\n{}\n{}", self.file(), self.text());
    }

    fn file(&self) -> String {
        fs::read_to_string(&self.file).unwrap()
    }

    fn wait_for(&mut self, text: &str) {
        self.wait(text, |this| this.file().contains(text));
    }

    /// Asks for 1280 × 720 on the first display, and waits until it is written.
    fn ask(&mut self) {
        self.choose("display-mode", 2);
        self.press("apply-displays");
        self.wait("it asks", |this| this.node("display-keep").is_some());
        self.wait_for("mode = \"1280x720\"");
    }
}

const MINE: &str = "# mine\n[[display]]\nmake = \"Dell\"\nmodel = \"One\"\nserial = \"1\"\nscale = 1.5 # large\n";

#[nd::test]
fn every_setting_of_a_display_is_on_its_page(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", two(), LONG);
    let record = records().iter().find(|record| record.key == "display").unwrap();
    let Kind::List(form) = &record.form.kind else { panic!() };
    let Kind::Table(fields) = &form.kind else { panic!() };
    for field in fields
        .iter()
        .filter(|field| field.about.is_some_and(|about| about.level == Level::Shown && about.page == Page::Displays))
    {
        // Where it is has the picture of all of them, and the list of sides.
        let id = if field.name == "place" { "display-position" } else { &format!("display-{}", field.name) };
        assert!(app.node(id).is_some(), "there is no {id}\n{}", app.text());
    }
}

#[nd::test]
fn a_scale_is_written_at_once_and_a_resolution_asks(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    assert_eq!(app.value("display-scale"), "150%");
    app.choose("display-scale", 5);
    app.wait_for("scale = 2.0 # large");
    assert!(app.node("display-keep").is_none(), "nothing of that is dark");

    app.choose("display-mode", 2);
    assert!(!app.file().contains("mode ="), "it is only noted");
    assert_eq!(app.value("display-mode"), "1280 × 720");
    app.press("cancel-displays");
    assert_eq!(app.value("display-mode"), "1920 × 1080");
    assert!(app.node("apply-displays").is_none());

    app.ask();
    assert!(app.text().contains("Your previous settings will return in"), "{}", app.text());
    app.press("display-keep");
    app.wait("the question is gone", |app| app.node("display-keep").is_none());
    assert!(app.file().contains("mode = \"1280x720\"") && app.file().starts_with("# mine"), "{}", app.file());
}

#[nd::test]
fn without_an_answer_the_file_is_what_it_was(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), Duration::from_millis(300));
    app.ask();
    app.wait("it goes back", |app| app.file() == MINE);
    app.wait("the question is gone", |app| app.node("display-keep").is_none());
}

#[nd::test]
fn revert_does_not_wait(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    app.ask();
    app.press("display-revert");
    app.wait("it goes back", |app| app.file() == MINE);
}

#[nd::test]
fn what_somebody_else_writes_meanwhile_stays(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), Duration::from_secs(2));
    app.ask();
    app.wait("the app has read it", |app| app.value("display-mode") == "1280 × 720");
    std::thread::sleep(Duration::from_millis(300));
    let theirs = app.file().replace("1280x720", "1920x1080");
    fs::write(&app.file, &theirs).unwrap();
    app.wait("the question is gone", |app| app.node("display-keep").is_none());
    std::thread::sleep(Duration::from_millis(2200));
    app.wait("nothing is left to say", |_| true);
    assert_eq!(app.file(), theirs);
}

#[nd::test]
fn one_is_primary_and_the_others_are_not(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", two(), LONG);
    app.press("display-2");
    app.press("display-primary");
    app.wait_for("primary = true");
    let is_of_two = app.file().split("[[display]]").any(|one| one.contains("Two") && one.contains("primary = true"));
    assert!(is_of_two, "{}", app.file());
    app.press("display-1");
    app.press("display-primary");
    app.wait("the first one is it", |app| {
        let file = app.file();
        file.matches("primary").count() == 1
            && file.split("[[display]]").any(|one| one.contains("One") && one.contains("primary = true"))
    });
}

#[nd::test]
fn a_display_goes_to_another_side(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", two(), LONG);
    assert_eq!(app.value("display-position"), "Left of 2");
    app.choose("display-position", 3);
    app.wait("both have a place", |app| app.file().matches("place = ").count() == 2);
    assert!(app.file().contains("place = [0, 1080]") && app.file().contains("place = [0, 0]"), "{}", app.file());
    app.cx.dispatch_action(app.window.id(), &UseDisplayDefault("place".into()));
    app.wait("none has one", |app| !app.file().contains("place = "));
}

#[nd::test]
fn a_reset_takes_what_is_on_the_page(cx: &mut TestApp) {
    let text = format!("{MINE}mode = \"1280x720\"\nlayout = \"split\"\n");
    let mut app = Settings::open(cx, &text, two(), LONG);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.press("reset");
    app.wait("it asks, for the mode", |app| app.node("display-keep").is_some());
    let file = app.file();
    assert!(file.contains("layout") && !file.contains("mode =") && !file.contains("scale"), "{file}");
}

#[nd::test]
fn the_only_display_has_nothing_to_arrange(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", vec![display("One", "eDP-1", 0)], LONG);
    assert!(app.text().contains("Built-in Display"), "{}", app.text());
    for id in ["arrangement", "display-use", "display-primary", "display-position"] {
        assert!(app.node(id).is_none(), "there is {id}");
    }
}
