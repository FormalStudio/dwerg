//! What the desktop does while Xwayland is stopped: it goes on, and what it had to ask is done when Xwayland answers again.

use std::{os::unix::process::ExitStatusExt, process::Command as Program, time::Instant};

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use rustix::process::Signal;
use x11rb::{
    connection::Connection as _,
    protocol::{
        sync::ConnectionExt as _,
        xproto::{AtomEnum, ConnectionExt as _},
    },
};

use super::{
    at, button,
    client::{X11App, x11_app, x11_app_of},
    faults::{signal, xwayland},
    key, number, open, pointer,
    sizes::monitors,
    typing::{TYPED, read, text},
};
use crate::{
    protocols::paste::Picker,
    windows::{
        BLUE, RED, app,
        client::{App, Window},
        ms, rgba, shell, window_at,
    },
};

const YELLOW: u32 = 0xffe5_a50a;
const PURPLE: u32 = 0xff91_41ac;
const KEY_A: u32 = 30;

/// A window of Wayland, to see that frames keep coming.
pub struct Drawn {
    app: App,
    window: Window,
    /// How long each frame took, in milliseconds, by what the desktop had to do before the first of them.
    took: Vec<(&'static str, [u128; 2])>,
}

impl Drawn {
    pub fn open(desk: &Desk) -> Self {
        let mut app = app(desk);
        let window = window_at(desk, &mut app, "drawn", (200., 300.), (200, 100), YELLOW);
        Self { app, window, took: Vec::new() }
    }

    /// Does something and draws while Xwayland is stopped. The desktop ends one that is stopped as soon as it has waited for it
    /// for a moment, so one that is still there was not waited for.
    pub fn goes_on(&mut self, desk: &Desk, stopped: u32, what: &'static str, act: impl FnOnce()) {
        let mut begin = Instant::now();
        act();
        let took = [PURPLE, YELLOW].map(|color| {
            self.app.paint(&self.window.surface, (200, 100), color);
            self.window.surface.commit();
            self.app.sync();
            desk.frame();
            assert_eq!(desk.capture(1).bounds(rgba(color)), Some([200., 300., 200., 100.]), "{what}");
            std::mem::replace(&mut begin, Instant::now()).elapsed().as_millis()
        });
        self.took.push((what, took));
        let status = std::fs::read_to_string(format!("/proc/{stopped}/status")).unwrap_or_default();
        assert!(
            status.contains("State:\tT"),
            "{what}: the desktop has waited for Xwayland and ended it: {:?}",
            self.took
        );
    }
}

impl Drop for Drawn {
    fn drop(&mut self) {
        eprintln!("milliseconds for each frame while Xwayland is stopped: {:?}", self.took);
    }
}

/// An X11 app with a window on the second display, and one of Wayland that has the keyboard.
fn with_field(desk: &Desk) -> (X11App, Drawn) {
    let app = x11_app(desk);
    let field = app.window("field", (0, 0, 100, 100), BLUE);
    app.configure(field, &at(1300, 50));
    open(desk, &app, field, "field");
    let drawn = Drawn::open(desk);
    desk.settle();
    app.events();
    (app, drawn)
}

#[test]
fn a_window_opens_without_a_wait_for_xwayland() {
    let desk = Desk::start(&["1280x800", "640x480"]);
    let (app, mut drawn) = with_field(&desk);
    let menu = app.bare("menu", (20, 20, 50, 50), RED);
    app.sync();
    desk.settle();
    let server = xwayland(&desk).unwrap();
    // The desktop hears that the window has opened when Xwayland gives no answers any more.
    signal(desk.pid(), Signal::STOP);
    app.show(menu);
    desk.settle();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "a window opens", || signal(desk.pid(), Signal::CONT));
    signal(server, Signal::CONT);
    desk.until("it is seen", |_| desk.capture(1).bounds(rgba(RED)) == Some([20., 20., 50., 50.]));
}

#[test]
fn a_window_is_used_and_typed_into_without_a_wait_for_xwayland() {
    let desk = Desk::start(&["1280x800", "640x480"]);
    let mut picker = Picker::new(&desk);
    let (app, mut drawn) = with_field(&desk);
    let server = xwayland(&desk).unwrap();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "a window gets the keyboard", || {
        pointer(&desk, 1350., 100.);
        button(&desk, true);
        button(&desk, false);
    });
    drawn.goes_on(&desk, server, "text is typed into it", || {
        picker.open(&desk);
        picker.asks("é😀");
        picker.asks("🚀");
    });
    assert_eq!(picker.answers(), [""; 0], "nobody knows yet");
    signal(server, Signal::CONT);
    desk.settle();
    assert_eq!(picker.answers(), [TYPED; 2]);
    assert_eq!(read(&app), text("é😀🚀"));
    picker.close();
    desk.settle();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "a key is pressed", || key(&desk, KEY_A));
    signal(server, Signal::CONT);
    desk.settle();
    assert_eq!(read(&app), [([0x61, 0x41], 0)]);
}

#[test]
fn a_key_does_not_come_before_the_text_that_was_typed_before_it() {
    let desk = Desk::start(&["1280x800", "640x480"]);
    let mut picker = Picker::new(&desk);
    let (app, _drawn) = with_field(&desk);
    pointer(&desk, 1350., 100.);
    button(&desk, true);
    button(&desk, false);
    desk.settle();
    app.events();
    let server = xwayland(&desk).unwrap();
    signal(server, Signal::STOP);
    picker.open(&desk);
    picker.asks("é");
    picker.asks("a");
    picker.close();
    key(&desk, KEY_A);
    let answers = picker.answers();
    signal(server, Signal::CONT);
    desk.settle();
    assert_eq!(read(&app), [([0x61, 0x41], 0)], "the text comes after the key, or not at all");
    assert_eq!(answers, ["Committed { way: Value(NotDelivered) }"; 2]);
    // The next text is on its way as if nothing had been.
    picker.open(&desk);
    picker.asks("é");
    desk.settle();
    assert_eq!(picker.answers(), [TYPED]);
    assert_eq!(read(&app), text("é"));
}

/// The window that the desktop makes its marks on.
fn marked(app: &X11App) -> u32 {
    let mark = app.atom("_DWERG_ANSWERED_0");
    let all = app.connection.query_tree(app.root).unwrap().reply().unwrap().children;
    let has = |window: &u32| {
        let names = app.connection.list_properties(*window).unwrap().reply();
        names.is_ok_and(|names| names.atoms.contains(&mark))
    };
    all.into_iter().find(has).unwrap()
}

#[test]
fn an_answer_is_taken_at_its_own_mark_and_at_no_other_event() {
    let desk = Desk::start(&["1280x800", "640x480"]);
    let mut picker = Picker::new(&desk);
    let (app, mut drawn) = with_field(&desk);
    pointer(&desk, 1350., 100.);
    button(&desk, true);
    button(&desk, false);
    desk.settle();
    app.events();
    let (window, other) = (marked(&app), app.atom("_SOMETHING_ELSE"));
    let server = xwayland(&desk).unwrap();
    // The first mark of the text is on its way, and behind it another change of the same window.
    signal(server, Signal::STOP);
    picker.open(&desk);
    picker.asks("é");
    signal(desk.pid(), Signal::STOP);
    signal(server, Signal::CONT);
    (0..5).for_each(|_| app.sync());
    app.text(window, other, "x");
    // X11 can answer the app before it sends the desktop what has changed.
    (0..5).for_each(|_| app.sync());
    signal(server, Signal::STOP);
    // At the first one the desktop asks for more, to which it gets no answer.
    drawn.goes_on(&desk, server, "something else changes", || signal(desk.pid(), Signal::CONT));
    signal(server, Signal::CONT);
    desk.settle();
    assert_eq!(picker.answers(), [TYPED]);
    assert_eq!(read(&app), text("é"));
}

#[test]
fn a_window_loses_its_display_without_a_wait_for_xwayland() {
    let desk = Desk::start(&["1280x800", "640x480"]);
    let (app, mut drawn) = with_field(&desk);
    let server = xwayland(&desk).unwrap();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "the pointer changes", || {
        desk.control(&Command::Settings {
            toml: "windows.round-corners = false\nappearance.cursor-size = 32\nappearance.cursor = 'Adwaita'".into(),
        });
    });
    drawn.goes_on(&desk, server, "the displays change", || {
        desk.control(&Command::Connect { output: "800x600".into() });
        desk.control(&Command::Disconnect { output: 2 });
    });
    signal(server, Signal::CONT);
    desk.until("X11 knows of the pointer", |_| {
        app.property_text(app.root, "RESOURCE_MANAGER").contains("Xcursor.size:\t32\nXcursor.theme:\tAdwaita\n")
    });
    desk.until("X11 has the new displays", |_| {
        let all = monitors(&app);
        let has = |name: &str| all.iter().any(|(of, ..)| of == name);
        has("HEADLESS-3") && !has("HEADLESS-2") && all.iter().any(|(of, _, primary)| of == "HEADLESS-1" && *primary)
    });
    assert_eq!(xwayland(&desk), Some(server));
    assert!(number(&desk, "field").is_some());
}

/// Opens a window whose app says that it can be asked whether it lives.
fn answers_nothing(desk: &Desk, app: &X11App, title: &str, x: i32) -> u32 {
    let window = app.window(title, (0, 0, 100, 100), BLUE);
    app.atoms(window, "WM_PROTOCOLS", &["_NET_WM_PING"]);
    app.configure(window, &at(x, 20));
    open(desk, app, window, title);
    window
}

#[test]
fn an_x11_app_that_hangs_is_ended_without_a_wait_for_xwayland() {
    let desk = Desk::start(&["800x600"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let (app, stays) = (x11_app(&desk), x11_app(&desk));
    answers_nothing(&desk, &app, "hangs", 20);
    let other = stays.window("stays", (0, 0, 100, 100), RED);
    stays.configure(other, &at(500, 20));
    open(&desk, &stays, other, "stays");
    let mut drawn = Drawn::open(&desk);
    pointer(&desk, 60., 60.);
    button(&desk, true);
    button(&desk, false);
    desk.settle();
    desk.advance(ms(5001));
    let server = xwayland(&desk).unwrap();
    let ended = number(&desk, "hangs").unwrap();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "an app is ended", || {
        model.end_window(ended);
        shell.sync();
    });
    signal(server, Signal::CONT);
    desk.until("its window is gone", |_| number(&desk, "hangs").is_none());
    assert!(number(&desk, "stays").is_some());
    assert_eq!(xwayland(&desk), Some(server));
}

#[test]
fn the_end_of_an_app_is_not_that_of_the_next_one_with_its_number() {
    let desk = Desk::start(&["800x600"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let (first, second) = (x11_app(&desk), x11_app(&desk));
    let window = answers_nothing(&desk, &first, "first", 20);
    answers_nothing(&desk, &second, "second", 500);
    for x in [60., 540.] {
        pointer(&desk, x, 60.);
        button(&desk, true);
        button(&desk, false);
    }
    desk.settle();
    desk.advance(ms(5001));
    let ends = ["first", "second"].map(|title| number(&desk, title).unwrap());
    // Xwayland gets the questions and the end of the first window at once, and does first what the first app wants.
    first.connection.sync_set_priority(x11rb::NONE, 1).unwrap();
    first.sync();
    let server = xwayland(&desk).unwrap();
    signal(server, Signal::STOP);
    ends.into_iter().for_each(|window| model.end_window(window));
    shell.sync();
    first.replace(window, "next", (0, 0, 100, 100), RED);
    first.connection.flush().unwrap();
    signal(server, Signal::CONT);
    desk.until("the second one is gone", |_| number(&desk, "second").is_none());
    desk.settle();
    first.show(window);
    desk.until("the next one is there", |_| number(&desk, "next").is_some());
    first.sync();
}

#[test]
fn the_process_of_an_x11_app_that_hangs_ends_too() {
    let desk = Desk::start(&["800x600"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let _stays = x11_app(&desk);
    let (app, mut process) = x11_app_of(&desk, Program::new("sleep").arg("60"));
    let window = app.window("hangs", (0, 0, 100, 100), BLUE);
    let machine = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    app.text(window, AtomEnum::WM_CLIENT_MACHINE.into(), machine.trim_end());
    app.numbers(window, app.atom("_NET_WM_PID"), AtomEnum::CARDINAL, &[process.id()]);
    app.atoms(window, "WM_PROTOCOLS", &["_NET_WM_PING"]);
    app.configure(window, &at(20, 20));
    open(&desk, &app, window, "hangs");
    pointer(&desk, 60., 60.);
    button(&desk, true);
    button(&desk, false);
    desk.settle();
    desk.advance(ms(5001));
    model.end_window(number(&desk, "hangs").unwrap());
    shell.sync();
    desk.until("its window is gone", |_| number(&desk, "hangs").is_none());
    assert_eq!(process.wait().unwrap().signal(), Some(Signal::KILL.as_raw()));
}
