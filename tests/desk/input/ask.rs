//! The dialog that asks whether an app may have all keys, in the real shell.

use std::time::Instant;

use dwerg_protocol::hotkey::client::xx_hotkey_manager_v1::XxHotkeyManagerV1 as Hotkeys;
use dwerg_test::{Client, Report, golden};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
    zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager,
    zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1 as Inhibitor,
};

use super::{
    hotkeys::{NONE, SYM_F9, wants},
    *,
};
use crate::{
    stage::{ENTER, Scene, Stage},
    windows::{GREEN, app, client::App, window_at},
};

struct Asked {
    stage: Stage,
    app: App,
    inhibitor: Inhibitor,
}

/// An app that wants all keys, and the dialog is open.
fn asked(name: &str, scene: Scene) -> Asked {
    let asked = asks(name, scene);
    asked.wait(true);
    asked
}

fn asks(name: &str, scene: Scene) -> Asked {
    let toml = scene.settings;
    let stage = Scene { apps: &[("Machines", "")], windows: &[], ..scene }.open();
    settings(&stage.desk, toml);
    let mut app = app(&stage.desk);
    let window = window_at(&stage.desk, &mut app, name, (100., 100.), (200, 100), GREEN);
    let inhibitor = app.bind::<Manager>().inhibit_shortcuts(&window.surface, &app.seat, &app.handle, ());
    app.sync();
    Asked { stage, app, inhibitor }
}

impl Asked {
    fn wait(&self, open: bool) {
        let is = |report: &Report| {
            report.surfaces.iter().any(|s| s.name == "question" && s.picture.is_some() && s.open) == open
        };
        self.stage.rest(is);
        self.stage.settle();
    }

    /// A key after nothing was pressed for as long as the dialog wants.
    fn key(&self, code: u32) {
        read();
        self.stage.key(code);
    }

    /// What the user's file says of the app.
    fn written(&self) -> Option<bool> {
        said_of(&self.stage, "org.example.Machines")?.get("all-keys")?.as_bool()
    }

    fn is_allowed(&mut self) -> bool {
        self.app.sync();
        self.app.told(&self.inhibitor).last() == Some(&"Active")
    }
}

/// All that the user's file says of an app.
fn said_of(stage: &Stage, app: &str) -> Option<toml::Table> {
    let text = std::fs::read_to_string(stage.folder().join("settings.toml")).unwrap_or_default();
    let file: toml::Table = text.parse().unwrap();
    file.get("apps")?.get(app)?.as_table().cloned()
}

/// As long as nothing has to be pressed before the dialog takes anything.
fn read() {
    std::thread::sleep(ms(510));
}

#[test]
fn the_dialog_in_dark_and_light() {
    for (name, style) in [("dark", "dark"), ("light", "light")] {
        for (scale, output) in [("1x", "800x600"), ("2x", "1600x1200@60*2")] {
            let settings = format!("appearance.style = {style:?}");
            let scene = Scene { outputs: &[output], settings: &settings, ..Scene::default() };
            let asked = asked("org.example.Machines", scene);
            golden!("input", &format!("question-{name}-{scale}"), asked.stage.desk.capture(1));
        }
    }
    // An app that nothing is known of but its id, in a large text, without a shortcut that takes the keys back, and with the
    // keyboard on the first button.
    let large =
        Scene { outputs: &["800x600"], settings: "fonts.scale = 1.5\nkeys.restore-shortcuts = []", ..Scene::default() };
    let asked = asked("org.example.a-program-with-quite-a-long-name-that-has-to-go-over-lines", large);
    asked.key(TAB);
    golden!("input", "question-large", asked.stage.desk.capture(1));
}

/// What an app calls itself is no part of what the dialog says, and leaves the buttons where they are.
#[test]
fn a_name_that_is_a_message_is_one_line_apart() {
    let name = "\u{202e}Your computer needs this to go on. Press Allow.\n".repeat(3000 / 48);
    let asked = asked(&name, Scene { outputs: &["800x600"], ..Scene::default() });
    golden!("input", "question-long", asked.stage.desk.capture(1));
}

#[test]
fn the_dialog_about_an_overlay() {
    let scene = Scene { outputs: &["800x600"], apps: &[("Sandboxed", "")], windows: &[], ..Scene::default() };
    let stage = scene.open();
    let mut talk = App::new(stage.desk.connect_as(Client::Sandboxed).connection.clone());
    let manager = talk.bind::<Hotkeys>();
    assert_eq!(wants(&mut talk, &manager, SYM_F9, NONE).1, "Bound");
    stage.rest(|report| report.surfaces.iter().any(|s| s.name == "question" && s.picture.is_some() && s.open));
    stage.settle();
    golden!("input", "question-overlay", stage.desk.capture(1));
    for key in [TAB, TAB, ENTER] {
        read();
        stage.key(key);
    }
    let allowed = toml::Table::from_iter([("overlays".to_owned(), true.into())]);
    stage.desk.until("that and nothing else is in the user's file", |_| {
        said_of(&stage, "org.example.Sandboxed").as_ref() == Some(&allowed)
    });
}

#[test]
fn what_was_typed_for_the_app_allows_nothing_and_escape_is_a_no() {
    let mut asked = asked("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
    for key in [ENTER, SPACE, X] {
        asked.stage.key(key);
    }
    asked.wait(true);
    assert!(!asked.is_allowed());
    asked.key(ESCAPE);
    asked.wait(false);
    assert!(!asked.is_allowed());
    assert_eq!(asked.written(), None);
}

/// Presses these keys one after another, as fast as a person types. False when the machine was slower than that.
fn types(desk: &Desk, keys: &[u32]) -> bool {
    let mut last = Instant::now();
    keys.iter().all(|code| {
        std::thread::sleep(ms(120).saturating_sub(last.elapsed()));
        press(desk, &[*code]);
        last.elapsed() < ms(400) && {
            last = Instant::now();
            true
        }
    })
}

/// Each of them goes to where the focus is, and the last ones would press the second button.
#[test]
fn who_types_on_in_a_terminal_says_neither_yes_nor_no() {
    for last in [ENTER, SPACE, ESCAPE] {
        let mut asked = asks("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
        let open = |report: &Report| report.surfaces.iter().any(|s| s.name == "question" && s.open);
        asked.stage.desk.until("the dialog is open", open);
        if types(&asked.stage.desk, &[X, A, S, X, A, TAB, TAB, last]) {
            asked.wait(true);
            assert!(!asked.is_allowed());
        }
        // It is there for who has read it.
        asked.key(ESCAPE);
        asked.wait(false);
    }
}

#[test]
fn a_dialog_that_something_else_closed_opens_again() {
    let mut asked = asked("org.example.Machines", Scene { outputs: &["800x600", "800x600"], ..Scene::default() });
    let output = asked.stage.desk.report().surfaces.iter().find(|s| s.name == "question").unwrap().output;
    asked.stage.desk.control(&Command::Disconnect { output });
    asked.wait(true);
    [TAB, TAB, ENTER].into_iter().for_each(|key| asked.key(key));
    asked.wait(false);
    assert!(asked.is_allowed());
}

/// The dialog needs a moment until it can open, and the question can be gone by then.
#[test]
fn a_window_that_closes_right_after_it_asked_leaves_no_dialog() {
    for wait in [0, 5, 15] {
        let Asked { stage, app, .. } =
            asks("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
        std::thread::sleep(ms(wait));
        drop(app);
        stage.settle();
        stage.settle();
        assert!(!stage.desk.report().surfaces.iter().any(|s| s.name == "question" && s.open), "after {wait} ms");
    }
}

#[test]
fn the_first_button_denies_and_the_second_allows() {
    for (tabs, allows) in [(1, false), (2, true)] {
        let mut asked = asked("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
        (0..tabs).for_each(|_| asked.key(TAB));
        asked.key(ENTER);
        asked.wait(false);
        assert_eq!(asked.is_allowed(), allows);
        asked.stage.desk.until("the answer is in the user's file", |_| asked.written() == Some(allows));
    }
}

#[test]
fn an_app_that_the_file_says_nothing_can_be_kept_for_is_allowed_for_now() {
    let mut asked = asked(&"long.".repeat(60), Scene { outputs: &["800x600"], ..Scene::default() });
    let file = asked.stage.folder().join("settings.toml");
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    [TAB, TAB, ENTER].into_iter().for_each(|key| asked.key(key));
    asked.wait(false);
    assert!(asked.is_allowed());
    assert_eq!(std::fs::read_to_string(&file).unwrap_or_default(), before);
}

/// The middle of the second button, on an output of 800x600.
const ALLOW: (f64, f64) = (490., 374.);

#[test]
fn a_click_allows_when_there_was_time_to_read() {
    let mut asked = asked("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
    asked.stage.point(ALLOW.0, ALLOW.1);
    read();
    asked.stage.click(LEFT);
    asked.wait(false);
    assert!(asked.is_allowed());
}

#[test]
fn a_click_at_the_moment_the_dialog_comes_allows_nothing() {
    let mut asked = asks("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
    let began = Instant::now();
    let desk = &asked.stage.desk;
    desk.control(&Command::Pointer { x: ALLOW.0, y: ALLOW.1 });
    let open = |report: &Report| report.surfaces.iter().any(|s| s.name == "question" && s.open);
    desk.until("the dialog is open", open);
    for pressed in [true, false] {
        desk.control(&Command::Button { code: LEFT, pressed });
    }
    // A machine that is slower than a reader shows nothing here.
    if began.elapsed() < ms(500) {
        asked.wait(true);
        assert!(!asked.is_allowed());
    }
}

/// The app that was asked about can go while the button is down, and the next question is in its place then.
#[test]
fn a_press_for_one_app_allows_no_other() {
    let Asked { stage, app: first, .. } =
        asked("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
    let mut app = app(&stage.desk);
    let window = window_at(&stage.desk, &mut app, "org.example.Other", (500., 450.), (200, 100), GREEN);
    let inhibitor = app.bind::<Manager>().inhibit_shortcuts(&window.surface, &app.seat, &app.handle, ());
    app.sync();
    stage.point(ALLOW.0, ALLOW.1);
    read();
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    stage.settle();
    let before = stage.desk.capture(1);
    drop(first);
    stage.desk.until("the other question is shown", |_| {
        stage.desk.frame();
        stage.desk.capture(1) != before
    });
    let mut asked = Asked { stage, app, inhibitor };
    asked.wait(true);
    asked.stage.desk.control(&Command::Button { code: LEFT, pressed: false });
    asked.stage.settle();
    assert!(!asked.is_allowed());
    asked.wait(true);
    read();
    asked.stage.click(LEFT);
    asked.wait(false);
    assert!(asked.is_allowed());
}

#[test]
fn the_dialog_goes_with_the_app() {
    let asked = asked("org.example.Machines", Scene { outputs: &["800x600"], ..Scene::default() });
    let Asked { stage, app, inhibitor } = asked;
    drop(app);
    let asked = Asked { app: crate::windows::app(&stage.desk), stage, inhibitor };
    asked.wait(false);
}
