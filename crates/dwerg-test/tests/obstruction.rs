//! Run under dbus-run-session with dwerg-desk, dwerg-shell and the Store library test binary.
#![allow(clippy::unwrap_used, reason = "an absent test window or event fails the test")]
use dwerg_comp::{
    ClockKind,
    control::{Command, Level},
};
use dwerg_test::{Desk, DeskOptions, program};
use std::{
    fs::File,
    path::PathBuf,
    process::{Child, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const LEFT: u32 = 0x110;
const SUPER: u32 = 125;
const COVER: u32 = 0xffe0_1b24;

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

struct Stage {
    desk: Desk,
    app: Child,
    log: PathBuf,
    home: tempfile::TempDir,
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.app.kill().ok();
        self.app.wait().ok();
    }
}

impl Stage {
    /// The Store with its first question open.
    fn new(name: &str, outputs: &[&str], settings: &str, shell: bool) -> Self {
        eprintln!("CASE {name}");
        let home = tempfile::tempdir().unwrap();
        let shell = if shell {
            vec![
                "env".into(),
                format!("XDG_CONFIG_HOME={}", home.path().join("shell").display()).into(),
                program("dwerg-shell").into(),
            ]
        } else {
            vec![]
        };
        let options =
            DeskOptions { outputs: outputs.iter().map(|o| o.to_string()).collect(), clock: ClockKind::Real, shell };
        let has_shell = !options.shell.is_empty();
        let desk = Desk::start_with(options, None, settings);
        if has_shell {
            sleep(ms(6000));
        }
        let log = home.path().join("log");
        let file = File::create(&log).unwrap();
        let app = std::process::Command::new(std::env::var_os("DWERG_REVIEW_TEST").unwrap())
            .args(["--ignored", "--exact", "film::review_window", "--nocapture"])
            .env("DWERG_REVIEW_BARRIER", home.path().join("go"))
            .env("XDG_RUNTIME_DIR", desk.dir())
            .env("WAYLAND_DISPLAY", desk.socket())
            .env("XDG_CONFIG_HOME", home.path())
            .env("XDG_STATE_HOME", home.path())
            .env("XDG_DATA_HOME", home.path())
            .env("ND_APP_DATA_DIR", home.path().join("data"))
            .env("LANG", "en_US.UTF-8")
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
            .stderr(file)
            .spawn()
            .unwrap();
        let stage = Self { desk, app, log, home };
        assert!(stage.wait("heard", 1, ms(20_000)).is_some(), "{}", stage.text());
        sleep(ms(1500));
        let report = stage.desk.report();
        eprintln!("  windows {:?} places {:?} on {:?}", report.windows, report.places, report.on);
        stage
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap()
    }

    fn said(&self, what: &str) -> Vec<String> {
        let text = self.text();
        text.lines()
            .filter_map(|line| line.strip_prefix("REVIEW "))
            .filter(|line| line.starts_with(what))
            .map(str::to_owned)
            .collect()
    }

    fn wait(&self, what: &str, count: usize, patience: Duration) -> Option<String> {
        let begin = Instant::now();
        while begin.elapsed() < patience {
            if let Some(line) = self.said(what).get(count - 1) {
                return Some(line.clone());
            }
            sleep(ms(2));
        }
        None
    }

    fn go(&self) {
        File::create(self.home.path().join("go")).unwrap();
    }

    fn point(&self, at: (f64, f64)) {
        self.desk.control(&Command::Pointer { x: at.0, y: at.1 });
    }

    fn click(&self) {
        self.desk.control(&Command::Button { code: LEFT, pressed: true });
        self.desk.control(&Command::Button { code: LEFT, pressed: false });
    }

    /// Where the Store's window is, by its place in the list of windows that have its size.
    fn install(&self) -> (f64, f64) {
        let report = self.desk.report();
        let id = report.windows.iter().find(|w| w.1.contains("Store")).unwrap().0;
        let place = report.places.iter().find(|p| p.0 == id).unwrap().1;
        (place[0] + 208., place[1] + place[3] - 37.)
    }

    /// Answers the first question with a click that has to count.
    fn first(&self) {
        let at = self.install();
        self.point(at);
        sleep(ms(800));
        self.click();
        let said = self.wait("answered", 1, ms(3000));
        assert!(
            said.as_ref().is_some_and(|s| s.ends_with("true")),
            "STUCK: Install at {at:?} never answers: {}",
            self.text()
        );
        eprintln!("  the first question took yes");
        sleep(ms(300));
    }

    fn answers(&self) -> usize {
        self.said("answered").len()
    }

    /// The second half of a double click, 205 ms after the first.
    fn second_half(&self, first: Instant, name: &str) {
        sleep(ms(205).saturating_sub(first.elapsed()));
        assert_eq!(self.answers(), 1, "void: the first half answered");
        self.click();
        sleep(ms(400));
        let bad = self.answers() > 1;
        eprintln!("  RESULT {name}: {}", if bad { "ANSWERED" } else { "open" });
        assert!(!bad, "WRONG {name}: the second half of the double click answered: {}", self.text());
        sleep(ms(1500));
        let at = self.install();
        self.point((at.0 + 1., at.1));
        self.click();
        assert!(self.wait("answered", 2, ms(3000)).is_some(), "STUCK {name}");
    }
}

/// The question comes while the screensaver covers everything, and a double click wakes the display.
fn saver(name: &str, asks: u64, wakes: u64) {
    let stage = Stage::new(
        name,
        &["1040x760"],
        "power.screensaver = 4\npower.screen-off = 0\npower.screensaver-style = 'blank'\nlock.on-screensaver = false",
        false,
    );
    stage.first();
    let still = Instant::now();
    sleep(ms(3700 + asks).saturating_sub(still.elapsed()));
    let at = stage.install();
    let look = |what: &str| {
        let pixel = stage.desk.capture(1).at(at.0 as u32, at.1 as u32);
        eprintln!("  {what}: Install shows {pixel:?}, {:?} after the last input", still.elapsed());
        pixel
    };
    look("before the question");
    stage.go();
    stage.wait("heard", 2, ms(20_000)).unwrap();
    look("at the question");
    sleep(ms(wakes));
    assert_eq!(look("before the double click"), [0, 0, 0, 255], "void: the screensaver is not there");
    stage.click();
    let first = Instant::now();
    stage.second_half(first, name);
}

#[test]
fn saver_early() {
    saver("saver, question at once, woken after 1.5 s", 400, 1500);
}

#[test]
fn saver_later() {
    saver("saver, question 1.2 s in, woken after 1.2 s", 1500, 1200);
}

#[test]
fn saver_long() {
    saver("saver, question 5 s in, woken after 2 s", 5000, 2000);
}

/// The Store lies on two displays. Its own is the right one, and Install is on the left one.
fn two_displays(name: &str) {
    let stage = Stage::new(name, &["1600x1000", "1600x1000"], "", false);
    stage.first();
    let from = (stage.install().0 + 692., stage.install().1 - 709.);
    stage.point(from);
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    for step in 1..=16 {
        stage.point((from.0 + 850. / 16. * f64::from(step), from.1 + f64::from(step)));
        sleep(ms(16));
    }
    stage.desk.control(&Command::Button { code: LEFT, pressed: false });
    stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    sleep(ms(700));
    let report = stage.desk.report();
    let store = report.windows.iter().find(|w| w.1.contains("Store")).unwrap().0;
    let on = report.on.iter().find(|w| w.0 == store).unwrap().2;
    let at = stage.install();
    eprintln!("  the Store is on output {on} at {:?}, Install at {at:?}", report.places);
    assert_eq!(on, 2, "void: the Store has the display of Install");
    assert!(at.0 < 1600., "void: Install is not on the left display");
    let place = (at.0 - 60., at.1 - 60.);
    stage.desk.control(&Command::Wish {
        app: "org.example.Top".into(),
        place: Some(place),
        level: Level::OverFullscreen,
        listed: false,
        focus: false,
    });
    let mut top = stage.desk.connect();
    let window = top.window("org.example.Top", (120, 90), COVER);
    top.sync();
    sleep(ms(700));
    stage.go();
    stage.wait("heard", 2, ms(20_000)).unwrap();
    sleep(ms(1300));
    let pixel = stage.desk.capture(1).at(at.0 as u32, at.1 as u32);
    eprintln!("  Install shows {pixel:?}");
    assert_eq!(pixel, [224, 27, 36, 255], "Install must be covered");
    stage.point(at);
    {
        stage.click();
        let first = Instant::now();
        drop(window);
        drop(top);
        stage.second_half(first, name);
    }
}

#[test]
fn install_on_the_other_display_under_a_window_on_top() {
    two_displays("two displays, cover over Install");
}

/// A window on top of which only the title bar, which the compositor draws, lies over Install.
#[test]
fn a_title_bar_over_install() {
    let name = "title bar over Install";
    let stage = Stage::new(name, &["1600x1000"], "", false);
    stage.first();
    let at = stage.install();
    let report = stage.desk.report();
    let store = report.windows.iter().find(|w| w.1.contains("Store")).unwrap().0;
    let place = report.places.iter().find(|p| p.0 == store).unwrap().1;
    let bottom = place[1] + place[3];
    // 46 px of bar, of which the content begins just under the Store.
    stage.desk.control(&Command::Wish {
        app: "org.example.Bar".into(),
        place: Some((at.0 - 150., bottom - 46.)),
        level: Level::OverFullscreen,
        listed: false,
        focus: false,
    });
    let bar = barred::Barred::new(&stage.desk.socket(), "org.example.Bar", (300, 60), COVER);
    sleep(ms(900));
    let under = stage.desk.capture(1).at(at.0 as u32, (bottom + 8.) as u32);
    let before = stage.desk.capture(1).at(at.0 as u32, at.1 as u32);
    eprintln!("  places {:?}, under the Store {under:?}, Install shows {before:?}", stage.desk.report().places);
    stage.go();
    stage.wait("heard", 2, ms(20_000)).unwrap();
    sleep(ms(1300));
    let covered = stage.desk.capture(1).at(at.0 as u32, at.1 as u32);
    assert_eq!(covered, before, "void: the bar is not over Install");
    stage.point(at);
    stage.click();
    let first = Instant::now();
    drop(bar);
    stage.second_half(first, name);
}

/// Another window opens over a part of the Store while the question is there. Cancel stays in sight, and one click on it
/// lasts across the removal of the cover.
fn cancel_behind(name: &str, focus: bool, held: u64) {
    let stage = Stage::new(name, &["1600x1000"], "", false);
    stage.first();
    stage.go();
    stage.wait("heard", 2, ms(20_000)).unwrap();
    sleep(ms(1300));
    stage.desk.control(&Command::Wish {
        app: "org.example.Other".into(),
        place: Some((900., 200.)),
        level: Level::OverFullscreen,
        listed: false,
        focus,
    });
    let mut other = stage.desk.connect();
    let window = other.window("org.example.Other", (400, 300), COVER);
    other.sync();
    sleep(ms(1500));
    let at = stage.install();
    stage.point((at.0 - 123., at.1));
    let report = stage.desk.report();
    let shows = stage.desk.capture(1).at(1000, 300);
    eprintln!("  windows {:?} places {:?}, the cover shows {shows:?}", report.windows, report.places);
    assert_eq!(shows, [224, 27, 36, 255], "void: nothing lies over the Store");
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    drop(window);
    drop(other);
    sleep(ms(held));
    assert_ne!(stage.desk.capture(1).at(1000, 300), shows);
    stage.desk.control(&Command::Button { code: LEFT, pressed: false });
    let answer = stage.wait("answered", 2, ms(3000));
    assert_eq!(answer.as_deref(), Some("answered false"), "{name}: {}", stage.text());
}

#[test]
fn cancel_behind_a_window_with_the_keyboard() {
    cancel_behind("Cancel behind a window with the keyboard", true, 400);
}

#[test]
fn cancel_behind_a_window_without_the_keyboard() {
    cancel_behind("Cancel behind a window without the keyboard", false, 400);
}

/// The shell that is shipped has its bar over the Store, which touches it.
#[test]
fn the_real_shell_leaves_install_usable() {
    let stage = Stage::new("real shell", &["1040x800"], "", true);
    for s in &stage.desk.report().surfaces {
        eprintln!("  surface {s:?}");
    }
    stage.first();
    stage.go();
    stage.wait("heard", 2, ms(20_000)).unwrap();
    sleep(ms(1300));
    stage.click();
    assert!(stage.wait("answered", 2, ms(3000)).is_some(), "STUCK with the real shell");
    eprintln!("  RESULT real shell: answers");
}

/// A client with one window that asks for a title bar of the compositor's.
mod barred {
    use dwerg_protocol::obstruction::client::{
        dwerg_obstruction_manager_v1::{DwergObstructionManagerV1, Error},
        dwerg_obstruction_v1::{self, DwergObstructionV1},
    };
    use std::{fs::File, io::Write, os::fd::AsFd, os::unix::net::UnixStream, path::Path};
    use wayland_client::{
        Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_buffer::WlBuffer,
            wl_compositor::WlCompositor,
            wl_registry::{self, WlRegistry},
            wl_shm::{self, WlShm},
            wl_shm_pool::WlShmPool,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::xdg::{
        decoration::zv1::client::{
            zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
            zxdg_toplevel_decoration_v1::{Mode, ZxdgToplevelDecorationV1},
        },
        shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::XdgToplevel,
            xdg_wm_base::XdgWmBase,
        },
    };

    #[derive(Default)]
    struct Heard(Vec<u32>);

    pub struct Barred {
        connection: Connection,
        queue: EventQueue<Heard>,
        manager: DwergObstructionManagerV1,
        surface: WlSurface,
    }

    impl Dispatch<WlRegistry, GlobalListContents> for Heard {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<XdgSurface, ()> for Heard {
        fn event(
            _: &mut Self,
            xdg: &XdgSurface,
            event: xdg_surface::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = event {
                xdg.ack_configure(serial);
            }
        }
    }
    delegate_noop!(Heard: ignore DwergObstructionManagerV1);
    impl Dispatch<DwergObstructionV1, ()> for Heard {
        fn event(
            state: &mut Self,
            _: &DwergObstructionV1,
            event: dwerg_obstruction_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let dwerg_obstruction_v1::Event::Status { obstructed } = event {
                state.0.push(obstructed);
            }
        }
    }
    delegate_noop!(Heard: ignore WlCompositor);
    delegate_noop!(Heard: ignore WlSurface);
    delegate_noop!(Heard: ignore WlShm);
    delegate_noop!(Heard: ignore WlShmPool);
    delegate_noop!(Heard: ignore WlBuffer);
    delegate_noop!(Heard: ignore XdgWmBase);
    delegate_noop!(Heard: ignore XdgToplevel);
    delegate_noop!(Heard: ignore ZxdgDecorationManagerV1);
    delegate_noop!(Heard: ignore ZxdgToplevelDecorationV1);

    impl Barred {
        pub fn new(socket: &Path, app: &str, (width, height): (i32, i32), color: u32) -> Self {
            let connection = Connection::from_socket(UnixStream::connect(socket).unwrap()).unwrap();
            let (globals, mut queue) = registry_queue_init::<Heard>(&connection).unwrap();
            let handle = queue.handle();
            let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
            let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
            let wm: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
            let bars: ZxdgDecorationManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
            let surface = compositor.create_surface(&handle, ());
            let xdg = wm.get_xdg_surface(&surface, &handle, ());
            let toplevel = xdg.get_toplevel(&handle, ());
            toplevel.set_app_id(app.into());
            toplevel.set_title(app.into());
            bars.get_toplevel_decoration(&toplevel, &handle, ()).set_mode(Mode::ServerSide);
            surface.commit();
            let mut heard = Heard::default();
            queue.roundtrip(&mut heard).unwrap();
            let mut file: File = tempfile::tempfile().unwrap();
            let pixels: Vec<u8> = (0..width * height).flat_map(|_| color.to_le_bytes()).collect();
            file.write_all(&pixels).unwrap();
            let pool = shm.create_pool(file.as_fd(), width * height * 4, &handle, ());
            let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Argb8888, &handle, ());
            surface.attach(Some(&buffer), 0, 0);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
            queue.roundtrip(&mut heard).unwrap();
            queue.roundtrip(&mut heard).unwrap();
            let manager = globals.bind(&handle, 1..=1, ()).unwrap();
            Self { connection, queue, manager, surface }
        }

        pub fn watch(&mut self) {
            let _ = self.manager.watch(&self.surface, &self.queue.handle(), ());
        }

        pub fn statuses(&mut self) -> Vec<u32> {
            let mut heard = Heard::default();
            self.queue.roundtrip(&mut heard).unwrap();
            heard.0
        }

        pub fn check_duplicate(&mut self) {
            let mut heard = Heard::default();
            let handle = self.queue.handle();
            let first = self.manager.watch(&self.surface, &handle, ());
            self.queue.roundtrip(&mut heard).unwrap();
            first.destroy();
            let _ = self.manager.watch(&self.surface, &handle, ());
            self.queue.roundtrip(&mut heard).unwrap();
            let _ = self.manager.watch(&self.surface, &handle, ());
            assert!(self.queue.roundtrip(&mut heard).is_err());
            assert_eq!(self.connection.protocol_error().unwrap().code, Error::AlreadyWatched as u32);
        }
    }
}

#[test]
fn an_unpowered_mirror_alone_blocks_clearance() {
    let desk = Desk::start(&["1040x760", "1040x760"]);
    desk.control(&Command::Settings { toml: "[[display]]\nmodel = 'Headless 2'\nuse = 'mirror'\n".into() });
    let mut app = barred::Barred::new(&desk.socket(), "org.example.Mirror", (300, 160), COVER);
    desk.advance(ms(1000));
    app.watch();
    assert_eq!(app.statuses(), [1]);
    desk.advance(ms(100));
    assert_eq!(app.statuses(), [0]);
    desk.control(&Command::Power { output: 2, on: false });
    desk.control(&Command::Pointer { x: 100., y: 100. });
    desk.advance(ms(100));
    assert!(desk.capture(1).bounds([224, 27, 36, 255]).is_some());
    assert_eq!(app.statuses(), [1]);
    desk.control(&Command::Power { output: 2, on: true });
    desk.advance(ms(100));
    assert_eq!(app.statuses(), [0]);
}

#[test]
fn a_watch_can_be_replaced_but_not_duplicated() {
    let desk = Desk::start_with(
        DeskOptions { outputs: vec!["1040x760".into()], clock: ClockKind::Real, shell: vec![] },
        None,
        "",
    );
    barred::Barred::new(&desk.socket(), "org.example.Duplicate", (300, 60), COVER).check_duplicate();
}
