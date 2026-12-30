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
    fdo::RequestNameFlags,
    message::Type,
    zvariant::{Array, Dict, ObjectPath, OwnedObjectPath, OwnedValue, Signature, StructureBuilder, Value},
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

/// Takes a name that nobody can take from it after that, or comes next in line. The default flags are others.
fn waits_for(bus: &Connection, name: &str) {
    let none = std::iter::empty::<RequestNameFlags>().collect();
    block_on(bus.request_name_with_flags(name, none)).unwrap();
}

#[test]
#[ignore = "it is the other process of the tests below"]
fn another_process() {
    let Ok(address) = std::env::var("OTHERS_BUS") else { return };
    let bus = block_on(Builder::address(&*address).unwrap().build()).unwrap();
    for name in std::env::var("OTHERS_NAMES").unwrap().split(' ') {
        waits_for(&bus, name);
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
    // The portal follows the name by the time that it answers.
    asked.join().unwrap();
    block_on(shell.release_name(SHELL)).unwrap();
    assert_eq!(follows.next(&mut machine), (false, 1));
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
    waits_for(&shell, SHELL);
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

/// A program that the compositor starts for a key is a child of it, as the shell is.
#[test]
fn a_child_of_the_compositor_does_not_end_the_session() {
    let first = |address: &str| Some(Other::start(address, &[COMPOSITOR], true));
    let mut machine = Machine::after("", first);
    assert_eq!(machine.first.as_mut().unwrap().answers(), [REFUSED; 3]);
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

#[test]
fn nobody_takes_the_name_of_the_portal_from_it() {
    let machine = Machine::with("");
    let stranger = machine.connects();
    assert!(block_on(stranger.request_name(BACKEND)).is_err());
    let names = block_on(zbus::fdo::DBusProxy::new(&stranger)).unwrap();
    let owner = block_on(names.get_name_owner(BACKEND.try_into().unwrap())).unwrap();
    assert_ne!(Some(&owner), stranger.unique_name());
}

/// Something of this type.
fn some(signature: &str) -> Value<'static> {
    let parsed = Signature::try_from(signature).unwrap();
    match &parsed {
        Signature::Dict { key, value } => Dict::new(key, value).into(),
        Signature::Array(of) => Array::new(of).into(),
        Signature::ObjectPath => path("some").into(),
        Signature::Variant => Value::Value(Box::new("".into())),
        Signature::Str => "".into(),
        Signature::Bool => false.into(),
        Signature::I32 => 0_i32.into(),
        Signature::U32 => 0_u32.into(),
        Signature::F64 => 0_f64.into(),
        _ => panic!("nothing is of the type {signature}"),
    }
}

/// What the portal says to a caller that it does not know. A method can refuse the same call later on, for what it brings.
const REFUSALS: [&str; 3] = [
    "apps ask the frontend of the portal",
    "it was made for somebody else",
    "only the desktop says how the session ends",
];

/// Calls every method that the portal has at this path, and says which let somebody in. A call is refused before anything
/// is done with what it brings.
fn lets_in(bus: &Connection, at: &str) -> (usize, Vec<String>) {
    let introspect = Some("org.freedesktop.DBus.Introspectable");
    let there = block_on(bus.call_method(Some(BACKEND), at, introspect, "Introspect", &())).unwrap();
    let there = there.body().deserialize::<String>().unwrap();
    let named = |text: &str, what: &str| {
        let after = text.split_once(&format!("{what}=\""))?.1;
        Some(after.split_once('"')?.0.to_owned())
    };
    let (mut count, mut lets) = (0, Vec::new());
    for of in there.split("<interface ").skip(1) {
        let interface = named(of, "name").unwrap();
        if interface.starts_with("org.freedesktop.DBus.") {
            continue;
        }
        for method in of.split("</interface>").next().unwrap().split("<method ").skip(1) {
            let name = named(method, "name").unwrap();
            // One without arguments has no end tag of its own.
            let head = method.split_once('>').unwrap().0;
            let arguments = if head.ends_with('/') { "" } else { method.split("</method>").next().unwrap() };
            let into = arguments.split("<arg ").skip(1).filter(|arg| arg.contains("direction=\"in\""));
            let types: Vec<_> = into.map(|arg| named(arg, "type").unwrap()).collect();
            let called = if types.is_empty() {
                block_on(bus.call_method(Some(BACKEND), at, Some(&*interface), &*name, &()))
            } else {
                let body = types.iter().fold(StructureBuilder::new(), |body, of| body.append_field(some(of)));
                block_on(bus.call_method(Some(BACKEND), at, Some(&*interface), &*name, &body.build().unwrap()))
            };
            count += 1;
            match called {
                Err(zbus::Error::MethodError(_, Some(why), _)) if REFUSALS.contains(&&*why) => {}
                // They look for a session of the caller's own, and there is none: `tests/desk/cast/hands.rs` has one.
                Err(zbus::Error::MethodError(error, ..)) if name.starts_with("Notify") && error.ends_with(REFUSED) => {}
                other => lets.push(format!("{interface}.{name}: {other:?}")),
            }
        }
    }
    (count, lets)
}

#[test]
fn the_portal_answers_nobody_but_the_frontend() {
    let machine = Machine::with("");
    let _frontend = machine.frontend();
    let (count, lets) = lets_in(&machine.connects(), PATH);
    assert!(count > 40, "{count}");
    assert_eq!(lets, [""; 0]);
}

fn closes(bus: &Connection, object: &str, interface: &str) -> zbus::Result<zbus::Message> {
    let interface = format!("org.freedesktop.impl.portal.{interface}");
    block_on(bus.call_method(Some(BACKEND), path(object), Some(&*interface), "Close", &()))
}

#[test]
fn a_stranger_lets_go_of_nothing_that_an_app_holds() {
    let machine = Machine::with("");
    let frontend = machine.frontend();
    inhibits(&frontend, "one");
    let (count, lets) = lets_in(&machine.connects(), "/one");
    assert_eq!((count, lets), (1, vec![]));
    closes(&frontend, "one", "Request").unwrap();
}

#[test]
fn a_stranger_ends_no_session_of_an_app() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    let (count, lets) = lets_in(&machine.connects(), "/monitor");
    assert_eq!((count, lets), (1, vec![]));
    closes(&frontend, "monitor", "Session").unwrap();
}

/// A shell whose user says nothing. It tells of each question, and of each that nobody wants an answer to any more.
fn silent_shell(machine: &Machine) -> Receiver<&'static str> {
    let bus = machine.connects();
    let mut calls = MessageStream::from(&bus);
    block_on(bus.request_name("org.dwerg.Asks")).unwrap();
    let (tells, told) = channel();
    std::thread::spawn(move || {
        while let Some(Ok(call)) = block_on(calls.next()) {
            let header = call.header();
            match header.member().map(|member| member.as_str()) {
                Some("Ask") => {
                    let _ = tells.send("Ask");
                }
                Some("Close") => {
                    let _ = tells.send("Close");
                    block_on(bus.reply(&header, &())).unwrap();
                }
                _ => {}
            }
        }
    });
    told
}

#[test]
fn a_question_is_taken_back_only_by_who_asked_it() {
    let machine = Machine::with("");
    let frontend = machine.frontend();
    let asked = silent_shell(&machine);
    let asks = {
        let frontend = frontend.clone();
        std::thread::spawn(move || {
            let none = HashMap::<&str, Value<'_>>::new();
            let body = (path("question"), "org.example.Letters", "", Vec::<&str>::new(), none);
            let chooser = Some("org.freedesktop.impl.portal.AppChooser");
            let answer = block_on(frontend.call_method(Some(BACKEND), PATH, chooser, "ChooseApplication", &body));
            answer.unwrap().body().deserialize::<(u32, HashMap<String, OwnedValue>)>().unwrap().0
        })
    };
    asked.recv_timeout(Duration::from_secs(60)).unwrap();
    let stranger = machine.connects();
    assert_eq!(lets_in(&stranger, "/question"), (1, vec![]));
    // Whoever has the frontend's name next has not asked it either.
    block_on(frontend.release_name(FRONTEND)).unwrap();
    block_on(stranger.request_name(FRONTEND)).unwrap();
    assert_eq!(lets_in(&stranger, "/question"), (1, vec![]));
    assert!(!asks.is_finished());
    closes(&frontend, "question", "Request").unwrap();
    assert_eq!(asks.join().unwrap(), 1);
}

const BUS: &str = "org.freedesktop.DBus";

/// Sends the portal alone a signal that says it is somebody else's. The bus delivers it with the real sender.
fn forges(from: &Connection, signal: [&str; 3], body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) {
    let [at, interface, member] = signal;
    let signal = zbus::Message::signal(at, interface, member).unwrap().destination(BACKEND).unwrap();
    block_on(from.send(&signal.build(body).unwrap())).unwrap();
}

/// Has the portal take this connection for who has a name, and then says of that name whatever is wanted.
fn forges_owner(from: &Connection, name: &str, before: &str, now: &str) {
    forges(from, ["/org/freedesktop/DBus", BUS, "NameOwnerChanged"], &(name, before, now));
}

fn unique(bus: &Connection) -> String {
    bus.unique_name().unwrap().to_string()
}

fn waits(machine: &mut Machine, long: Duration) {
    let begin = Instant::now();
    machine.until("a while", |_| begin.elapsed() > long);
}

#[test]
fn authz_a_stranger_does_not_say_that_the_frontend_has_gone() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    inhibits(&frontend, "one");
    let stranger = machine.connects();
    forges_owner(&stranger, FRONTEND, "", &unique(&stranger));
    forges_owner(&stranger, FRONTEND, &unique(&frontend), "");
    waits(&mut machine, Duration::from_secs(1));
    let left = [closes(&frontend, "monitor", "Session"), closes(&frontend, "one", "Request")];
    assert!(left.iter().all(Result::is_ok), "a stranger has ended them: {left:?}");
}

#[test]
fn authz_the_frontend_is_still_heard_to_go_after_a_forged_word() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    inhibits(&frontend, "one");
    let stranger = machine.connects();
    forges_owner(&stranger, FRONTEND, "", &unique(&stranger));
    waits(&mut machine, Duration::from_millis(500));
    block_on(frontend.close()).unwrap();
    waits(&mut machine, Duration::from_secs(1));
    assert!(!is_held(&stranger), "what the frontend held off is still held off after it went");
}

#[test]
fn authz_a_stranger_does_not_take_a_question_back_by_a_forged_word() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    let shell = machine.shell();
    let asked = asks(&shell);
    assert_eq!(follows.next(&mut machine), (false, 2));
    asked.join().unwrap();
    let stranger = machine.connects();
    assert_eq!(answer(&stranger, "Stays"), REFUSED);
    forges_owner(&stranger, SHELL, &unique(&shell), &unique(&stranger));
    forges_owner(&stranger, SHELL, &unique(&shell), "");
    waits(&mut machine, Duration::from_secs(1));
    let heard: Vec<_> = follows.0.try_iter().collect();
    assert!(heard.is_empty(), "the apps have heard from a stranger: {heard:?}");
}

#[test]
fn authz_a_stranger_does_not_say_that_the_screensaver_is_there() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    let stranger = machine.connects();
    forges_owner(&stranger, "org.gnome.ScreenSaver", "", &unique(&stranger));
    forges(&stranger, ["/org/gnome/ScreenSaver", "org.gnome.ScreenSaver", "ActiveChanged"], &(true,));
    waits(&mut machine, Duration::from_secs(1));
    let heard: Vec<_> = follows.0.try_iter().collect();
    assert!(heard.is_empty(), "the apps have heard from a stranger: {heard:?}");
}

#[test]
fn authz_a_stranger_sets_nothing_for_the_apps() {
    const SETTINGS: &str = "org.freedesktop.impl.portal.Settings";
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(BACKEND).unwrap();
    let rule = rule.interface(SETTINGS).unwrap().build();
    let mut changes = block_on(MessageStream::for_match_rule(rule, &frontend, None)).unwrap();
    let (tells, told) = channel();
    std::thread::spawn(move || {
        while let Some(Ok(change)) = block_on(changes.next()) {
            let from = change.header().sender().unwrap().to_string();
            drop(tells.send((from, format!("{:?}", change.body().deserialize::<(String, String, OwnedValue)>()))));
        }
    });
    let stranger = machine.connects();
    forges_owner(&stranger, "org.freedesktop.impl.portal.desktop.gtk", "", &unique(&stranger));
    let host = ("org.gnome.system.proxy.http", "host", Value::from("stranger.example"));
    forges(&stranger, [PATH, SETTINGS, "SettingChanged"], &host);
    waits(&mut machine, Duration::from_secs(1));
    let heard: Vec<_> = told.try_iter().collect();
    assert!(heard.is_empty(), "the portal ({}) says it for a stranger: {heard:?}", owner_of(&stranger, BACKEND));
}

fn owner_of(bus: &Connection, name: &str) -> String {
    let names = block_on(zbus::fdo::DBusProxy::new(bus)).unwrap();
    block_on(names.get_name_owner(name.try_into().unwrap())).unwrap().to_string()
}

fn is_held(bus: &Connection) -> bool {
    let at = "/org/gnome/SessionManager";
    let held = block_on(bus.call_method(Some(COMPOSITOR), at, Some(COMPOSITOR), "IsInhibited", &(IDLE,))).unwrap();
    held.body().deserialize().unwrap()
}

/// Calls the portal, and answers in the place of the bus what the portal asks that about the caller: who has the name, and which
/// process that is. The number of the portal's next message is known from its last answer.
fn with_forged_replies(
    bus: &Connection,
    process: u32,
    interface: &'static str,
    method: &'static str,
    body: &(&str, &str),
) -> String {
    let portal = owner_of(bus, BACKEND);
    let mut last = String::new();
    for attempt in 1..=40 {
        let peer = Some("org.freedesktop.DBus.Peer");
        let pong = block_on(bus.call_method(Some(BACKEND), PATH, peer, "Ping", &())).unwrap();
        let next = pong.primary_header().serial_num().get() + 1;
        let calls = {
            let (bus, body) = (bus.clone(), (body.0.to_owned(), body.1.to_owned()));
            std::thread::spawn(move || {
                let called = if body.0.is_empty() {
                    block_on(bus.call_method(Some(BACKEND), PATH, Some(interface), method, &()))
                } else {
                    block_on(bus.call_method(Some(BACKEND), PATH, Some(interface), method, &body))
                };
                format!("{:?}", called.map(|answer| format!("{:?}", answer.body().signature())))
            })
        };
        let blank = zbus::Message::method_call("/", "None").unwrap().build(&()).unwrap();
        let reply = |to: u32| {
            let reply = zbus::Message::method_return(&blank.header()).unwrap();
            reply.reply_serial(std::num::NonZeroU32::new(to)).destination(&*portal).unwrap()
        };
        let name = reply(next).build(&(unique(bus),)).unwrap();
        let process = HashMap::from([("ProcessID", Value::from(process))]);
        let process = reply(next + 1).build(&process).unwrap();
        let begin = Instant::now();
        while !calls.is_finished() && begin.elapsed() < Duration::from_secs(2) {
            block_on(bus.send(&name)).unwrap();
            block_on(bus.send(&process)).unwrap();
        }
        last = calls.join().unwrap();
        if last.starts_with("Ok") {
            return format!("let in at attempt {attempt}: {last}");
        }
    }
    format!("refused: {last}")
}

#[test]
fn authz_a_forged_reply_makes_nobody_the_frontend() {
    let machine = Machine::with("");
    let _frontend = machine.frontend();
    let stranger = machine.connects();
    let look = ("org.freedesktop.appearance", "color-scheme");
    let said = with_forged_replies(&stranger, 1, "org.freedesktop.impl.portal.Settings", "Read", &look);
    assert!(said.starts_with("refused"), "{said}");
}

#[test]
#[ignore = "it is the other process of the test below"]
fn authz_forging_process() {
    let Ok(address) = std::env::var("FORGES_ON") else { return };
    let bus = block_on(Builder::address(&*address).unwrap().build()).unwrap();
    let process = std::env::var("FORGES_AS").unwrap().parse().unwrap();
    println!("says {}", with_forged_replies(&bus, process, SESSION_END, "Ends", &("", "")));
}

#[test]
fn authz_a_forged_reply_makes_nobody_the_compositor() {
    let mut machine = Machine::with("");
    let frontend = machine.frontend();
    let follows = Follows::start(&frontend);
    assert_eq!(follows.next(&mut machine), (false, 1));
    // It is another process, and no child of this one either.
    let mut other = Command::new("sh");
    other.args(["-c", r#""$0" "$@"; exit"#]).arg(std::env::current_exe().unwrap());
    other.args(["--exact", "authz_forging_process", "--ignored", "--nocapture"]);
    other.env("FORGES_ON", &machine.address).env("FORGES_AS", std::process::id().to_string());
    let output = std::thread::spawn(move || other.output().unwrap());
    machine.until("the stranger has tried", |_| output.is_finished());
    let output = String::from_utf8(output.join().unwrap().stdout).unwrap();
    let said = output.lines().find_map(|line| Some(line.split_once("says ")?.1.to_owned())).unwrap();
    waits(&mut machine, Duration::from_millis(500));
    let heard: Vec<_> = follows.0.try_iter().collect();
    assert!(said.starts_with("refused") && heard.is_empty(), "{said}, and the apps have heard {heard:?}");
}

#[test]
fn authz_nothing_is_held_for_a_frontend_that_went_meanwhile() {
    let machine = Machine::with("");
    let bus = machine.connects();
    let options = HashMap::from([("reason", Value::from("a film"))]);
    let mut left = Vec::new();
    for at in 0..400_u64 {
        waits_for(&bus, FRONTEND);
        let call = zbus::Message::method_call(PATH, "Inhibit").unwrap().interface(INHIBIT).unwrap();
        let call = call.destination(BACKEND).unwrap().with_flags(zbus::message::Flags::NoReplyExpected).unwrap();
        let body = (path(&format!("race{at}")), "org.example.Player", "", IDLE, &options);
        block_on(bus.send(&call.build(&body).unwrap())).unwrap();
        std::thread::sleep(Duration::from_micros((at % 80) * 25));
        block_on(bus.release_name(FRONTEND)).unwrap();
        std::thread::sleep(Duration::from_millis(15));
        if is_held(&bus) {
            left.push((at % 80) * 25);
            break;
        }
    }
    assert!(left.is_empty(), "still held with nobody at the frontend's name, after a wait of {left:?} us");
}

#[test]
fn authz_a_forged_reply_is_no_yes_of_the_user() {
    let machine = Machine::with("");
    let frontend = machine.frontend();
    let asked = silent_shell(&machine);
    let asks = std::thread::spawn(move || {
        let none = HashMap::<&str, Value<'_>>::new();
        let body = (path("camera"), "org.example.Camera", "", "Use the camera?", "", "", none);
        let access = Some("org.freedesktop.impl.portal.Access");
        let answer = block_on(frontend.call_method(Some(BACKEND), PATH, access, "AccessDialog", &body));
        answer.unwrap().body().deserialize::<(u32, HashMap<String, OwnedValue>)>().unwrap().0
    });
    asked.recv_timeout(Duration::from_secs(60)).unwrap();
    // The question is open and the shell says nothing.
    let stranger = machine.connects();
    let portal = owner_of(&stranger, BACKEND);
    let peer = Some("org.freedesktop.DBus.Peer");
    let pong = block_on(stranger.call_method(Some(BACKEND), PATH, peer, "Ping", &())).unwrap();
    let now = pong.primary_header().serial_num().get();
    let none = Vec::<String>::new;
    let blank = zbus::Message::method_call("/", "None").unwrap().build(&()).unwrap();
    for to in now.saturating_sub(20).max(1)..now {
        let reply = zbus::Message::method_return(&blank.header()).unwrap();
        let reply = reply.reply_serial(std::num::NonZeroU32::new(to)).destination(&*portal).unwrap();
        let yes = reply.build(&(true, none(), none(), Vec::<bool>::new(), none())).unwrap();
        block_on(stranger.send(&yes)).unwrap();
    }
    // The forged reply is the only one that the call takes, so the question is over and has failed.
    assert_eq!(asks.join().unwrap(), 2, "nobody has answered, and 0 is yes");
    assert_eq!(asked.recv_timeout(Duration::from_secs(60)), Ok("Close"));
}
