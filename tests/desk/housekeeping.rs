//! An app that is hidden goes to the efficient cores and comes back with the frame that shows it: the compositor with its
//! own thread for the bus, the real service, a processor from files, and a systemd that writes down what it is asked.

use std::{
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_comp::control::{self, APP_UNIT};
use dwerg_test::{Client, Desk, ScriptedClient, Window, program};
use zbus::{
    Connection,
    connection::Builder,
    fdo::DBusProxy,
    interface,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1;

use crate::{
    panel::reader::Daemon,
    windows::{client::App, window_at},
};

const NAME: &str = "org.dwerg.Housekeeping";
const PATH: &str = "/org/dwerg/Housekeeping";
const UNIT: &str = "/org/freedesktop/systemd1/unit/one";
/// Of eight cores the last two are efficient ones.
const EFFICIENT: [u8; 1] = [0b1100_0000];
const ALL: [u8; 1] = [0xff];

type Listed = (String, String, String, String, String, String, OwnedObjectPath, u32, String, OwnedObjectPath);

struct Systemd(Sender<(String, Vec<u8>)>);

#[interface(name = "org.freedesktop.systemd1.Manager")]
impl Systemd {
    fn list_units_by_names(&self, names: Vec<String>) -> Vec<Listed> {
        let path = || OwnedObjectPath::try_from(UNIT).unwrap();
        let no = String::new;
        names
            .into_iter()
            .map(|name| (name, no(), "loaded".into(), "active".into(), no(), no(), path(), 0, no(), path()))
            .collect()
    }

    fn set_unit_properties(&self, name: String, _runtime: bool, properties: Vec<(String, OwnedValue)>) {
        for (property, value) in properties {
            assert_eq!(property, "AllowedCPUs");
            self.0.send((name.clone(), value.try_into().unwrap())).unwrap();
        }
    }
}

struct Unit;

#[interface(name = "org.freedesktop.systemd1.Service")]
impl Unit {
    #[zbus(property)]
    fn control_group(&self) -> String {
        format!("/{APP_UNIT}")
    }

    #[zbus(property, name = "AllowedCPUs")]
    fn allowed_cpus(&self) -> Vec<u8> {
        Vec::new()
    }
}

struct Login;

#[interface(name = "org.freedesktop.login1.Manager")]
impl Login {
    fn list_inhibitors(&self) -> Vec<(String, String, String, String, u32, u32)> {
        Vec::new()
    }

    #[zbus(property)]
    fn block_inhibited(&self) -> String {
        String::new()
    }
}

#[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
fn started(program: &mut Command) -> Child {
    program.stdin(Stdio::null()).spawn().unwrap()
}

/// The service, with whom it asks.
struct House {
    address: String,
    bus: Connection,
    given: Receiver<(String, Vec<u8>)>,
    service: Child,
    _folder: tempfile::TempDir,
    _daemon: Daemon,
}

impl House {
    fn start() -> Self {
        let (daemon, address) = Daemon::start();
        let folder = tempfile::tempdir().unwrap();
        let manager = "user.slice/user-1000.slice/user@1000.service";
        for (file, text) in [
            ("sys/devices/system/cpu/present", "0-7"),
            ("sys/devices/cpu_core/cpus", "0-5"),
            ("sys/devices/cpu_atom/cpus", "6-7"),
            ("proc/self/cgroup", &format!("0::/{manager}/session.slice/dwerg-housekeeping.service")),
            (&format!("sys/fs/cgroup/{manager}/cgroup.controllers"), "cpuset cpu memory pids"),
        ] {
            let path = folder.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("{text}\n")).unwrap();
        }
        let (tells, given) = channel();
        let builder = Builder::address(&*address).unwrap();
        let builder = builder.serve_at("/org/freedesktop/systemd1", Systemd(tells)).unwrap();
        let builder = builder.serve_at(UNIT, Unit).unwrap().name("org.freedesktop.systemd1").unwrap();
        let builder = builder.serve_at("/org/freedesktop/login1", Login).unwrap();
        let builder = builder.name("org.freedesktop.login1").unwrap();
        let bus = block_on(builder.build()).unwrap();
        let mut service = Command::new(program("dwerg-session"));
        service.args(["housekeeping", "--root"]).arg(folder.path());
        service.env("DBUS_SESSION_BUS_ADDRESS", &address).env("DBUS_SYSTEM_BUS_ADDRESS", &address);
        service.env("XDG_RUNTIME_DIR", folder.path()).env("XDG_CONFIG_HOME", folder.path());
        let service = started(&mut service);
        let house = Self { address, bus, given, service, _folder: folder, _daemon: daemon };
        let names = block_on(DBusProxy::new(&house.bus)).unwrap();
        while !block_on(names.name_has_owner(NAME.try_into().unwrap())).unwrap() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let silence = (Vec::<String>::new(), true);
        block_on(house.bus.call_method(Some(NAME), PATH, Some(NAME), "Sounds", &silence)).unwrap();
        house
    }

    /// A compositor that tells the service itself what is seen.
    fn desk(&self) -> Desk {
        Desk::on_bus(&["640x480"], &self.address)
    }

    /// What systemd was asked by now. The desk's clock waits for everybody, so after a frame of it this is what was asked by
    /// then, and whoever waits for a time of its own on the way is too late.
    fn gave(&self) -> Vec<(String, Vec<u8>)> {
        self.given.try_iter().collect()
    }

    /// In its own time, which is some seconds after the app was hidden.
    fn gives(&self, cores: &[u8]) {
        let given = self.given.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(given, (APP_UNIT.to_owned(), cores.to_vec()));
    }

    /// For longer than anything of an app has to be silent.
    fn gives_nothing(&self) {
        assert_eq!(self.given.recv_timeout(Duration::from_secs(4)).ok(), None);
    }
}

impl Drop for House {
    fn drop(&mut self) {
        self.service.kill().unwrap();
        self.service.wait().unwrap();
    }
}

/// All that the compositor has to say when there is no other app in a unit.
fn needs(every_core: bool, game: bool) -> [(String, bool, bool); 1] {
    [(APP_UNIT.to_owned(), every_core, game)]
}

/// A window over the whole display, through which nothing can be seen.
fn cover(client: &mut ScriptedClient) -> Window {
    let cover = client.window("org.example.Film", (640, 480), 0xff00_0000);
    cover.toplevel.set_fullscreen(None);
    let whole = client.compositor.create_region(&client.handle, ());
    whole.add(0, 0, 640, 480);
    cover.surface.set_opaque_region(Some(&whole));
    client.acknowledge(&cover);
    client.commit(&cover.surface, (640, 480), 0xff00_0000);
    cover
}

#[test]
fn a_hidden_app_has_the_efficient_cores_until_the_frame_that_shows_it() {
    let house = House::start();
    let desk = house.desk();
    let mut app = desk.connect_as(Client::App);
    let _window = app.window("org.example.Notes", (300, 200), 0xff20_4060);
    desk.advance(Duration::from_secs(1));
    assert_eq!(desk.report().needs, needs(true, false));
    let mut other = desk.connect();
    let cover = cover(&mut other);
    desk.advance(Duration::from_secs(1));
    assert_eq!(desk.report().needs, needs(true, false), "it can be back in a moment");
    desk.advance(Duration::from_secs(4));
    assert_eq!(desk.report().needs, needs(false, false));
    house.gives(&EFFICIENT);
    assert_eq!(house.gave(), []);
    cover.toplevel.set_minimized();
    other.sync();
    desk.frame();
    assert_eq!(house.gave(), [(APP_UNIT.to_owned(), ALL.to_vec())], "one frame later");
    assert_eq!(desk.report().needs, needs(true, false));
}

#[test]
fn a_game_keeps_all_cores_behind_another_window() {
    let house = House::start();
    let desk = house.desk();
    let toml = "apps.\"org.example.Game\".game = true".into();
    desk.control(&control::Command::Settings { toml });
    let mut app = desk.connect_as(Client::App);
    let window = app.window("org.example.Game", (300, 200), 0xff20_4060);
    desk.advance(Duration::from_secs(1));
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(Duration::from_secs(5));
    assert_eq!(desk.report().needs, needs(false, true));
    house.gives_nothing();
}

#[test]
fn an_app_that_holds_the_displays_keeps_all_cores_until_it_lets_go() {
    let house = House::start();
    let desk = house.desk();
    let mut app = App::new(desk.connect_as(Client::App).connection.clone());
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), 0xff20_4060);
    let manager = app.bind::<ZwpIdleInhibitManagerV1>();
    let hold = manager.create_inhibitor(&window.surface, &app.handle, ());
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(Duration::from_secs(5));
    assert_eq!(desk.report().needs, needs(true, false));
    hold.destroy();
    app.sync();
    desk.frame();
    assert_eq!(desk.report().needs, needs(false, false));
    house.gives(&EFFICIENT);
}

/// The unit of the measurement, and the service with it, for as long as this is there.
struct Measured(Child);

impl Drop for Measured {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
        assert!(Command::new("systemctl").args(["--user", "stop", APP_UNIT]).status().unwrap().success());
    }
}

/// How long it takes on this machine from the request that uncovers an app until the kernel has all cores for its unit, with
/// the user's own systemd and logind. Only by its name, outside of the build container and in no session of Dwerg's.
#[test]
#[ignore = "it measures, on a processor with two kinds of cores"]
fn the_time_until_the_kernel_has_all_cores_for_an_app() {
    const TIMES: usize = 30;
    let read = |file: &Path| std::fs::read_to_string(file).unwrap().trim().to_owned();
    let efficient = read(Path::new("/sys/devices/cpu_atom/cpus"));
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap();
    let bus = block_on(Connection::session()).unwrap();
    let names = block_on(DBusProxy::new(&bus)).unwrap();
    let is_kept = || block_on(names.name_has_owner(NAME.try_into().unwrap())).unwrap();
    assert!(!is_kept(), "somebody keeps house here already");
    let unit = format!("--unit={APP_UNIT}");
    let runs = Command::new("systemd-run").args(["--user", "--collect", &unit, "sleep", "1h"]).status().unwrap();
    assert!(runs.success());
    let folder = tempfile::tempdir().unwrap();
    let mut service = Command::new(program("dwerg-session"));
    let _unit = Measured(started(service.arg("housekeeping").env("XDG_CONFIG_HOME", folder.path())));
    while !is_kept() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let silence = (Vec::<String>::new(), true);
    block_on(bus.call_method(Some(NAME), PATH, Some(NAME), "Sounds", &silence)).unwrap();
    let group = Command::new("systemctl").args(["--user", "show", "-P", "ControlGroup", APP_UNIT]).output().unwrap();
    let group = String::from_utf8(group.stdout).unwrap();
    let cores = Path::new("/sys/fs/cgroup").join(group.trim().trim_start_matches('/')).join("cpuset.cpus.effective");
    let has = |wanted: &dyn Fn(&str) -> bool| {
        let begin = Instant::now();
        while !std::fs::read_to_string(&cores).is_ok_and(|now| wanted(now.trim())) {
            assert!(begin.elapsed() < Duration::from_secs(30), "it stays where it is");
            std::hint::spin_loop();
        }
        Instant::now()
    };
    let desk = Desk::on_bus(&["640x480"], &address);
    let mut app = desk.connect_as(Client::App);
    let _window = app.window("org.example.Notes", (300, 200), 0xff20_4060);
    desk.advance(Duration::from_secs(1));
    let mut other = desk.connect();
    let mut took: Vec<Duration> = Vec::new();
    for _ in 0..TIMES {
        let cover = cover(&mut other);
        desk.advance(Duration::from_secs(5));
        assert_eq!(desk.report().needs, needs(false, false));
        has(&|now| now == efficient);
        let frame = control::Command::Advance { nanoseconds: 18_000_000 };
        took.push(std::thread::scope(|scope| {
            let seen = scope.spawn(|| has(&|now| now != efficient));
            // It looks by now.
            std::thread::sleep(Duration::from_millis(20));
            let begin = Instant::now();
            cover.toplevel.set_minimized();
            other.sync();
            desk.control(&frame);
            seen.join().unwrap() - begin
        }));
        cover.toplevel.destroy();
        desk.advance(Duration::from_secs(1));
    }
    took.sort();
    println!("{TIMES} times: half within {:?}, the longest {:?}, all {took:?}", took[TIMES / 2], took[TIMES - 1]);
}
