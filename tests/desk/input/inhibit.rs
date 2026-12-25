//! Apps that want all keys for themselves: the question, the answer, and the way back.

use dwerg_protocol::client::dwerg_desktop_v1::{Answer, DwergDesktopV1};
use dwerg_test::{Client, Role};
use wayland_client::Proxy as _;
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
    zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager,
    zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1 as Inhibitor,
};

use super::*;
use crate::windows::{
    GREEN, app,
    client::{App, Window},
    shell, window_at,
};

pub struct Follower {
    app: App,
    desktop: DwergDesktopV1,
}

/// A shell that has the model.
pub fn follower(desk: &Desk) -> Follower {
    let mut app = shell(desk);
    let desktop = app.shell.as_ref().unwrap().get_desktop(&app.handle, ());
    app.sync();
    Follower { app, desktop }
}

impl Follower {
    /// What it was told of questions since the last time: the serial and the app of one, or the serial of one that is gone.
    pub fn asked(&mut self) -> Vec<(u32, Option<String>)> {
        self.app.sync();
        let of = |event: &str| {
            let after = |name: &str| event.split(&format!("{name}: ")).nth(1)?.split([',', ' ', '}']).next();
            let serial = after("serial")?.parse().unwrap();
            match event.split(' ').next()? {
                "Question" => Some((serial, Some(after("app_id")?.trim_matches('"').to_owned()))),
                "QuestionGone" => Some((serial, None)),
                _ => None,
            }
        };
        let asked = self.app.told(&self.desktop).into_iter().filter_map(of).collect();
        self.app.forget();
        asked
    }

    pub fn answer(&mut self, serial: u32, answer: Answer) {
        self.desktop.answer(serial, answer);
        self.app.sync();
    }
}

pub fn wants_all(app: &mut App, window: &Window) -> Inhibitor {
    let inhibitor = app.bind::<Manager>().inhibit_shortcuts(&window.surface, &app.seat, &app.handle, ());
    app.sync();
    inhibitor
}

pub fn open(desk: &Desk, app: &mut App, name: &str) -> Window {
    window_at(desk, app, name, (100., 100.), (100, 100), GREEN)
}

fn close(app: &mut App, window: Window) {
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
}

/// Whether the app was told last that it has all keys.
fn has_all(app: &mut App, inhibitor: &Inhibitor) -> bool {
    app.sync();
    app.told(inhibitor).last() == Some(&"Active")
}

pub fn ask(serial: u32, app: &str) -> Vec<(u32, Option<String>)> {
    vec![(serial, Some(app.into()))]
}

/// The keys that went down in the app.
pub fn typed(desk: &Desk, app: &mut App, keys: &[u32]) -> Vec<u32> {
    app.sync();
    app.forget();
    press(desk, keys);
    app.sync();
    let down =
        app.told(&app.keyboard).into_iter().filter(|event| event.starts_with("Key ") && event.contains("Pressed"));
    down.map(|event| event.split("key: ").nth(1).unwrap().split([',', ' ']).next().unwrap().parse().unwrap()).collect()
}

#[test]
fn an_app_that_the_user_allows_gets_all_keys_until_they_are_taken_back() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.Machine"));
    done(&desk);
    assert!(!has_all(&mut app, &inhibitor));
    press(&desk, &[SUPER, SPACE]);
    assert_eq!(done(&desk), ["input-next"], "nobody has said yes");

    shell.answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));
    assert_eq!(typed(&desk, &mut app, &[SUPER, SPACE]), [SUPER, SPACE]);
    assert_eq!(typed(&desk, &mut app, &[SUPER]), [SUPER]);
    assert_eq!(done(&desk), [""; 0]);

    assert_eq!(typed(&desk, &mut app, &[SUPER, ESCAPE]), [SUPER]);
    assert_eq!(done(&desk), ["restore-shortcuts"]);
    assert_eq!(app.told(&inhibitor), ["Inactive"]);
    press(&desk, &[SUPER, SPACE]);
    assert_eq!(done(&desk), ["input-next"]);

    // Neither the same key nor another window of its own gives them to it again.
    press(&desk, &[SUPER, ESCAPE]);
    let own = open(&desk, &mut app, "org.example.Machine");
    close(&mut app, own);
    press(&desk, &[SUPER, SPACE]);
    assert_eq!(done(&desk), ["restore-shortcuts", "input-next"]);
    let mut again = crate::windows::app(&desk);
    let own = open(&desk, &mut again, "org.example.Machine");
    close(&mut again, own);
    assert!(!has_all(&mut app, &inhibitor), "nor does another connection of it");
    for name in ["org.example.Else", "org.example.Machine"] {
        window.toplevel.set_app_id(name.into());
        window.surface.commit();
        assert!(!has_all(&mut app, &inhibitor), "nor another name");
    }

    // Who goes to another app and comes back wants to go on.
    let mut other = crate::windows::app(&desk);
    let window = open(&desk, &mut other, "org.example.Other");
    close(&mut other, window);
    assert!(has_all(&mut app, &inhibitor));
    assert_eq!(shell.asked(), []);
}

#[test]
fn the_question_names_the_shortcut_as_it_is_set() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    for (keys, named) in [("", "Super+Escape"), ("[\"Ctrl+Alt+q\", \"Super+Escape\"]", "Ctrl+Alt+q"), ("[]", "")] {
        let toml = if keys.is_empty() { String::new() } else { format!("keys.restore-shortcuts = {keys}") };
        settings(&desk, &toml);
        let window = open(&desk, &mut app, &format!("org.example.For{}", named.len()));
        wants_all(&mut app, &window);
        shell.app.sync();
        let told = shell.app.last(&shell.desktop, "Question").unwrap();
        assert!(told.contains(&format!("way_back: \"{named}\"")), "{told}");
        close(&mut app, window);
    }
}

#[test]
fn an_app_is_asked_about_once_whatever_it_does_and_whatever_was_said() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let first = open(&desk, &mut app, "org.example.Machine");
    let one = wants_all(&mut app, &first);
    let second = open(&desk, &mut app, "org.example.Machine");
    let mut two = wants_all(&mut app, &second);
    assert_eq!(shell.asked(), ask(1, "org.example.Machine"));
    // Neither a no nor another question's answer lets it.
    shell.answer(7, Answer::Allow);
    shell.answer(0, Answer::Allow);
    assert!(!has_all(&mut app, &two));
    shell.answer(1, Answer::Deny);
    shell.answer(1, Answer::Allow);
    for _ in 0..5 {
        two.destroy();
        app.sync();
        two = wants_all(&mut app, &second);
    }
    assert!(!has_all(&mut app, &one) && !has_all(&mut app, &two));
    assert_eq!(shell.asked(), []);
}

#[test]
fn a_question_is_gone_with_the_wish_and_with_the_app_and_the_next_one_comes() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let [mut first, mut second, mut third] = [app(&desk), app(&desk), app(&desk)];
    let window = open(&desk, &mut first, "org.example.First");
    let wish = wants_all(&mut first, &window);
    let window = open(&desk, &mut second, "org.example.Second");
    let inhibitor = wants_all(&mut second, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.First"), "one at a time");
    wish.destroy();
    first.sync();
    assert_eq!(shell.asked(), [(1, None), (2, Some("org.example.Second".into()))]);
    // An answer that crossed it is for nobody.
    shell.answer(1, Answer::Allow);
    assert!(!has_all(&mut second, &inhibitor));
    let window = open(&desk, &mut third, "org.example.Third");
    wants_all(&mut third, &window);
    drop(second);
    third.sync();
    assert_eq!(shell.asked(), [(2, None), (3, Some("org.example.Third".into()))]);
    drop(third);
    first.sync();
    assert_eq!(shell.asked(), [(3, None)]);
}

#[test]
fn an_app_that_always_wants_something_else_is_asked_about_three_times() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    for name in ["org.example.Machine", "org.example.Machine", "one", "two", "three"] {
        window.toplevel.set_app_id(name.into());
        window.surface.commit();
        wants_all(&mut app, &window).destroy();
        app.sync();
    }
    let asked = shell.asked();
    assert_eq!(asked.iter().filter(|(_, app)| app.is_some()).count(), 3, "{asked:?}");
}

#[test]
fn an_app_that_connects_again_and_again_is_asked_about_three_times_in_a_while() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut asks = |times: u32| {
        for _ in 0..times {
            let mut app = app(&desk);
            let window = open(&desk, &mut app, "");
            wants_all(&mut app, &window);
        }
        shell.asked().iter().filter(|(_, app)| app.is_some()).count()
    };
    assert_eq!(asks(5), 3);
    desk.advance(ms(599_000));
    assert_eq!(asks(1), 0);
    desk.advance(ms(2000));
    assert_eq!(asks(5), 3);
}

#[test]
fn a_shell_that_comes_later_gets_the_open_question_after_the_desktop() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    for _ in 0..2 {
        let mut shell = follower(&desk);
        let told: Vec<_> = shell.app.order(&[shell.desktop.id()]);
        assert_eq!(told[told.len() - 2..], ["Done", "Question"]);
        assert_eq!(shell.asked(), ask(1, "org.example.Machine"));
    }
    follower(&desk).answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));
    assert_eq!(follower(&desk).asked(), []);
}

#[test]
fn a_sandbox_says_which_app_it_is_and_one_without_a_name_is_allowed_while_it_is_there() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut boxed = App::new(desk.connect_as(Client::Sandboxed).connection.clone());
    let window = open(&desk, &mut boxed, "org.example.Trusted");
    let _ = wants_all(&mut boxed, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.Sandboxed"));
    shell.answer(1, Answer::Deny);

    let mut nameless = app(&desk);
    let window = open(&desk, &mut nameless, "");
    let inhibitor = wants_all(&mut nameless, &window);
    assert_eq!(shell.asked(), ask(2, ""));
    shell.answer(2, Answer::Allow);
    assert!(has_all(&mut nameless, &inhibitor));
    let mut other = app(&desk);
    let window = open(&desk, &mut other, "");
    let inhibitor = wants_all(&mut other, &window);
    assert_eq!(shell.asked(), ask(3, ""), "it is not the one that was allowed");
    assert!(!has_all(&mut other, &inhibitor));
}

#[test]
fn the_settings_answer_before_anybody_is_asked() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let allowed = |yes: bool| settings(&desk, &format!("[apps.\"org.example.Machine\"]\nall-keys = {yes}"));
    allowed(true);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    assert!(has_all(&mut app, &inhibitor));
    allowed(false);
    assert!(!has_all(&mut app, &inhibitor));
    assert_eq!(typed(&desk, &mut app, &[SUPER, SPACE]), [0; 0]);
    assert_eq!(shell.asked(), []);
}

/// While something of the shell's has the keyboard the app has no keys at all.
#[test]
fn the_app_gives_its_keys_up_while_a_dialog_is_open() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));
    let dialog = shell.app.part(Role::Dialog, "question", None, (100, 100));
    shell.app.fill(&dialog, (100, 100), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    shell.app.sync();
    assert!(!has_all(&mut app, &inhibitor));
    dialog.role.close();
    shell.app.sync();
    assert!(has_all(&mut app, &inhibitor));
}
