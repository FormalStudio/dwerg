//! An app that is hidden goes to the efficient cores and comes back with the frame that shows it: the compositor's clock,
//! the real service, a processor from files, and a systemd that writes down what it is asked.

use std::{
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::Duration,
};

use async_io::block_on;
use dwerg_comp::control::{self, APP_UNIT};
use dwerg_test::{Client, Desk, program};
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

/// The service, with whoever tells it and whom it asks.
struct House {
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
        let bus = block_on(builder.build()).unwrap();
        let mut service = Command::new(program("dwerg-session"));
        service.args(["housekeeping", "--root"]).arg(folder.path());
        service.env("DBUS_SESSION_BUS_ADDRESS", &address).env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nowhere");
        service.env("XDG_RUNTIME_DIR", folder.path()).env("XDG_CONFIG_HOME", folder.path());
        #[allow(
            clippy::disallowed_methods,
            reason = "this process is no compositor that has to protect what it starts"
        )]
        let service = service.stdin(Stdio::null()).spawn().unwrap();
        let house = Self { bus, given, service, _folder: folder, _daemon: daemon };
        let names = block_on(DBusProxy::new(&house.bus)).unwrap();
        while !block_on(names.name_has_owner(NAME.try_into().unwrap())).unwrap() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let silence = (Vec::<String>::new(), true);
        block_on(house.bus.call_method(Some(NAME), PATH, Some(NAME), "Sounds", &silence)).unwrap();
        house
    }

    /// Hands on what the compositor has for its bus, which it has none of here.
    fn hears(&self, desk: &Desk) -> Vec<(String, bool, bool)> {
        let needs = desk.report().needs;
        block_on(self.bus.call_method(Some(NAME), PATH, Some(NAME), "Windows", &(needs.clone(),))).unwrap();
        needs
    }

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

#[test]
fn a_hidden_app_has_the_efficient_cores_until_the_frame_that_shows_it() {
    let house = House::start();
    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect_as(Client::App);
    let _window = app.window("org.example.Notes", (300, 200), 0xff20_4060);
    desk.advance(Duration::from_secs(1));
    assert_eq!(house.hears(&desk), needs(true, false));
    let mut other = desk.connect();
    let cover = other.window("org.example.Film", (640, 480), 0xff00_0000);
    cover.toplevel.set_fullscreen(None);
    // Else what is behind it could be seen through it.
    let whole = other.compositor.create_region(&other.handle, ());
    whole.add(0, 0, 640, 480);
    cover.surface.set_opaque_region(Some(&whole));
    other.acknowledge(&cover);
    other.commit(&cover.surface, (640, 480), 0xff00_0000);
    desk.advance(Duration::from_secs(1));
    assert_eq!(house.hears(&desk), needs(true, false), "it can be back in a moment");
    desk.advance(Duration::from_secs(4));
    assert_eq!(house.hears(&desk), needs(false, false));
    house.gives(&EFFICIENT);
    cover.toplevel.set_minimized();
    other.sync();
    desk.frame();
    assert_eq!(house.hears(&desk), needs(true, false), "one frame later");
    house.gives(&ALL);
}

#[test]
fn a_game_keeps_all_cores_behind_another_window() {
    let house = House::start();
    let desk = Desk::start(&["640x480"]);
    let toml = "apps.\"org.example.Game\".game = true".into();
    desk.control(&control::Command::Settings { toml });
    let mut app = desk.connect_as(Client::App);
    let window = app.window("org.example.Game", (300, 200), 0xff20_4060);
    desk.advance(Duration::from_secs(1));
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(Duration::from_secs(5));
    assert_eq!(house.hears(&desk), needs(false, true));
    house.gives_nothing();
}

#[test]
fn an_app_that_holds_the_displays_keeps_all_cores_until_it_lets_go() {
    let house = House::start();
    let desk = Desk::start(&["640x480"]);
    let mut app = App::new(desk.connect_as(Client::App).connection.clone());
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), 0xff20_4060);
    let manager = app.bind::<ZwpIdleInhibitManagerV1>();
    let hold = manager.create_inhibitor(&window.surface, &app.handle, ());
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(Duration::from_secs(5));
    assert_eq!(house.hears(&desk), needs(true, false));
    hold.destroy();
    app.sync();
    desk.frame();
    assert_eq!(house.hears(&desk), needs(false, false));
    house.gives(&EFFICIENT);
}
