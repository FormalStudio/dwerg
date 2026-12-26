//! The page of the fingerprints, with a reader that does what the test says.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

mod fprintd;

use std::{
    fs,
    rc::Rc,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use dwerg_settings::Page;
use dwerg_settings_app::{AddFinger, Model, News, View};
use fprintd::Fprintd;
use nd::{
    components::{
        Alert, AlertResponse, ContextMenu, Menu, OpenDialog, SaveDialog,
        services::{AlertCallback, Chrome, ChromeServices, OpenCallback, SaveCallback},
    },
    core::{NodeId, WindowId},
    prelude::*,
    test::{SemanticAction, SemanticNode, TestApp, by_test_id, click},
};

const APPLE: &str = "Apple secure enclave fingerprint sensor";
const INDEX: &str = "right-index-finger";
const THUMB: &str = "left-thumb";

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
    fprintd: Fprintd,
    _folder: tempfile::TempDir,
}

impl<'a> Settings<'a> {
    fn open(cx: &'a mut TestApp, fprintd: Fprintd) -> Self {
        // SAFETY: nextest gives each test a process, and nothing in this one reads the environment yet.
        unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &fprintd.address) };
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        fs::write(&file, "").unwrap();
        let (mut model, news) = Model::open(&file, None);
        model.follow_reader();
        let model = cx.new(|_| model);
        let window = dwerg_settings_app::open(cx, model.clone(), Page::Fingerprint);
        let mut settings = Self { cx, window, model, news, fprintd, _folder: folder };
        settings.hear(|news| matches!(news, News::Reader(_)));
        settings
    }

    /// Passes on what the threads say until one of them has said this.
    fn hear(&mut self, is_it: impl Fn(&News) -> bool) {
        let begin = Instant::now();
        loop {
            assert!(begin.elapsed() < Duration::from_secs(20), "nobody says it");
            let Ok(news) = self.news.try_recv() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            let was_it = is_it(&news);
            self.model.update(self.cx, |model, cx| model.hear(news, cx));
            if was_it {
                break;
            }
        }
        self.cx.run_until_idle();
    }

    fn node(&mut self, id: &str) -> Option<SemanticNode> {
        by_test_id(self.cx, self.window.id(), id)
    }

    fn press(&mut self, id: &str) {
        click(self.cx, self.window.id(), id);
        self.cx.run_until_idle();
    }

    fn add(&mut self, finger: &str) {
        self.cx.dispatch_action(self.window.id(), &AddFinger(finger.to_owned().into()));
        self.cx.run_until_idle();
        self.hear(|news| matches!(news, News::Adding(..)));
    }

    fn words(&mut self) -> String {
        self.node("finger-words").unwrap().name
    }

    /// What the page says after the reader has said this.
    fn after(&mut self, result: &str, is_last: bool) -> String {
        self.fprintd.says(result, is_last);
        self.hear(|news| matches!(news, News::Adding(..)));
        self.words()
    }

    fn after_touch(&mut self, is_there: bool) -> String {
        self.fprintd.touches(is_there);
        self.hear(|news| matches!(news, News::Adding(..)));
        self.words()
    }

    /// Waits until so many requests wait for a password.
    fn waits(&self, requests: u32) {
        let begin = Instant::now();
        while self.fprintd.state().waiting != requests {
            assert!(begin.elapsed() < Duration::from_secs(20), "there are never {requests} that wait for a password");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Waits until others can use the reader.
    fn lets_go(&mut self) {
        let begin = Instant::now();
        while self.fprintd.state().is_claimed {
            assert!(begin.elapsed() < Duration::from_secs(20), "it is still claimed");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn share(&mut self) -> f32 {
        self.model.read(self.cx).adding().unwrap().progress.accepted()
    }
}

#[nd::test]
fn a_finger_is_added_touch_by_touch(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 3, &[]));
    app.add(INDEX);
    assert_eq!(app.fprintd.state().adds.as_deref(), Some(INDEX));
    assert_eq!(app.words(), "Rest your finger on Touch ID.");
    assert_eq!(app.after_touch(true), "Reading…");
    assert_eq!(app.after("enroll-stage-passed", false), "Lift your finger.");
    assert_eq!(app.after_touch(false), "Rest the same finger again.");
    assert!((app.share() - 1. / 3.).abs() < 1e-6);
    assert_eq!(app.after("enroll-finger-not-centered", false), "Center your finger on the reader.");
    assert_eq!(app.after_touch(true), "Reading…");
    assert_eq!(app.after_touch(false), "Center your finger on the reader.", "it stays until something new is known");
    assert!((app.share() - 1. / 3.).abs() < 1e-6, "a touch that was no good takes nothing away");
    for _ in 0..4 {
        app.after("enroll-stage-passed", false);
    }
    assert!((app.share() - 2. / 3.).abs() < 1e-6, "it is whole only once it is saved");
    assert_eq!(app.after("enroll-completed", true), "Fingerprint added.");
    assert!((app.share() - 1.).abs() < 1e-6);
    app.press("finger-leave");
    assert!(app.node("right-index-finger-row").is_some(), "it is on the page");
    assert!(!app.fprintd.state().is_claimed, "others can use the reader");
}

#[nd::test]
fn leaving_the_step_lets_go_of_the_reader(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start("A Reader", 5, &[THUMB]));
    app.add(INDEX);
    assert_eq!(app.words(), "Rest your finger on the fingerprint reader.");
    app.press("finger-leave");
    app.lets_go();
    assert_eq!(app.fprintd.state().adds, None);
    assert!(app.node("right-index-finger-row").is_none());
    // The next one has nothing of the one before.
    app.add(INDEX);
    assert_eq!(app.share(), 0.);
}

#[nd::test]
fn who_is_asked_for_a_password_can_leave(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 5, &[]));
    app.fprintd.state().is_asking = true;
    app.cx.dispatch_action(app.window.id(), &AddFinger(INDEX.into()));
    app.cx.run_until_idle();
    app.waits(1);
    app.press("finger-leave");
    app.lets_go();
    app.fprintd.state().is_asking = false;
    app.waits(0);
    app.add(THUMB);
    assert_eq!(app.words(), "Rest your finger on Touch ID.", "the one before says nothing to this one");
    assert_eq!(app.fprintd.state().adds.as_deref(), Some(THUMB));
}

#[nd::test]
fn a_search_ends_the_step(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 5, &[]));
    app.add(INDEX);
    let search = app.node("search").unwrap().id;
    app.cx.perform(search, &SemanticAction::SetValue("wallpaper".into())).unwrap();
    app.cx.run_until_idle();
    app.lets_go();
    assert!(app.model.read(app.cx).adding().is_none());
}

#[nd::test]
fn a_reader_that_goes_takes_its_page_with_it(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 5, &[THUMB]));
    app.fprintd.state().name.clear();
    app.add(INDEX);
    assert_eq!(app.words(), "The reader isn’t connected.");
    app.press("finger-leave");
    assert!(app.node("no-reader-row").is_some() && app.node("left-thumb-row").is_none());
}

#[nd::test]
fn an_fprintd_that_is_replaced_ends_the_step(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 5, &[]));
    app.add(INDEX);
    app.fprintd.is_replaced();
    app.hear(|news| matches!(news, News::Adding(..)));
    assert_eq!(app.words(), "This fingerprint couldn’t be added. Try again.");
    app.press("finger-again");
    app.hear(|news| matches!(news, News::Adding(..)));
    assert_eq!(app.words(), "Rest your finger on Touch ID.");
}

#[nd::test]
fn each_kind_of_reader_has_its_own_words(cx: &mut TestApp) {
    let fprintd = Fprintd::start("A Reader", 5, &[]);
    fprintd.state().scan = "swipe".into();
    let mut app = Settings::open(cx, fprintd);
    app.add(INDEX);
    assert_eq!(app.words(), "Swipe your finger across the fingerprint reader.");
    assert_eq!(app.after("enroll-swipe-too-short", false), "Move your finger more slowly.");
    assert_eq!(app.after("enroll-stage-passed", false), "Swipe the same finger again.");
    app.press("finger-leave");
    app.lets_go();
    app.fprintd.state().scan = "press".into();
    app.model.read(app.cx).look_for_reader();
    app.add(INDEX);
    assert_eq!(app.after("enroll-too-fast", false), "Hold your finger still a little longer.");
}

#[nd::test]
fn what_stops_somebody_is_said_in_words(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 8, &[THUMB]));
    app.fprintd.state().refuses = true;
    app.add(INDEX);
    assert_eq!(app.words(), "An administrator needs to approve this fingerprint.");
    assert!(!app.fprintd.state().is_claimed);
    app.fprintd.state().refuses = false;
    app.press("finger-again");
    app.hear(|news| matches!(news, News::Adding(..)));
    assert_eq!(app.words(), "Rest your finger on Touch ID.");
    assert_eq!(
        app.after("enroll-data-full", true),
        "Touch ID holds three fingerprints for all accounts together. Remove one first."
    );
    app.press("finger-leave");
    app.fprintd.state().is_in_use = true;
    app.add(INDEX);
    assert_eq!(app.words(), "The reader is in use. Try again.");
    app.fprintd.state().is_in_use = false;
    app.press("finger-again");
    app.hear(|news| matches!(news, News::Adding(..)));
    app.fprintd.ends();
    app.hear(|news| matches!(news, News::Adding(..)));
    assert_eq!(app.words(), "The reader isn’t connected.");
}

#[nd::test]
fn an_account_without_a_finger_is_told_of_a_reader_that_others_fill(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 8, &[]));
    app.fprintd.state().refuses = true;
    app.add(INDEX);
    assert_eq!(app.words(), "Enter your password to add a fingerprint.", "the first one needs no administrator");
    app.fprintd.state().refuses = false;
    app.press("finger-again");
    app.hear(|news| matches!(news, News::Adding(..)));
    assert_eq!(
        app.after("enroll-data-full", true),
        "Touch ID holds three fingerprints for all accounts together. Ask an administrator for help."
    );
}

#[nd::test]
fn a_finger_is_removed_after_a_yes(cx: &mut TestApp) {
    cx.set_global(Chrome(Rc::new(Yes)));
    let mut app = Settings::open(cx, Fprintd::start(APPLE, 8, &[THUMB, INDEX]));
    app.fprintd.state().is_in_use = true;
    app.press("remove-left-thumb");
    app.hear(|news| matches!(news, News::Removed(..)));
    assert!(app.model.read(app.cx).not_removed().is_some());
    app.fprintd.state().is_in_use = false;
    app.fprintd.state().refuses = true;
    app.press("remove-left-thumb");
    app.hear(|news| matches!(news, News::Removed(..)));
    assert!(nd::test::text(app.cx, app.window.id()).contains("Removing this fingerprint wasn’t allowed."));
    app.fprintd.state().refuses = false;
    app.press("remove-left-thumb");
    app.hear(|news| matches!(news, News::Removed(..)));
    assert_eq!(app.fprintd.state().fingers, [INDEX]);
    assert!(app.node("left-thumb-row").is_none() && app.node("right-index-finger-row").is_some());
}

#[nd::test]
fn without_a_reader_there_is_no_such_page(cx: &mut TestApp) {
    let mut app = Settings::open(cx, Fprintd::start("", 0, &[]));
    let named = |app: &mut Settings<'_>, name: &str| nd::test::text(app.cx, app.window.id()).matches(name).count();
    assert_eq!(named(&mut app, "Fingerprint & Password"), 0, "it is not in the list");
    assert!(app.node("no-reader-row").is_some(), "somebody who comes from outside is told");
    app.fprintd.state().name = APPLE.into();
    let model = app.model.clone();
    model.read(app.cx).look_for_reader();
    app.hear(|news| matches!(news, News::Reader(_)));
    assert!(app.node("no-reader-row").is_none() && app.node("add-finger-row").is_some());
    assert_eq!(named(&mut app, "Touch ID & Password"), 1);
}
