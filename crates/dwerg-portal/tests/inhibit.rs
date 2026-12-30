//! An app that holds something off through the portal, on a bus of the test's own with a compositor beside it.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
#![allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_bus::Places;
use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless, bus::End, input::HandEvent};
use dwerg_settings::Settings;
use zbus::{
    Connection, MatchRule, MessageStream,
    connection::Builder,
    export::ordered_stream::OrderedStreamExt,
    message::Type,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const BACKEND: &str = "org.freedesktop.impl.portal.desktop.dwerg";
const PATH: &str = "/org/freedesktop/portal/desktop";
const INHIBIT: &str = "org.freedesktop.impl.portal.Inhibit";
const FRONTEND: &str = "org.freedesktop.portal.Desktop";
const IDLE: u32 = 8;
const SESSION_END: &str = "org.dwerg.Portal.SessionEnd";
const SHELL: &str = "org.dwerg.Shell";
const COMPOSITOR: &str = "org.gnome.SessionManager";

struct Runs(Child);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

struct Machine {
    compositor: Compositor,
    address: String,
    /// Who had the names of the desktop before it started.
    first: Option<Other>,
    _runs: [Runs; 2],
    _dir: tempfile::TempDir,
}

impl Machine {
    /// Whose display goes off after a second.
    fn start() -> Self {
        Self::with("[power]\nscreen-off = 1\n[lock]\non-screen-off = false\n")
    }

    fn with(toml: &str) -> Self {
        Self::after(toml, |_| None)
    }

    /// With somebody on the bus before the desktop.
    fn after(toml: &str, first: impl FnOnce(&str) -> Option<Other>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", dir.path().join("bus").display());
        let mut daemon = Command::new("dbus-daemon");
        daemon.args(["--session", "--nofork", "--print-address", "--address", &address]).stdout(Stdio::piped());
        let mut daemon = Runs(daemon.spawn().unwrap());
        // It listens once it has said where.
        BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        let first = first(&address);
        // SAFETY: this is the only thread there is yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
        let layers = [(dwerg_settings::Origin::User, toml.to_owned())];
        let (settings, mistakes) = Settings::from_layers(layers, &Settings::default());
        assert!(mistakes.is_empty());
        let options = Options { clock: ClockKind::Real, ..Options::default() };
        let outputs = ["640x480".parse().unwrap()];
        let mut compositor = Compositor::new(options, |_| Headless::open(&outputs, ClockKind::Real)).unwrap();
        compositor.state().set_settings(settings);
        let places = Places { system: Some("unix:path=/nowhere".into()), user: Some(address.clone()), session: None };
        compositor.connect_bus(|teller| dwerg_bus::start(places, teller)).unwrap();
        let mut portal = Command::new(env!("CARGO_BIN_EXE_dwerg-portal"));
        portal.env("DBUS_SESSION_BUS_ADDRESS", &address).env("HOME", dir.path());
        portal.env("WAYLAND_DISPLAY", compositor.socket());
        let portal = Runs(portal.spawn().unwrap());
        let mut machine = Self { compositor, address, first, _runs: [portal, daemon], _dir: dir };
        let bus = machine.connects();
        let names = block_on(zbus::fdo::DBusProxy::new(&bus)).unwrap();
        machine.until("the names are there", |_| {
            let all = [COMPOSITOR, "org.gnome.ScreenSaver", BACKEND];
            all.into_iter().all(|name| block_on(names.name_has_owner(name.try_into().unwrap())).unwrap())
        });
        machine
    }

    fn connects(&self) -> Connection {
        block_on(Builder::address(&*self.address).unwrap().build()).unwrap()
    }

    fn shell(&self) -> Connection {
        let bus = self.connects();
        block_on(bus.request_name(SHELL)).unwrap();
        bus
    }

    fn frontend(&self) -> Connection {
        let bus = Builder::address(&*self.address).unwrap().name(FRONTEND).unwrap();
        block_on(bus.build()).unwrap()
    }

    fn until(&mut self, what: &str, mut so: impl FnMut(&mut Self) -> bool) {
        let begin = Instant::now();
        while !so(self) {
            assert!(begin.elapsed() < Duration::from_secs(60), "never so: {what}");
            self.compositor.dispatch(Some(Duration::from_millis(5))).unwrap();
        }
    }

    /// Whether the display is still on two seconds after somebody was there.
    fn stays_on(&mut self) -> bool {
        for pressed in [true, false] {
            self.compositor.state().hands_did(HandEvent::Key { key: 30, pressed });
        }
        let begin = Instant::now();
        self.until("two seconds", |_| begin.elapsed() > Duration::from_secs(2));
        !self.compositor.state().are_all_dark()
    }
}

fn path(name: &str) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/{name}")).unwrap()
}

/// Holds idle off, as a request of this name.
fn inhibits(bus: &Connection, request: &str) {
    let options = HashMap::from([("reason", Value::from("a film"))]);
    let body = (path(request), "org.example.Player", "", IDLE, options);
    block_on(bus.call_method(Some(BACKEND), PATH, Some(INHIBIT), "Inhibit", &body)).unwrap();
}

#[test]
fn an_app_holds_idle_off_until_it_closes_or_the_frontend_goes_and_hears_of_the_lock() {
    let mut machine = Machine::start();
    let frontend = machine.frontend();
    assert!(!machine.stays_on());
    inhibits(&frontend, "one");
    assert!(machine.stays_on());
    let request = Some("org.freedesktop.impl.portal.Request");
    block_on(frontend.call_method(Some(BACKEND), path("one"), request, "Close", &())).unwrap();
    assert!(!machine.stays_on());

    let rule = MatchRule::builder().msg_type(Type::Signal).interface(INHIBIT).unwrap().build();
    let mut changes = block_on(MessageStream::for_match_rule(rule, &frontend, None)).unwrap();
    let body = (path("request"), path("monitor"), "org.example.Player", "");
    let made = block_on(frontend.call_method(Some(BACKEND), PATH, Some(INHIBIT), "CreateMonitor", &body)).unwrap();
    assert_eq!(made.body().deserialize::<u32>().unwrap(), 0);
    let change = block_on(changes.next()).unwrap().unwrap();
    let body = change.body();
    let (session, state) = body.deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>().unwrap();
    assert_eq!(session.as_str(), "/monitor");
    assert_eq!(bool::try_from(&state["screensaver-active"]), Ok(false));
    assert_eq!(u32::try_from(&state["session-state"]), Ok(1));

    inhibits(&frontend, "two");
    assert!(machine.stays_on());
    drop((changes, change));
    block_on(frontend.close()).unwrap();
    assert!(!machine.stays_on());
}

/// What an app that follows the session hears: whether the screensaver is active, and how the session is.
struct Follows(Receiver<(bool, u32)>);

impl Follows {
    fn start(frontend: &Connection) -> Self {
        let rule = MatchRule::builder().msg_type(Type::Signal).interface(INHIBIT).unwrap().build();
        let mut changes = block_on(MessageStream::for_match_rule(rule, frontend, None)).unwrap();
        let (tells, told) = channel();
        std::thread::spawn(move || {
            while let Some(Ok(change)) = block_on(changes.next()) {
                let body = change.body();
                let (_, state) = body.deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>().unwrap();
                let saver = bool::try_from(&state["screensaver-active"]).unwrap();
                if tells.send((saver, u32::try_from(&state["session-state"]).unwrap())).is_err() {
                    break;
                }
            }
        });
        let body = (path("request"), path("monitor"), "org.example.Letters", "");
        block_on(frontend.call_method(Some(BACKEND), PATH, Some(INHIBIT), "CreateMonitor", &body)).unwrap();
        Self(told)
    }

    fn next(&self, machine: &mut Machine) -> (bool, u32) {
        let mut next = None;
        machine.until("the app hears something", |_| {
            next = self.0.try_recv().ok();
            next.is_some()
        });
        next.unwrap()
    }
}

/// Says something of the end of the session, as the shell does, and how long the answer took.
fn says(bus: &Connection, what: &str) -> Duration {
    let begin = Instant::now();
    block_on(bus.call_method(Some(BACKEND), PATH, Some(SESSION_END), what, &())).unwrap();
    begin.elapsed()
}

#[test]
fn an_app_is_asked_before_the_session_ends_and_hears_what_becomes_of_it() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));

    // The question waits for the app, which holds the end up first.
    let shell = machine.shell();
    let asks = {
        let shell = shell.clone();
        std::thread::spawn(move || says(&shell, "Asks"))
    };
    assert_eq!(follows.next(&mut machine), (false, 2));
    assert!(!asks.is_finished(), "nobody has answered yet");
    block_on(frontend.call_method(Some(BACKEND), PATH, Some(INHIBIT), "QueryEndResponse", &(path("monitor"),)))
        .unwrap();
    let took = asks.join().unwrap();
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert!(says(&shell, "Asks") < Duration::from_secs(1), "it is the same question");
    says(&shell, "Stays");
    assert_eq!(follows.next(&mut machine), (false, 1));

    // One that says nothing holds nothing up for longer than its second, and a shell that goes asks for nothing.
    let took = says(&shell, "Asks");
    assert!(took >= Duration::from_millis(900), "{took:?}");
    assert_eq!(follows.next(&mut machine), (false, 2));
    block_on(shell.close()).unwrap();
    assert_eq!(follows.next(&mut machine), (false, 1));

    machine.compositor.state().end_session(End::LogOut);
    // The lock is the picture that stays, and is told as well.
    while follows.next(&mut machine).1 != 3 {}

    // Another shell can not take back what the compositor has begun.
    let shell = machine.shell();
    says(&shell, "Stays");
    says(&shell, "Asks");
    let begin = Instant::now();
    machine.until("half a second", |_| begin.elapsed() > Duration::from_millis(500));
    assert!(follows.0.try_iter().all(|(_, session)| session == 3));
}

/// The name of the error that saying this has, or `ok`.
fn answer(bus: &Connection, what: &str) -> String {
    match block_on(bus.call_method(Some(BACKEND), PATH, Some(SESSION_END), what, &())) {
        Ok(_) => "ok".into(),
        Err(zbus::Error::MethodError(name, ..)) => name.rsplit('.').next().unwrap().to_owned(),
        Err(error) => panic!("{error}"),
    }
}

const REFUSED: &str = "AccessDenied";

/// Another process with names of the desktop, for as long as this is there.
struct Other {
    stdin: Option<ChildStdin>,
    says: Receiver<String>,
    child: Child,
}

impl Other {
    /// As a child of this process, which has the compositor, or further down.
    fn start(address: &str, names: &[&str], is_child: bool) -> Self {
        let own = std::env::current_exe().unwrap();
        let mut command = if is_child {
            Command::new(own)
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", r#""$0" "$@"; exit"#]).arg(own);
            command
        };
        command.args(["--exact", "another_process", "--ignored", "--nocapture"]);
        command.env("OTHERS_BUS", address).env("OTHERS_NAMES", names.join(" "));
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (tells, says) = channel();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        std::thread::spawn(move || {
            let said = lines.map_while(Result::ok).filter_map(|line| Some(line.split_once("says ")?.1.to_owned()));
            said.for_each(|line| drop(tells.send(line)));
        });
        let other = Self { stdin: child.stdin.take(), says, child };
        assert_eq!(other.next(), "names");
        other
    }

    fn next(&self) -> String {
        self.says.recv_timeout(Duration::from_secs(60)).unwrap()
    }

    /// What it hears when it says each of these.
    fn answers(&mut self) -> [String; 3] {
        writeln!(self.stdin.as_mut().unwrap()).unwrap();
        ["Asks", "Stays", "Ends"].map(|_| self.next())
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        self.stdin.take();
        self.child.wait().unwrap();
    }
}

#[test]
#[ignore = "it is the other process of the tests below"]
fn another_process() {
    let Ok(address) = std::env::var("OTHERS_BUS") else { return };
    let bus = block_on(Builder::address(&*address).unwrap().build()).unwrap();
    for name in std::env::var("OTHERS_NAMES").unwrap().split(' ') {
        block_on(bus.request_name(name)).unwrap();
    }
    println!("says names");
    for _ in std::io::stdin().lines() {
        for what in ["Asks", "Stays", "Ends"] {
            println!("says {}", answer(&bus, what));
        }
    }
}

/// The question of a shell, which waits for its answer.
fn asks(shell: &Connection) -> std::thread::JoinHandle<Duration> {
    let shell = shell.clone();
    std::thread::spawn(move || says(&shell, "Asks"))
}

#[test]
fn a_stranger_says_nothing_of_the_end_of_the_session() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    let stranger = machine.connects();
    let is_refused = |bus: &Connection, all: &[&str]| {
        for what in all {
            assert_eq!(answer(bus, what), REFUSED, "{what}");
        }
    };
    // Nobody has the shell's name yet.
    is_refused(&stranger, &["Asks", "Stays", "Ends"]);
    let shell = machine.shell();
    let asked = asks(&shell);
    assert_eq!(follows.next(&mut machine), (false, 2), "it has heard nothing before that");
    is_refused(&stranger, &["Asks", "Stays", "Ends"]);
    is_refused(&shell, &["Ends"]);
    assert!(!asked.is_finished(), "the question is still open");
    asked.join().unwrap();
    says(&shell, "Stays");
    assert_eq!(follows.next(&mut machine), (false, 1), "it has heard nothing before that");
}

#[test]
fn a_question_ends_with_the_name_of_the_shell_that_asked_it() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    let shell = machine.shell();
    let asked = asks(&shell);
    assert_eq!(follows.next(&mut machine), (false, 2));
    block_on(shell.release_name(SHELL)).unwrap();
    assert_eq!(follows.next(&mut machine), (false, 1));
    asked.join().unwrap();
    assert_eq!(answer(&shell, "Asks"), REFUSED);

    let next = machine.shell();
    let asked = asks(&next);
    assert_eq!(follows.next(&mut machine), (false, 2));
    assert_eq!(answer(&shell, "Stays"), REFUSED);
    asked.join().unwrap();
    says(&next, "Stays");
    assert_eq!(follows.next(&mut machine), (false, 1));
}

#[test]
fn whoever_has_the_names_first_is_not_the_desktop_by_that() {
    let first = |address: &str| Some(Other::start(address, &[SHELL, COMPOSITOR], false));
    let mut machine = Machine::after("", first);
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    assert_eq!(machine.first.as_mut().unwrap().answers(), [REFUSED; 3]);

    // The real ones have no names, and are refused as well.
    let shell = machine.connects();
    block_on(shell.request_name_with_flags(SHELL, Default::default())).unwrap();
    assert_eq!(answer(&shell, "Asks"), REFUSED);
    machine.compositor.state().end_session(End::LogOut);
    let begin = Instant::now();
    machine.until("a second", |_| begin.elapsed() > Duration::from_secs(1));
    assert!(follows.0.try_iter().all(|(_, session)| session == 1));

    // The next in line is the shell.
    machine.first = None;
    machine.until("the shell has its name", |_| answer(&shell, "Stays") == "ok");
    asks(&shell).join().unwrap();
    assert_eq!(follows.next(&mut machine).1, 2);
}

#[test]
fn the_shell_is_a_process_that_the_compositor_started() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    let mut shell = Other::start(&machine.address, &[SHELL], true);
    assert_eq!(shell.answers(), ["ok", "ok", REFUSED]);
    assert_eq!([follows.next(&mut machine).1, follows.next(&mut machine).1], [2, 1]);
}

#[test]
fn an_app_hears_that_the_machine_refuses_to_go_off() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    // There is no logind here.
    machine.compositor.state().end_session(End::PowerOff);
    while follows.next(&mut machine).1 != 3 {}
    while follows.next(&mut machine).1 != 1 {}
}

#[test]
fn an_app_hears_of_the_screensaver_without_a_lock() {
    let mut machine = Machine::with("[power]\nscreensaver = 1\nscreen-off = 0\n[lock]\non-screensaver = false\n");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    while !follows.next(&mut machine).0 {}
    assert!(!machine.compositor.state().is_locked());
    for pressed in [true, false] {
        machine.compositor.state().hands_did(HandEvent::Key { key: 30, pressed });
    }
    assert_eq!(follows.next(&mut machine), (false, 1));
}
