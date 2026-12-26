//! What the user is told on their own bus, where a notification service of the test's listens.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::Duration,
};

use dwerg_bus::Places;
use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless, bus::End};
use zbus::{Connection, connection::Builder, interface, zvariant::OwnedValue};

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

struct Notifications(Sender<String>);

#[interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    fn notify(
        &self,
        _app: &str,
        _replaces: u32,
        _icon: &str,
        title: &str,
        _text: &str,
        _actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        _for_ms: i32,
    ) -> u32 {
        self.0.send(title.into()).unwrap();
        1
    }
}

fn listens(address: &str) -> (Connection, Receiver<String>) {
    let (told, hears) = channel();
    let bus = async_io::block_on(async {
        let builder = Builder::address(address).unwrap().name("org.freedesktop.Notifications").unwrap();
        builder.serve_at("/org/freedesktop/Notifications", Notifications(told)).unwrap().build().await.unwrap()
    });
    (bus, hears)
}

#[test]
fn the_user_is_told_when_the_input_method_hangs_or_the_machine_cannot_shut_down() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: this is the only thread there is yet.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
    let address = format!("unix:path={}", dir.path().join("bus").display());
    let mut command = Command::new("dbus-daemon");
    command.args(["--session", "--nofork", "--print-address", "--address", &address]);
    #[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
    let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
    // It listens once it has said where.
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
    let _daemon = Daemon(child);

    let options = Options { clock: ClockKind::Real, ..Options::default() };
    let outputs = ["640x480".parse().unwrap()];
    let mut compositor = Compositor::new(options, |_| Headless::open(&outputs, ClockKind::Real)).unwrap();
    let (_service, hears) = listens(&address);
    // Both connections go to the private daemon. Nobody there offers logind.
    let places = Places { user: Some(address.clone()), system: Some(address), session: None };
    let next = || hears.recv_timeout(Duration::from_secs(60)).unwrap();
    compositor
        .connect_bus(|teller| {
            let mut bus = dwerg_bus::start(places, teller)?;
            bus.input_method_hangs();
            assert_eq!(next(), "Input Method Not Responding");
            bus.end_session(End::Restart);
            assert_eq!(next(), "The computer could not be restarted");
            bus.end_session(End::PowerOff);
            assert_eq!(next(), "The computer could not be turned off");
            Ok(bus)
        })
        .unwrap();
}
