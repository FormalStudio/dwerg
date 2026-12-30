//! What the desktop does while Xwayland is stopped: it goes on, and what it had to ask is done when Xwayland answers again.

use std::time::Instant;

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use rustix::process::Signal;

use super::{
    at, button,
    client::{X11App, x11_app},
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

#[test]
fn an_x11_app_that_hangs_is_ended_without_a_wait_for_xwayland() {
    let desk = Desk::start(&["800x600"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let (app, stays) = (x11_app(&desk), x11_app(&desk));
    let window = app.window("hangs", (0, 0, 100, 100), BLUE);
    app.atoms(window, "WM_PROTOCOLS", &["_NET_WM_PING"]);
    app.configure(window, &at(20, 20));
    open(&desk, &app, window, "hangs");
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
