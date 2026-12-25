//! A compositor beside a bus of its own, on which a logind of the test's answers, or nobody.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    io::{BufRead, BufReader},
    os::unix::net::UnixListener,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use dwerg_bus::Places;
use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless, input::HandEvent};
use dwerg_test::program;
use tempfile::TempDir;
use zbus::{Connection, connection::Builder, fdo, interface, object_server::SignalEmitter, zvariant::OwnedObjectPath};

const ENTER: u32 = 28;
const SESSION: &str = "/org/freedesktop/login1/session/_37";

struct Daemon(Child);

impl Daemon {
    fn start(dir: &Path) -> Self {
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address(dir)]);
        #[allow(
            clippy::disallowed_methods,
            reason = "this process is no compositor that has to protect what it starts"
        )]
        let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self(child)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn address(dir: &Path) -> String {
    format!("unix:path={}", dir.join("bus").display())
}

fn key(compositor: &mut Compositor, key: u32, pressed: bool) {
    compositor.state().hands_did(HandEvent::Key { key, pressed });
}

type Hints = Arc<Mutex<Vec<bool>>>;

struct Manager;

#[interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    fn get_session(&self, id: &str) -> fdo::Result<OwnedObjectPath> {
        let known = id == "7";
        known.then(|| SESSION.try_into().unwrap()).ok_or(fdo::Error::Failed(format!("No session '{id}' known")))
    }
}

struct Session {
    hints: Hints,
    /// Policy can keep a user from saying it.
    refuses: bool,
}

#[interface(name = "org.freedesktop.login1.Session")]
impl Session {
    fn set_locked_hint(&self, locked: bool) -> fdo::Result<()> {
        self.hints.lock().unwrap().push(locked);
        if self.refuses { Err(fdo::Error::AccessDenied("no".into())) } else { Ok(()) }
    }

    #[zbus(signal)]
    async fn lock(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn unlock(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// logind, with a session that is named 7.
struct Logind {
    bus: Connection,
    hints: Hints,
}

impl Logind {
    fn start(dir: &Path) -> Self {
        Self::that(dir, false)
    }

    fn that(dir: &Path, refuses: bool) -> Self {
        let hints = Hints::default();
        let bus = async_io::block_on(async {
            let builder = Builder::address(&*address(dir)).unwrap().name("org.freedesktop.login1").unwrap();
            let builder = builder.serve_at("/org/freedesktop/login1", Manager).unwrap();
            let session = Session { hints: hints.clone(), refuses };
            builder.serve_at(SESSION, session).unwrap().build().await.unwrap()
        });
        Self { bus, hints }
    }

    fn signal(&self, lock: bool) {
        let emitter = SignalEmitter::new(&self.bus, SESSION).unwrap();
        async_io::block_on(async {
            if lock { Session::lock(&emitter).await } else { Session::unlock(&emitter).await }.unwrap();
        });
    }

    fn hints(&self) -> Vec<bool> {
        self.hints.lock().unwrap().clone()
    }
}

struct Machine {
    compositor: Compositor,
    dir: TempDir,
}

impl Machine {
    /// With a compositor that looks for its bus in `dir`.
    fn start(dir: TempDir, session: Option<&str>) -> Self {
        // SAFETY: this is the only thread there is yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
        std::fs::write(dir.path().join("mode"), "works").unwrap();
        let lock = vec![program("dwerg-lock").into(), dir.path().into()];
        let options = Options { clock: ClockKind::Real, lock, ..Options::default() };
        let outputs = ["640x480".parse().unwrap()];
        let mut compositor = Compositor::new(options, |_| Headless::open(&outputs, ClockKind::Real)).unwrap();
        let places = Places { system: Some(address(dir.path())), session: session.map(Into::into), user: None };
        compositor.connect_bus(|teller| dwerg_bus::start(places, teller)).unwrap();
        Self { compositor, dir }
    }

    fn until(&mut self, what: &str, mut so: impl FnMut(&mut Compositor) -> bool) {
        let begin = Instant::now();
        while !so(&mut self.compositor) {
            assert!(begin.elapsed() < Duration::from_secs(60), "never so: {what}");
            self.compositor.dispatch(Some(Duration::from_millis(5))).unwrap();
        }
    }

    /// Unlocks it as the user does.
    fn unlock(&mut self) {
        let keys = self.dir.path().join("keys");
        self.until("the lock hears keys", |compositor| {
            key(compositor, 30, true);
            key(compositor, 30, false);
            std::fs::read_to_string(&keys).is_ok_and(|keys| !keys.is_empty())
        });
        key(&mut self.compositor, ENTER, true);
        key(&mut self.compositor, ENTER, false);
        self.until("it is unlocked", |compositor| !compositor.state().is_locked());
        std::fs::remove_file(keys).unwrap();
    }

    /// A key locks, and the user gets in again.
    fn works_alone(&mut self) {
        let begin = Instant::now();
        self.compositor.state().lock();
        assert!(self.compositor.state().is_locked() && begin.elapsed() < Duration::from_millis(500));
        self.until("it is seen", |compositor| compositor.state().shows_lock());
        self.unlock();
    }
}

#[test]
fn logind_asks_for_the_lock_and_hears_when_it_is_seen_and_over() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it says that it is not locked", |_| logind.hints() == [false]);
    for round in 1..3 {
        logind.signal(true);
        machine.until("it is locked", |compositor| compositor.state().is_locked());
        machine.until("the hint is set", |_| logind.hints().len() == 2 * round);
        assert_eq!(logind.hints().last(), Some(&true));
        assert!(machine.compositor.state().shows_lock());
        logind.signal(false);
        let begin = Instant::now();
        machine.until("nothing comes of that", |_| begin.elapsed() > Duration::from_millis(300));
        assert!(machine.compositor.state().is_locked(), "nobody proved anything");
        machine.unlock();
        machine.until("the hint is gone", |_| logind.hints().len() == 2 * round + 1);
        assert_eq!(logind.hints().last(), Some(&false));
    }
}

#[test]
fn a_logind_that_takes_no_hint_is_listened_to_all_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::that(dir.path(), true);
    let mut machine = Machine::start(dir, Some("7"));
    for round in 0..2 {
        machine.until("it was told", |_| logind.hints().len() == 2 * round + 1);
        logind.signal(true);
        machine.until("it is locked", |compositor| compositor.state().is_locked());
        machine.unlock();
    }
}

#[test]
fn without_a_bus_a_session_or_an_answer_the_lock_works() {
    for (bus, session) in [("none", "7"), ("silent", "7"), ("empty", "7"), ("logind", "8")] {
        let dir = tempfile::tempdir().unwrap();
        let _silent = (bus == "silent").then(|| UnixListener::bind(dir.path().join("bus")).unwrap());
        let _daemon = matches!(bus, "empty" | "logind").then(|| Daemon::start(dir.path()));
        let _logind = (bus == "logind").then(|| Logind::start(dir.path()));
        Machine::start(dir, Some(session)).works_alone();
    }
    Machine::start(tempfile::tempdir().unwrap(), None).works_alone();
}

#[test]
fn a_bus_that_dies_is_found_again_and_told_what_is_so_then() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it is there", |_| logind.hints() == [false]);
    drop(daemon);
    machine.works_alone();
    machine.compositor.state().lock();
    let _daemon = Daemon::start(machine.dir.path());
    let logind = Logind::start(machine.dir.path());
    machine.until("the hint is set", |_| logind.hints().last() == Some(&true));
    machine.unlock();
    machine.until("the hint is gone", |_| logind.hints().last() == Some(&false));
    logind.signal(true);
    machine.until("it is locked", |compositor| compositor.state().is_locked());
}
