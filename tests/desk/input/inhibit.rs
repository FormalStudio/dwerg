//! Apps that want all keys for themselves: the question, the answer, and the way back.

use std::os::fd::AsFd as _;

use dwerg_comp::control::Swipe;
use dwerg_protocol::client::dwerg_desktop_v1::{Answer, DwergDesktopV1};
use dwerg_test::{Client, Role};
use wayland_client::{Connection, Proxy as _};
use wayland_protocols::{
    wp::{
        keyboard_shortcuts_inhibit::zv1::client::{
            zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager,
            zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1 as Inhibitor,
        },
        security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1,
    },
    xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1,
};

use super::*;
use crate::windows::{
    GREEN, app, click,
    client::{App, Part, Window},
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
            let serial = || after("serial")?.parse().ok();
            match event.split(' ').next()? {
                "Question" => Some((serial()?, Some(after("app_id")?.trim_matches('"').to_owned()))),
                "QuestionGone" => Some((serial()?, None)),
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
pub fn has_all(app: &mut App, inhibitor: &Inhibitor) -> bool {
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

    // Nor does a window of another app that is there for a moment.
    let mut other = crate::windows::app(&desk);
    let window = open(&desk, &mut other, "org.example.Other");
    close(&mut other, window);
    assert!(!has_all(&mut app, &inhibitor));

    // Who comes back from another app wants to go on.
    window_at(&desk, &mut other, "org.example.Other", (300., 100.), (100, 100), GREEN);
    assert!(!has_all(&mut app, &inhibitor));
    click(&desk, 150., 150.);
    assert!(has_all(&mut app, &inhibitor));
    assert_eq!(shell.asked(), []);
}

/// The way of the fingers from one column to another is one of the user as well.
#[test]
fn an_app_that_the_user_comes_back_to_with_a_swipe_gets_all_keys_again() {
    let desk = Desk::start(&["640x480@60"]);
    settings(&desk, "tiling.layout = \"scrolling\"");
    let mut shell = follower(&desk);
    let [mut app, mut other] = [app(&desk), app(&desk)];
    let column = |app: &mut App, name: &str| {
        let window = app.bare_window();
        window.toplevel.set_app_id(name.into());
        app.paint(&window.surface, (100, 100), GREEN);
        window.surface.commit();
        app.sync();
        window
    };
    column(&mut other, "org.example.Other");
    let window = column(&mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Allow);
    press(&desk, &[SUPER, ESCAPE]);
    column(&mut other, "org.example.Other");
    column(&mut other, "org.example.Other");
    desk.advance(ms(1000));
    assert!(!has_all(&mut app, &inhibitor));
    app.forget();
    // From the last two of four to the first two.
    desk.swipe(Swipe::Begin { fingers: 3 });
    desk.swipe_by((600., 0.), ms(400));
    desk.swipe(Swipe::End { cancelled: false });
    desk.advance(ms(1000));
    app.sync();
    assert!(app.last(&app.keyboard, "Enter").is_some(), "the focus did not go there");
    assert!(has_all(&mut app, &inhibitor));
}

/// One that makes and destroys its inhibitor all the time can be without one when the keys are pressed.
#[test]
fn the_keys_are_taken_back_from_an_app_that_is_without_an_inhibitor_just_then() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let [mut app, mut other] = [app(&desk), app(&desk)];
    window_at(&desk, &mut other, "org.example.Other", (300., 100.), (100, 100), GREEN);
    let window = open(&desk, &mut app, "org.example.Machine");
    // Nobody has said yes yet, so there is nothing to take back.
    press(&desk, &[SUPER, ESCAPE]);
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));

    inhibitor.destroy();
    app.sync();
    press(&desk, &[SUPER, ESCAPE]);
    let inhibitor = wants_all(&mut app, &window);
    assert!(!has_all(&mut app, &inhibitor));
    done(&desk);
    press(&desk, &[SUPER, SPACE]);
    assert_eq!(done(&desk), ["input-next"]);

    click(&desk, 350., 150.);
    click(&desk, 150., 150.);
    assert!(has_all(&mut app, &inhibitor));
}

/// One that wants the keys back could hand the focus to and fro otherwise.
#[test]
fn an_app_gets_its_keys_back_however_the_user_comes_back_to_it() {
    for (windows, clicks) in [("", true), ("raise = \"never\"", true), ("focus = \"sloppy\"", false)] {
        let desk = Desk::start(&["640x480"]);
        let mut shell = follower(&desk);
        let [mut one, mut other] = [app(&desk), app(&desk)];
        window_at(&desk, &mut other, "org.example.Other", (300., 100.), (100, 100), GREEN);
        let window = open(&desk, &mut one, "org.example.Machine");
        let inhibitor = wants_all(&mut one, &window);
        shell.answer(1, Answer::Allow);
        desk.control(&Command::Settings { toml: format!("windows = {{ {windows} }}") });
        assert!(has_all(&mut one, &inhibitor), "{windows}");
        press(&desk, &[SUPER, ESCAPE]);
        assert!(!has_all(&mut one, &inhibitor), "{windows}");
        for x in [350., 150.] {
            if clicks {
                click(&desk, x, 150.);
            } else {
                desk.control(&Command::Pointer { x, y: 150. });
                desk.advance(ms(100));
            }
        }
        assert!(has_all(&mut one, &inhibitor), "{windows}");
    }
}

#[test]
fn an_app_that_gives_the_focus_away_does_not_get_its_keys_back_with_that() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let [mut app, mut other] = [app(&desk), app(&desk)];
    let beside = window_at(&desk, &mut other, "org.example.Other", (300., 100.), (100, 100), GREEN);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Allow);
    press(&desk, &[SUPER, ESCAPE]);
    let give = |from: &mut App, to: &mut App, window: &Window| {
        let token = from.bind::<XdgActivationV1>().get_activation_token(&from.handle, ());
        token.commit();
        from.sync();
        let token = from.last(&token, "Done").unwrap().split('"').nth(1).unwrap().to_owned();
        to.forget();
        to.bind::<XdgActivationV1>().activate(token, &window.surface);
        to.sync();
        assert!(to.last(&to.keyboard, "Enter").is_some(), "the focus went there");
    };
    give(&mut app, &mut other, &beside);
    give(&mut other, &mut app, &window);
    assert!(!has_all(&mut app, &inhibitor));
}

/// As all apps do that use SDL.
#[test]
fn an_app_that_wants_the_keys_only_while_it_has_the_keyboard_can_be_allowed() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.Machine"));
    app.forget();
    let dialog = dialog(&mut shell.app);
    app.sync();
    assert!(app.last(&app.keyboard, "Leave").is_some());
    inhibitor.destroy();
    app.sync();
    assert_eq!(shell.asked(), [], "it is still open");
    shell.answer(1, Answer::Allow);
    dialog.role.close();
    shell.app.sync();
    app.sync();
    assert!(app.last(&app.keyboard, "Enter").is_some());
    let inhibitor = wants_all(&mut app, &window);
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
fn a_question_is_gone_with_the_window_and_with_the_app_and_the_next_one_comes() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let [mut first, mut second, mut third] = [app(&desk), app(&desk), app(&desk)];
    let window = open(&desk, &mut first, "org.example.First");
    wants_all(&mut first, &window);
    let gone = window;
    let window = open(&desk, &mut second, "org.example.Second");
    let inhibitor = wants_all(&mut second, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.First"), "one at a time");
    close(&mut first, gone);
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
    let mut asked = Vec::new();
    for serial in 1..=4 {
        asked.extend(shell.asked());
        shell.answer(serial, Answer::Deny);
    }
    let names = ["org.example.Machine", "one", "two"];
    assert_eq!(asked, (1..).zip(names.map(|name| Some(name.to_owned()))).collect::<Vec<_>>());
}

/// A terminal can start many, and each is another app for the user.
#[test]
fn what_the_user_has_allowed_does_not_count_and_what_was_denied_does() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    for serial in 1..=5 {
        let mut app = app(&desk);
        let window = open(&desk, &mut app, &format!("org.example.App{serial}"));
        let inhibitor = wants_all(&mut app, &window);
        assert!(shell.asked().contains(&(serial, Some(format!("org.example.App{serial}")))));
        shell.answer(serial, Answer::Allow);
        assert!(has_all(&mut app, &inhibitor));
    }
    // One that calls itself something else after each no is still the same program.
    let mut asks = |name: &str, answer| {
        let mut app = app(&desk);
        let window = open(&desk, &mut app, name);
        wants_all(&mut app, &window);
        let asked = shell.asked().into_iter().find(|(_, app)| app.is_some());
        asked.map(|(serial, _)| shell.answer(serial, answer)).is_some()
    };
    let asked = [("a", Answer::Deny), ("b", Answer::Closed), ("c", Answer::Deny), ("d", Answer::Deny)];
    assert_eq!(asked.map(|(name, answer)| asks(name, answer)), [true, true, true, false]);
}

/// A sandbox that this app makes says it is this one.
fn sandboxed(app: &mut App, name: &str) -> App {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("socket");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    // It is there until this end closes.
    let (open, _end) = std::io::pipe().unwrap();
    let manager: WpSecurityContextManagerV1 = app.bind();
    let context = manager.create_listener(listener.as_fd(), open.as_fd(), &app.handle, ());
    context.set_app_id(name.into());
    context.commit();
    app.sync();
    App::new(Connection::from_socket(std::os::unix::net::UnixStream::connect(&path).unwrap()).unwrap())
}

#[test]
fn a_program_counts_with_the_sandboxes_it_makes_and_other_programs_do_not() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut maker = app(&desk);
    let mut asks = |mut app: App| {
        let window = open(&desk, &mut app, "");
        wants_all(&mut app, &window);
        drop(app);
        shell.asked().iter().filter(|(_, app)| app.is_some()).count()
    };
    let asked: Vec<_> = ["one", "two", "three", "four"].map(|name| asks(sandboxed(&mut maker, name))).into();
    assert_eq!(asked, [1, 1, 1, 0]);
    assert_eq!(asks(app(&desk)), 0, "nor the program itself");
    assert_eq!(asks(App::new(desk.connect_as(Client::Sandboxed).connection.clone())), 1, "one of another program's");
}

#[test]
fn an_app_that_says_the_name_of_a_sandboxed_one_does_not_have_its_answer() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut boxed = App::new(desk.connect_as(Client::Sandboxed).connection.clone());
    let mut claims = app(&desk);
    for (serial, app, vouched) in [(1, &mut boxed, 1), (2, &mut claims, 0)] {
        let window = open(&desk, app, "org.example.Sandboxed");
        let inhibitor = wants_all(app, &window);
        shell.app.sync();
        let told = shell.app.last(&shell.desktop, "Question").unwrap();
        assert!(told.contains(&format!("vouched: {vouched}")), "{told}");
        assert_eq!(shell.asked(), ask(serial, "org.example.Sandboxed"));
        assert!(!has_all(app, &inhibitor));
        shell.answer(serial, Answer::Allow);
        assert!(has_all(app, &inhibitor));
    }
}

#[test]
fn an_app_that_connects_again_and_again_is_asked_about_three_times_in_a_while() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Settings { toml: "power.screensaver-style = 'blank'".into() });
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

#[test]
fn the_settings_come_before_what_the_user_has_answered() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Deny);
    for yes in [true, false] {
        settings(&desk, &format!("[apps.\"org.example.Machine\"]\nall-keys = {yes}"));
        assert_eq!(has_all(&mut app, &inhibitor), yes);
    }
}

/// The app hears of it only when everything of that moment is done.
#[test]
fn a_key_right_after_the_focus_went_elsewhere_is_the_desktops() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let [mut app, mut other] = [app(&desk), app(&desk)];
    window_at(&desk, &mut other, "org.example.Other", (300., 100.), (100, 100), GREEN);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));
    let button = |pressed| Command::Button { code: LEFT, pressed };
    let key = |code, pressed| Command::Key { code, pressed };
    let keys = [key(SUPER, true), key(SPACE, true), key(SPACE, false), key(SUPER, false)];
    let mut all = vec![Command::Pointer { x: 350., y: 150. }, button(true), button(false)];
    all.extend(keys);
    desk.control(&Command::Together(all));
    assert_eq!(done(&desk), ["input-next"]);
}

/// Such a popup leaves the focus with the app.
#[test]
fn over_a_popup_that_types_the_keys_are_the_desktops() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    shell.answer(1, Answer::Allow);
    let picker = shell.app.part(Role::Popup, "emoji-picker", None, (100, 100));
    let _method = picker.role.get_input_method(&shell.app.handle, ());
    shell.app.fill(&picker, (100, 100), GREEN);
    desk.control(&Command::Toggle { name: "emoji-picker".into() });
    assert!(has_all(&mut app, &inhibitor), "it has the focus");
    press(&desk, &[SUPER, SPACE]);
    assert_eq!(done(&desk), ["input-next"]);
}

/// A dialog of the shell's, open.
fn dialog(shell: &mut App) -> Part {
    let dialog = shell.part(Role::Dialog, "question", None, (100, 100));
    shell.fill(&dialog, (100, 100), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    dialog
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
    let dialog = dialog(&mut shell.app);
    assert!(!has_all(&mut app, &inhibitor));
    dialog.role.close();
    shell.app.sync();
    assert!(has_all(&mut app, &inhibitor));
}

#[test]
fn at_the_lock_nothing_is_asked_and_nothing_is_the_apps() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, "org.example.Machine");
    let inhibitor = wants_all(&mut app, &window);
    assert_eq!(shell.asked(), ask(1, "org.example.Machine"));
    desk.control(&Command::Lock(true));
    let mut late = follower(&desk);
    assert_eq!(late.asked(), []);
    desk.control(&Command::Lock(false));
    assert_eq!([shell.asked(), late.asked()], [ask(1, "org.example.Machine"), ask(1, "org.example.Machine")]);
    shell.answer(1, Answer::Allow);
    assert!(has_all(&mut app, &inhibitor));

    desk.control(&Command::Lock(true));
    assert!(!has_all(&mut app, &inhibitor));
    assert_eq!(typed(&desk, &mut app, &[SUPER, SPACE]), [0; 0]);
    desk.control(&Command::Lock(false));
    assert!(has_all(&mut app, &inhibitor), "it has them again");
}
