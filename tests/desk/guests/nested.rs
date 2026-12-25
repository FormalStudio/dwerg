//! `dwerg --backend nested`, as a window of the compositor under test.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::control;
use dwerg_test::{Desk, program};
use rustix::process::{Pid, Resource, Rlimit, getrlimit, prlimit};
use wayland_client::Connection;
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
    layer_shell::v1::client::zwlr_layer_shell_v1::Layer,
};

use super::{BLUE, GREEN, layers::overlay, short_list};
use crate::windows::{client::App, ms, rgba, window_at};

const PATIENCE: Duration = Duration::from_secs(30);

pub(crate) struct Nested(Child);

impl Nested {
    pub fn start(desk: &Desk) -> Self {
        Self::start_with(desk, &[])
    }

    pub fn start_with(desk: &Desk, variables: &[(&str, &str)]) -> Self {
        let mut command = Command::new(program("dwerg"));
        command.args(Self::ARGUMENTS).envs(variables.iter().copied()).stdin(Stdio::null());
        let nested = Self(Self::on(desk, &mut command));
        Self::opens(desk);
        nested
    }

    /// Starts one right after something else, that nobody is the parent of, as what is started in tmux descends from no
    /// terminal. It ends with the desk.
    pub fn start_apart(desk: &Desk, after: impl FnOnce()) {
        let mut command = Command::new("sh");
        command.args(["-c", "echo; read _; \"$0\" \"$@\" </dev/null >/dev/null &"]);
        command.arg(program("dwerg")).args(Self::ARGUMENTS).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut shell = Self::on(desk, &mut command);
        // It runs already, or a busy machine could take long to start it.
        shell.stdout.take().unwrap().read_exact(&mut [0]).unwrap();
        after();
        shell.stdin.take().unwrap().write_all(b"\n").unwrap();
        assert!(shell.wait().unwrap().success());
        Self::opens(desk);
    }

    /// One that has begun and opens its window with [`Nested::goes_on`].
    pub fn start_slowly(desk: &Desk, variables: &[(&str, &str)]) -> Self {
        let mut command = Command::new("sh");
        command.args(["-c", "read _; exec \"$0\" \"$@\" </dev/null"]).arg(program("dwerg")).args(Self::ARGUMENTS);
        command.envs(variables.iter().copied()).stdin(Stdio::piped());
        let nested = Self(Self::on(desk, &mut command));
        // The kernel says when it began in steps of 10 ms, and what is done in the same one could be before that.
        std::thread::sleep(ms(20));
        nested
    }

    pub fn goes_on(&mut self, desk: &Desk) {
        self.0.stdin.take().unwrap().write_all(b"\n").unwrap();
        Self::opens(desk);
    }

    const ARGUMENTS: [&str; 7] = ["--backend", "nested", "--output", "320x240", "--socket", "wayland-inner", "--shell"];

    fn on(desk: &Desk, command: &mut Command) -> Child {
        command
            .env("XDG_RUNTIME_DIR", desk.dir())
            .env("WAYLAND_DISPLAY", desk.socket())
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .spawn()
            .unwrap()
    }

    fn opens(desk: &Desk) {
        desk.until("it has a window", |report| report.windows.iter().any(|(_, app, _)| app == "dwerg"));
    }

    fn connect(&self, desk: &Desk) -> App {
        let socket = UnixStream::connect(desk.dir().join("wayland-inner")).unwrap();
        App::new(Connection::from_socket(socket).unwrap())
    }

    fn allow_files(&self, limit: Rlimit) {
        prlimit(Some(Pid::from_child(&self.0)), Resource::Nofile, limit).unwrap();
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Where a window of 100 by 80 is in the picture of the outer one, once it has come.
fn seen(desk: &Desk, color: u32) -> (f64, f64) {
    let mut found = None;
    desk.until("the window is seen", |_| {
        desk.frame();
        found = desk.capture(1).bounds(rgba(color)).filter(|bounds| bounds[2..] == [100., 80.]);
        found.is_some()
    });
    let [left, top, ..] = found.unwrap();
    (left, top)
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
    let mut app = nested.connect(&desk);
    app.window((100, 80), BLUE);
    let (left, top) = seen(&desk, BLUE);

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
    window_at(&desk, &mut other, "other", (0., 0.), (50, 50), 0xffff_ffff);
    desk.control(&control::Command::Pointer { x: 25., y: 25. });
    desk.control(&control::Command::Button { code: 0x110, pressed: true });
    desk.control(&control::Command::Button { code: 0x110, pressed: false });
    hears(&desk, &mut app, |app| app.last(&app.keyboard, "Key ").unwrap().contains("Released"));

    let game = short_list::window(&mut app, "steam_app_620", "Portal 2");
    game.toplevel.set_fullscreen(None);
    app.sync();
    let mut discord = nested.connect(&desk);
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

#[test]
fn a_picture_it_could_not_hand_over_is_handed_over_later() {
    let desk = Desk::start(&["640x480"]);
    let nested = Nested::start(&desk);
    let mut app = nested.connect(&desk);
    let window = app.bare_window();
    app.paint(&window.surface, (100, 80), BLUE);
    app.sync();
    let sees_blue = || desk.capture(1).bounds(rgba(BLUE)).is_some();

    // Its second picture needs a file, and the numbers below 8 are taken.
    let most = getrlimit(Resource::Nofile).maximum;
    nested.allow_files(Rlimit { current: Some(8), maximum: most });
    window.surface.commit();
    app.sync();
    for _ in 0..50 {
        desk.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!sees_blue(), "it had a file for its second picture already");
    nested.allow_files(Rlimit { current: most, maximum: most });
    seen(&desk, BLUE);
}
