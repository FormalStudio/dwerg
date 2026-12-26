//! What a screen reader hears of the bars, over a bus that stands in for the session's and for that of AT-SPI.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    thread::sleep,
    time::Duration,
};

use async_io::block_on;
use dwerg_comp::control;
use zbus::{
    Connection,
    connection::Builder,
    interface,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use crate::stage::Scene;

const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";

/// Something that can be read: the name of its program on the bus, and its path.
type Place = (String, OwnedObjectPath);

/// A bus that ends with this.
pub struct Daemon {
    child: Child,
    _folder: tempfile::TempDir,
}

impl Daemon {
    /// With its address.
    pub fn start() -> (Self, String) {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("bus").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        #[allow(
            clippy::disallowed_methods,
            reason = "this process is no compositor that has to protect what it starts"
        )]
        let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        (Self { child, _folder: folder }, address)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

struct Status;

#[interface(name = "org.a11y.Status")]
impl Status {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        true
    }
}

/// Where programs say that they can be read.
struct Registry(Sender<Place>);

#[interface(name = "org.a11y.atspi.Socket")]
impl Registry {
    fn embed(&self, program: Place) -> (Place,) {
        self.0.send(program.clone()).unwrap();
        (program,)
    }
}

struct Reader {
    bus: Connection,
    programs: Receiver<Place>,
    _daemon: Daemon,
}

impl Reader {
    fn start() -> (Self, String) {
        let (daemon, address) = Daemon::start();
        let (tells, programs) = channel();
        let builder = Builder::address(&*address).unwrap();
        let builder = builder.serve_at("/org/a11y/bus", Status).unwrap().serve_at(ROOT, Registry(tells)).unwrap();
        let builder = builder.name("org.a11y.Bus").unwrap().name("org.a11y.atspi.Registry").unwrap();
        let bus = block_on(builder.build()).unwrap();
        (Self { bus, programs, _daemon: daemon }, address)
    }

    /// The names of all that is in something. What goes meanwhile has none.
    fn names(&self, (program, path): &Place) -> Vec<String> {
        let ask = |interface: &str, method: &str| {
            block_on(self.bus.call_method(Some(&**program), path, Some(interface), method, &()))
        };
        let properties = "org.freedesktop.DBus.Properties";
        let name = (ACCESSIBLE, "Name");
        let name = block_on(self.bus.call_method(Some(&**program), path, Some(properties), "Get", &name));
        let name = name.ok().and_then(|reply| reply.body().deserialize::<OwnedValue>().ok());
        let mut names: Vec<_> = name.and_then(|name| String::try_from(name).ok()).into_iter().collect();
        let children = ask(ACCESSIBLE, "GetChildren").ok();
        let children = children.and_then(|reply| reply.body().deserialize::<Vec<Place>>().ok()).unwrap_or_default();
        names.extend(children.iter().flat_map(|child| self.names(child)));
        names
    }
}

#[test]
fn a_screen_reader_hears_only_of_the_bars_that_are_there() {
    let (reader, address) = Reader::start();
    let bus = [format!("DBUS_SESSION_BUS_ADDRESS={address}"), format!("AT_SPI_BUS_ADDRESS={address}")];
    let environment = [&*bus[0], &*bus[1]];
    let stage = Scene { outputs: &["1280x720"; 2], environment: &environment, ..Scene::default() }.open();
    let shell = reader.programs.recv_timeout(Duration::from_secs(30)).unwrap();
    let bars = || reader.names(&shell).iter().filter(|name| *name == "Top Bar").count();
    let come_to = |count: usize| {
        stage.desk.until("the bars that can be heard", |_| bars() == count);
        sleep(Duration::from_millis(300));
        stage.settle();
        assert_eq!(bars(), count);
    };
    come_to(1);
    let settings = "appearance.style = \"dark\"\n";
    for (more, count) in [("bar.displays = \"all\"", 2), ("", 1)] {
        let toml = format!("{settings}{more}");
        std::fs::write(stage.folder().join("settings.toml"), &toml).unwrap();
        stage.desk.control(&control::Command::Settings { toml });
        come_to(count);
    }
}
