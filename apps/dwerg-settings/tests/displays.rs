//! The page of the displays, with displays that are only told of.

#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

mod yes;

use std::{
    fs,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use dwerg_settings::{Kind, Level, Monitor, Page, Place, Size, Trial, Turn, records};
use dwerg_settings_app::{Asked, Mode, Model, News, Output, Showing, UseDefaultLayout, UseDisplayDefault, View};
use nd::{
    components::services::Chrome,
    prelude::*,
    test::{SemanticNode, TestApp, by_test_id, click},
};
use yes::Yes;

/// So long that no test comes to its end by itself.
const LONG: Duration = Duration::from_secs(600);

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
        let kept = folder.path().join("state/last-settings.toml");
        let (model, news) = Model::open_for(&file, Some(kept), time);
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

    fn snapshot(&self) -> News {
        let started = Instant::now();
        let (settings, mistakes) = dwerg_settings::read_settings(&self.file, None);
        News::Read { started, settings: Box::new(settings), mistakes, read_only: false }
    }

    fn reply(&mut self) -> News {
        loop {
            let news = self.news.recv_blocking().unwrap();
            if matches!(news, News::Written { .. } | News::Arranged(_)) {
                return news;
            }
            self.model.update(self.cx, |model, cx| model.hear(news, cx));
        }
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
fn a_file_that_is_as_before_again_needs_no_answer(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    app.ask();
    fs::write(&app.file, MINE).unwrap();
    app.wait("the question is gone", |app| app.node("display-keep").is_none());
    assert_eq!(app.file(), MINE);
    assert_eq!(app.value("display-mode"), "1920 × 1080");
}

#[nd::test]
fn what_somebody_else_leaves_alone_goes_back(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    let mode = || vec![("mode", Some("1280x720".into()))];
    app.model.update(app.cx, |model, cx| model.arrange(vec![(0, mode()), (1, mode())], true, cx));
    app.wait("it asks", |app| app.node("display-keep").is_some());
    let file = app.file();
    let (mine, theirs) = file.split_at(file.rfind("[[display]]").unwrap());
    fs::write(&app.file, format!("{mine}{}", theirs.replace("1280x720", "1920x1080"))).unwrap();
    app.wait("the first one goes back", |app| !app.file().contains("1280x720"));
    app.wait("the question is gone", |app| app.node("display-keep").is_none());
    assert!(app.file().contains("mode = \"1920x1080\"") && app.file().starts_with(MINE), "{}", app.file());
}

#[nd::test]
fn displays_that_can_not_go_back_wait_for_it(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    app.ask();
    let locked = |app: &Settings<'_>, is_locked| {
        let mut may = fs::metadata(&app.file).unwrap().permissions();
        may.set_readonly(is_locked);
        fs::set_permissions(&app.file, may).unwrap();
    };
    locked(&app, true);
    app.press("display-revert");
    app.wait("it says why", |app| app.text().contains("couldn’t be restored yet: "));
    assert!(app.file().contains("1280x720"));
    locked(&app, false);
    app.wait("it goes back", |app| app.file() == MINE);
    app.wait("the question is gone", |app| app.node("display-keep").is_none());
}

#[nd::test]
fn an_answer_is_for_its_own_question(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    app.ask();
    let id = app.model.update(app.cx, |model, _| model.asks().unwrap().id);
    app.press("display-keep");
    let late = Asked { id, seconds: 3, trouble: None };
    app.model.update(app.cx, |model, cx| model.hear(News::Asks(Some(late)), cx));
    assert!(app.node("display-keep").is_none(), "it was answered");
}

#[nd::test]
fn what_nobody_answered_before_the_end_goes_back_at_the_next_start(cx: &mut TestApp) {
    let folder = tempfile::tempdir().unwrap();
    let [file, kept] = ["settings.toml", "last-settings.toml"].map(|name| folder.path().join(name));
    fs::write(&file, MINE).unwrap();
    let monitors: Vec<_> = two().into_iter().map(|output| output.monitor).collect();
    let mode = [(0, vec![("mode", Some("1280x720".into()))])];
    drop(Trial::start(&file, Some(&kept), &monitors, &mode).unwrap());
    assert_ne!(fs::read_to_string(&file).unwrap(), MINE);
    let (model, _news) = Model::open_for(&file, Some(kept), LONG);
    let _model = cx.new(|_| model);
    let start = Instant::now();
    while fs::read_to_string(&file).unwrap() != MINE {
        assert!(start.elapsed() < Duration::from_secs(5), "it does not go back");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[nd::test]
fn the_only_display_that_is_on_has_its_settings_whatever_the_file_says(cx: &mut TestApp) {
    let off = format!("{MINE}use = \"off\"\n");
    let mut dark = display("Two", "DP-2", 0);
    dark.showing = None;
    for outputs in [vec![display("One", "DP-1", 0)], vec![display("One", "DP-1", 0), dark]] {
        let mut app = Settings::open(cx, &off, outputs, LONG);
        for id in ["display-mode", "display-scale", "display-rate"] {
            assert!(app.node(id).is_some(), "there is no {id}\n{}", app.text());
        }
        cx.run_until_idle();
    }
}

#[nd::test]
fn a_change_of_the_only_display_that_is_refused_says_why(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, vec![display("One", "DP-1", 0)], LONG);
    app.model.update(app.cx, |model, cx| model.hear(News::Arranged(Some("the disk is full".into())), cx));
    app.cx.run_until_idle();
    assert!(app.text().contains("Couldn’t save this change: the disk is full."), "{}", app.text());
}

#[nd::test]
fn the_displays_are_found_by_their_name(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    assert!(app.node("display-row").is_some(), "there is nothing to go to");
    let window = app.window.clone();
    window.root().update(app.cx, |view, cx| view.open("display", cx));
    app.cx.run_until_idle();
    assert_eq!(
        window.root().update(app.cx, |view, _| view.marked().map(ToOwned::to_owned)).as_deref(),
        Some("display")
    );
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

#[nd::test]
fn each_display_can_have_a_layout_of_its_own(cx: &mut TestApp) {
    let mut app = Settings::open(cx, MINE, two(), LONG);
    app.cx.set_global(Chrome(Rc::new(Yes)));
    app.window.root().update(app.cx, |view, cx| view.open("windows", cx));
    app.cx.run_until_idle();
    assert_eq!(app.value("layout-of-1"), "Use Default Layout");
    assert!(app.node("tiling.column-width").is_none());
    app.choose("layout-of-0", 3);
    app.wait_for("layout = \"scrolling\"");
    assert!(app.file().starts_with(MINE), "{}", app.file());
    assert!(app.node("tiling.column-width").is_some(), "there are columns on one of them");
    assert!(app.node("layout-of-0-origin").is_some() && app.node("layout-of-1-origin").is_none());
    app.choose("layout-of-1", 2);
    app.wait_for("layout = \"dwindle\"");
    assert!(app.cx.dispatch_action(app.window.id(), &UseDefaultLayout(1)));
    app.wait("the second one has none", |app| !app.file().contains("dwindle"));
    app.press("reset");
    app.wait("the first one has none either", |app| !app.file().contains("layout"));
    assert!(app.file().contains("scale = 1.5 # large"), "that is of another page: {}", app.file());
}

#[nd::test]
fn a_workspace_has_a_display_of_its_own(cx: &mut TestApp) {
    let text = "[workspaces]\ncount = 3\ndisplays = 'separate'\n[[workspaces.pin]]\nworkspace = 2\noutput = 'Acme Gone'\n\
                [[workspaces.pin]]\nworkspace = 2\noutput = 'DP-1'\n[[workspaces.pin]]\nworkspace = 3\noutput = 'Acme Gone'\n";
    let mut app = Settings::open(cx, text, two(), LONG);
    app.window.root().update(app.cx, |view, cx| view.open("workspaces.pin", cx));
    app.cx.run_until_idle();
    app.press("workspaces.pin");
    app.cx.run_until_idle();
    assert_eq!(app.value("workspace-display-0"), "Primary Display");
    assert_eq!(app.value("workspace-display-1"), "Dell One");
    assert_eq!(app.value("workspace-display-2"), "Acme Gone", "it is not there, and still said");
    app.choose("workspace-display-1", 2);
    app.wait_for("Dell Two");
    assert!(!app.file().contains("DP-1") && app.file().matches("Acme Gone").count() == 2, "{}", app.file());
    app.choose("workspace-display-1", 0);
    app.wait("it is on the primary one", |app| app.file().matches("[[workspaces.pin]]").count() == 1);
    app.choose("workspace-display-2", 1);
    app.wait_for("Dell One");
    assert!(app.file().contains("Acme Gone"), "that one can come back: {}", app.file());
}

#[nd::test]
fn a_display_without_workspaces_leaves_them_to_the_next(cx: &mut TestApp) {
    let text = "[workspaces]\ncount = 1\ndisplays = 'separate'\n[[workspaces.pin]]\nworkspace = 1\noutput = 'DP-1'\n\
                [[workspaces.pin]]\nworkspace = 1\noutput = 'DP-2'\n[[workspaces.pin]]\nworkspace = 1\noutput = 'DP-3'\n\
                [[display]]\nconnector = 'DP-2'\nuse = 'mirror'\n";
    let mut outputs = two();
    outputs[0].showing = None;
    outputs.push(display("Three", "DP-3", 3840));
    let mut app = Settings::open(cx, text, outputs, LONG);
    app.window.root().update(app.cx, |view, cx| view.open("workspaces.pin", cx));
    app.cx.run_until_idle();
    app.press("workspaces.pin");
    app.cx.run_until_idle();
    assert_eq!(app.value("workspace-display-0"), "Dell Three");
}

#[nd::test]
fn a_rule_names_a_display_by_what_it_is(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", two(), LONG);
    app.window.root().update(app.cx, |view, cx| view.open("windows.rule", cx));
    app.cx.run_until_idle();
    app.press("add-rule");
    let node = app.node("rule-app").unwrap();
    app.cx.emit(node.id, TextChanged { text: "foot".into() });
    app.choose("windows.rule.output", 2);
    app.press("keep-rule");
    app.wait_for("output = \"Dell Two\"");
}

#[nd::test]
fn the_profile_chooser_reports_a_missing_helper(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", two(), LONG);
    app.cx.set_global(dwerg_setup_ui::chooser::Helper(Box::new(|| std::process::Command::new("false"))));
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable).unwrap();
    app.choose("display-profile", 2);
    app.wait("profile error", |app| {
        nd::system::run_pending(app.cx);
        app.node("display-profile-row").unwrap().subtree_text().contains("Couldn’t open the file chooser")
    });
}

#[nd::test]
fn a_private_colour_profile_uses_the_helper(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "", two(), LONG);
    let opened = Rc::new(std::cell::Cell::new(false));
    let called = opened.clone();
    app.cx.set_global(dwerg_setup_ui::chooser::Helper(Box::new(move || {
        called.set(true);
        std::process::Command::new("true")
    })));
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable).unwrap();
    // Before the list of installed profiles returns, Add follows Automatic and None.
    app.choose("display-profile", 2);
    app.wait("the profile chooser", |app| {
        nd::system::run_pending(app.cx);
        opened.get()
    });
}

#[nd::test]
fn the_first_display_read_cannot_cover_a_second_choice(cx: &mut TestApp) {
    let mut app = Settings::open(cx, &format!("{MINE}profile = \"/calibrated/Mine.icc\"\n"), two(), LONG);
    app.choose("display-profile", 1);
    let first = app.reply();
    assert!(matches!(first, News::Arranged(None)));
    let snapshot = app.snapshot();
    app.choose("display-profile", 0);
    app.model.update(app.cx, |model, cx| {
        model.hear(first, cx);
        model.hear(snapshot, cx);
    });
    app.cx.run_until_idle();
    assert_eq!(app.value("display-profile"), "Automatic");
    assert!(matches!(app.reply(), News::Arranged(None)));
}

#[nd::test]
fn a_late_read_of_the_previous_profile_cannot_change_the_new_selection(cx: &mut TestApp) {
    let mut app = Settings::open(cx, &format!("{MINE}profile = \"/calibrated/Mine.icc\"\n"), two(), LONG);
    let previous = app.snapshot();
    app.choose("display-profile", 1);
    let first = app.reply();
    app.model.update(app.cx, |model, cx| {
        model.hear(first, cx);
        model.hear(previous, cx);
    });
    app.cx.run_until_idle();
    assert_eq!(app.value("display-profile"), "None");
}

#[nd::test]
fn a_later_edit_read_before_the_write_reply_is_visible(cx: &mut TestApp) {
    let mut app = Settings::open(cx, &format!("{MINE}profile = \"/calibrated/Mine.icc\"\n"), two(), LONG);
    let previous = app.snapshot();
    app.choose("display-profile", 0);
    let reply = app.reply();
    fs::write(&app.file, format!("{MINE}profile = \"/calibrated/Other.icc\"\n")).unwrap();
    let later = app.snapshot();
    app.model.update(app.cx, |model, cx| {
        model.hear(later, cx);
        model.hear(reply, cx);
        model.hear(previous, cx);
    });
    app.cx.run_until_idle();
    assert_eq!(app.value("display-profile"), "Other");
}

#[nd::test]
fn a_key_read_before_the_write_reply_keeps_the_later_edit(cx: &mut TestApp) {
    let mut app = Settings::open(cx, "[tiling]\ngap = 4.0\n", two(), LONG);
    let key = "tiling.gap";
    let previous = app.snapshot();
    app.model.update(app.cx, |model, cx| model.set(key, Some(8.0.into()), cx));
    let reply = app.reply();
    fs::write(&app.file, "[tiling]\ngap = 9.0\n").unwrap();
    let later = app.snapshot();
    app.model.update(app.cx, |model, cx| {
        model.hear(later, cx);
        model.hear(reply, cx);
        assert_eq!(model.now(key), Some(&9.0.into()));
        model.hear(previous, cx);
        assert_eq!(model.now(key), Some(&9.0.into()));
    });
}

#[nd::test]
fn the_colour_of_a_display_is_written_and_given_back(cx: &mut TestApp) {
    let text = format!("{MINE}profile = \"/calibrated/Mine.icc\"\nwhite-point = 5200\n");
    let mut app = Settings::open(cx, &text, two(), LONG);
    assert_eq!((app.value("display-profile"), app.value("display-white-point")), ("Mine".into(), "5200 K".into()));
    app.choose("display-profile", 1);
    app.wait_for("profile = \"\"");
    assert_eq!(app.value("display-profile"), "None");
    app.choose("display-profile", 0);
    app.wait("the system's counts again", |app| !app.file().contains("profile"));
    assert_eq!(app.value("display-profile"), "Automatic");
    app.choose("display-white-point", 4);
    app.wait_for("white-point = 6500");
    app.press("display-2");
    assert_eq!(app.value("display-white-point"), "Automatic", "the other one has its own");
}
