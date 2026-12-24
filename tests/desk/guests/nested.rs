//! `dwerg --backend nested`, as a window of the compositor under test.

use std::{
    os::unix::net::UnixStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::control;
use dwerg_test::{Desk, program};
use wayland_client::Connection;
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
    layer_shell::v1::client::zwlr_layer_shell_v1::Layer,
};

use super::{BLUE, GREEN, layers::overlay, short_list};
use crate::windows::{client::App, rgba};

const PATIENCE: Duration = Duration::from_secs(30);

struct Nested(Child);

impl Nested {
    fn start(desk: &Desk) -> Self {
        let child = Command::new(program("dwerg"))
            .args(["--backend", "nested", "--output", "320x240", "--socket", "wayland-inner", "--shell"])
            .env("XDG_RUNTIME_DIR", desk.dir())
            .env("WAYLAND_DISPLAY", desk.socket())
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let nested = Self(child);
        desk.until("it has a window", |report| !report.windows.is_empty());
        nested
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Where a colour is in the picture of the outer one, once it is there.
fn seen(desk: &Desk, color: u32) -> [f64; 4] {
    let mut found = None;
    desk.until("the colour is seen", |_| {
        found = desk.capture(1).bounds(rgba(color));
        found.is_some()
    });
    found.unwrap()
}

fn hears(desk: &Desk, app: &mut App, what: impl Fn(&App) -> bool) {
    desk.until("the app hears of it", |_| {
        app.sync();
        what(app)
    });
}

#[test]
fn it_shows_its_apps_in_a_window_and_hands_them_the_input() {
    let desk = Desk::start(&["640x480"]);
    let mut nested = Nested::start(&desk);
    assert_eq!(desk.report().windows[0].1, "dwerg");
    let connect = || {
        let socket = UnixStream::connect(desk.dir().join("wayland-inner")).unwrap();
        App::new(Connection::from_socket(socket).unwrap())
    };
    let mut app = connect();
    app.window((100, 80), BLUE);
    let [left, top, width, height] = seen(&desk, BLUE);
    assert_eq!((width, height), (100., 80.));

    desk.control(&control::Command::Pointer { x: left + 10., y: top + 20. });
    hears(&desk, &mut app, |app| app.last(&app.pointer, "Enter").is_some());
    let entered = app.last(&app.pointer, "Enter").unwrap().to_owned();
    assert!(entered.contains("surface_x: 10.0, surface_y: 20.0"), "{entered}");
    desk.control(&control::Command::Button { code: 0x110, pressed: true });
    desk.control(&control::Command::Button { code: 0x110, pressed: false });
    desk.control(&control::Command::Wheel { x: 0, y: 120 });
    desk.control(&control::Command::Key { code: 30, pressed: true });
    hears(&desk, &mut app, |app| {
        app.last(&app.pointer, "Axis ").is_some() && app.last(&app.keyboard, "Key ").is_some()
    });
    assert!(app.last(&app.pointer, "Button").unwrap().contains("Released"));
    assert!(app.last(&app.keyboard, "Key ").unwrap().contains("key: 30, state: Value(Pressed)"));

    // The key is let go beside the window, of which the window hears nothing but that the keyboard left.
    let mut other = crate::windows::app(&desk);
    other.window((50, 50), 0xffff_ffff);
    hears(&desk, &mut app, |app| app.last(&app.keyboard, "Key ").unwrap().contains("Released"));

    let game = short_list::window(&mut app, "steam_app_620", "Portal 2");
    game.toplevel.set_fullscreen(None);
    app.sync();
    let mut discord = connect();
    discord.bind::<ZwlrForeignToplevelManagerV1>();
    assert_eq!(short_list::ids(&mut discord), ["steam_app_620"]);
    overlay(&mut discord, Layer::Overlay, (320, 240), GREEN);
    desk.until("the overlay is over the app", |_| {
        let picture = desk.capture(1);
        picture.bounds(rgba(BLUE)).is_none() && picture.bounds(rgba(GREEN)).is_some()
    });

    drop(desk);
    let begin = Instant::now();
    while nested.0.try_wait().unwrap().is_none() {
        assert!(begin.elapsed() < PATIENCE, "it goes on without the compositor around it");
        std::thread::sleep(Duration::from_millis(5));
    }
}
