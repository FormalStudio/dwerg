//! Keys that do something at the lock, the layout it is typed with, and an app that has the pointer to itself.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_shell_v1::Role;
use dwerg_test::{Client, Desk};
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{
    Lifetime, ZwpPointerConstraintsV1,
};

use super::{RED, SUPER, button, key, lock, point, secret, tap};
use crate::windows::{app, client::App, ms, shell, window_at};

/// `KEY_L`, `KEY_Z` and `KEY_SPACE` of `linux/input-event-codes.h`.
const L: u32 = 38;
const Z: u32 = 44;
const SPACE: u32 = 57;

fn with_super(desk: &Desk, code: u32) {
    key(desk, SUPER, true);
    tap(desk, code);
    key(desk, SUPER, false);
}

fn layouts(desk: &Desk, list: &str, per_window: bool) {
    let toml = format!("[keyboard]\nlayouts = [{list}]\nlayout-per-window = {per_window}");
    desk.control(&Command::Settings { toml });
}

/// Which of the layouts an app types with.
fn group(app: &mut App) -> String {
    app.sync();
    let modifiers = app.last(&app.keyboard, "Modifiers").unwrap();
    modifiers.split("group: ").nth(1).unwrap().split([' ', '}']).next().unwrap().to_owned()
}

#[test]
fn space_that_wakes_the_lock_is_not_typed_or_released_into_the_password() {
    let desk = Desk::start(&["640x480"]);
    let toml = "power.screensaver = 4\npower.screensaver-style = 'blank'\npower.screen-off = 60";
    desk.control(&Command::Settings { toml: toml.into() });
    lock(&desk);
    let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
    let part = screen.part(Role::Lock, "", Some(0), (0, 0));
    screen.fill(&part, (640, 480), RED);
    screen.sync();
    let mut hears = |code, expected| {
        screen.forget();
        key(&desk, code, true);
        desk.advance(ms(500));
        key(&desk, code, false);
        screen.sync();
        let count = screen.told(&screen.keyboard).iter().filter(|event| event.starts_with("Key {")).count();
        assert_eq!(count, expected, "key {code}");
    };
    let sleep = || {
        desk.control(&Command::Sleeps(true));
        desk.control(&Command::Sleeps(false));
    };
    // A saver, a powered-off display and a wake key delivered just after logind's notice.
    for seconds in [6, 62, 0] {
        if seconds == 0 {
            sleep();
        } else {
            desk.advance(ms(seconds * 1000));
        }
        hears(SPACE, 0);
        hears(SPACE, 2);
    }
    sleep();
    hears(Z, 2);
    hears(SPACE, 2);
    sleep();
    point(&desk, 150., 150.);
    button(&desk, true);
    button(&desk, false);
    hears(SPACE, 2);
    sleep();
    desk.advance(ms(1100));
    hears(SPACE, 2);

    // Input also reopens when logind has not answered in ten seconds.
    desk.control(&Command::Sleeps(true));
    desk.advance(ms(10_100));
    hears(SPACE, 0);
    desk.control(&Command::Sleeps(false));
    hears(SPACE, 2);
}

#[test]
fn the_key_locks_over_whatever_is_open() {
    let desk = Desk::start(&["640x480"]);
    // It never connects, and the session is locked all the same.
    desk.control(&Command::LockProgram(vec!["true".into()]));
    let mut shell = shell(&desk);
    for role in [None, Some(Role::Popup), Some(Role::Dialog)] {
        let part = role.map(|role| {
            let part = shell.part(role, "open", None, (300, 200));
            shell.fill(&part, (300, 200), RED);
            part.role.open();
            part.surface.commit();
            shell.sync();
            part
        });
        with_super(&desk, L);
        assert!(desk.report().locked.0, "{role:?}");
        with_super(&desk, L);
        desk.control(&Command::Lock(false));
        drop(part);
    }
}

#[test]
fn a_command_of_the_users_does_not_run_at_the_lock() {
    let desk = Desk::start(&["640x480"]);
    let made = desk.dir().join("made");
    let command = format!("[[keys.command]]\nshortcut = \"Super+z\"\ncommand = \"touch {}\"", made.display());
    desk.control(&Command::Settings { toml: command });
    lock(&desk);
    with_super(&desk, Z);
    std::thread::sleep(ms(300));
    assert!(!made.exists());
    desk.control(&Command::Lock(false));
    with_super(&desk, Z);
    desk.until("it runs", |_| made.exists());
}

#[test]
fn the_lock_begins_with_the_first_layout_and_leaves_the_sessions_alone() {
    for (per_window, after) in [(false, "2"), (true, "0")] {
        let desk = Desk::start(&["640x480"]);
        layouts(&desk, "\"us\", \"es\", \"gr\"", per_window);
        let mut app = app(&desk);
        secret(&desk, &mut app);
        with_super(&desk, SPACE);
        assert_eq!(group(&mut app), "1");
        lock(&desk);
        let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
        let part = screen.part(Role::Lock, "", Some(0), (0, 0));
        screen.fill(&part, (640, 480), RED);
        assert_eq!(group(&mut screen), "0");
        with_super(&desk, SPACE);
        with_super(&desk, SPACE);
        assert_eq!(group(&mut screen), "2", "it can be changed there");
        window_at(&desk, &mut app, "other", (0., 0.), (100, 100), RED);
        assert_eq!(group(&mut screen), "2", "the layout of another window is not the lock's");
        layouts(&desk, "\"gr\", \"us\", \"es\"", per_window);
        assert_eq!(group(&mut screen), "0", "Greek at its new place");
        desk.control(&Command::Lock(false));
        assert_eq!(group(&mut app), after, "Spanish at its new place, or the first for a window that is new");
    }
}

/// Somebody writes a password and their finger is quicker. The rest of it is for nobody.
#[test]
fn what_is_still_typed_after_a_finger_is_no_apps() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    let mut typed = || {
        app.sync();
        app.forget();
        tap(&desk, Z);
        app.sync();
        app.last(&app.keyboard, "Key {").is_some()
    };
    // A password ends with Enter, and a hand that rests or never does is not writing one.
    for (is_password, rests, gap, swallowed) in [(true, 0, 0, 0), (false, 550, 0, 0), (false, 0, 400, 5)] {
        lock(&desk);
        let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
        let way = screen.shell.as_ref().unwrap().get_lock(&screen.handle, ());
        if is_password {
            way.trying(1000, 0);
        }
        way.unlock();
        screen.sync();
        assert!(!desk.report().locked.0);
        desk.advance(ms(rests));
        for time in 0..swallowed {
            assert!(!typed(), "{time}");
            desk.advance(ms(gap));
        }
        assert!(typed(), "{is_password} {rests} {gap}");
    }
}

#[test]
fn an_app_that_has_the_pointer_to_itself_loses_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = secret(&desk, &mut app);
    point(&desk, 100., 100.);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let held = constraints.lock_pointer(&window.surface, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    app.sync();
    assert!(app.last(&held, "Locked").is_some());
    app.forget();
    lock(&desk);
    app.sync();
    assert!(app.last(&held, "Unlocked").is_some());
    point(&desk, 300., 300.);
    tap(&desk, Z);
    app.sync();
    assert_eq!(desk.report().pointer, (300., 300.));
    assert!(app.last(&held, "Locked").is_none() && app.last(&app.keyboard, "Key {").is_none());
    desk.control(&Command::Lock(false));
    app.sync();
    assert!(app.last(&held, "Locked").is_some(), "it has it again");
}
