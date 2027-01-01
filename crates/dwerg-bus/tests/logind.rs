//! A compositor beside a bus of its own, on which a logind of the test's answers, or nobody.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    cell::RefCell,
    ffi::OsString,
    io::{BufRead, BufReader, Read},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use dwerg_bus::Places;
use dwerg_comp::{
    ClockKind, Compositor, Options,
    a11y::keys::KeyEvent,
    backend::headless::Headless,
    bus::{Bus, End, Needs, Sleep},
    input::HandEvent,
    lock::Why,
};
use dwerg_settings::{Origin, Settings};
use dwerg_test::{ScriptedClient, program};
use tempfile::TempDir;
use zbus::{
    Connection,
    connection::Builder,
    export::ordered_stream::OrderedStreamExt,
    fdo, interface,
    object_server::SignalEmitter,
    zvariant::{OwnedFd, OwnedObjectPath},
};

const ENTER: u32 = 28;
const SUPER: u32 = 125;
const L: u32 = 38;
/// `KEY_POWER` of `linux/input-event-codes.h`.
const POWER: u32 = 116;
/// What a program asks for that the machine is to stay awake for.
const SUSPEND: u32 = 4;
const MANAGER: &str = "/org/freedesktop/login1";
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

/// An inhibitor that somebody has, by what it is for and how it holds that up.
struct Inhibitor {
    what: (String, String),
    /// Ends when the other side lets go of its end.
    held: UnixStream,
}

impl Inhibitor {
    fn is_held(&mut self) -> bool {
        self.held.set_nonblocking(true).unwrap();
        self.held.read(&mut [0]).is_err()
    }
}

/// What logind was asked for.
#[derive(Clone, Default)]
struct Asked {
    inhibitors: Arc<Mutex<Vec<Inhibitor>>>,
    /// Whether it still says that the machine is about to sleep, when it is asked.
    prepares: Arc<Mutex<bool>>,
    suspends: Arc<Mutex<u32>>,
    /// What logind says to whether the machine can hibernate.
    can: Arc<Mutex<&'static str>>,
    hibernates: Arc<Mutex<Vec<&'static str>>>,
    /// How long it is until logind answers that.
    takes: Arc<Mutex<Duration>>,
    ends: Arc<Mutex<u32>>,
    restarts: Arc<Mutex<u32>>,
    /// logind thinks about that one until this is false.
    thinks: Arc<Mutex<bool>>,
    stops: Arc<Mutex<Vec<Stop>>>,
    stop_reply: Arc<Mutex<StopReply>>,
    /// What the inhibitors of all users hold off.
    blocks: Arc<Mutex<&'static str>>,
    /// Whose they are, by how much the number is over our own.
    of: Arc<Mutex<u32>>,
}

impl Asked {
    fn check_stop(&self) {
        let stops = self.stops.lock().unwrap();
        let [stop] = &stops[..] else { panic!("expected one stop job, got {stops:?}") };
        assert_eq!(stop.unit, "graphical-session.target");
        assert_eq!(stop.mode, "replace");
        assert!(stop.expects_reply, "the caller did not ask for a job path");
        assert!(stop.known, "systemd could not identify the caller");
    }

    /// How many inhibitors for this are held.
    fn held(&self, what: &str, mode: &str) -> usize {
        let mut all = self.inhibitors.lock().unwrap();
        all.iter_mut()
            .filter(|i| i.what.0 == what && i.what.1 == mode)
            .filter_map(|i| i.is_held().then_some(()))
            .count()
    }

    /// How often one was taken for this, held or not.
    fn taken(&self, what: &str) -> usize {
        self.inhibitors.lock().unwrap().iter().filter(|i| i.what.0 == what).count()
    }

    fn holds_up_sleep(&self) -> bool {
        self.held("sleep", "delay") == 1
    }
}

#[derive(Debug)]
struct Stop {
    unit: String,
    mode: String,
    expects_reply: bool,
    known: bool,
}

#[derive(Clone, Copy, Default)]
enum StopReply {
    #[default]
    Accept,
    Refuse,
    Silent,
}

struct Systemd(Asked);

#[interface(name = "org.freedesktop.systemd1.Manager")]
impl Systemd {
    async fn stop_unit(
        &self,
        unit: String,
        mode: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> fdo::Result<OwnedObjectPath> {
        let sender = header.sender().unwrap().clone();
        let names = fdo::DBusProxy::new(bus).await.unwrap();
        let known = names.get_connection_unix_user(sender.into()).await.is_ok();
        let expects_reply = !header.primary().flags().contains(zbus::message::Flags::NoReplyExpected);
        self.0.stops.lock().unwrap().push(Stop { unit, mode, expects_reply, known });
        let reply = *self.0.stop_reply.lock().unwrap();
        match reply {
            StopReply::Accept => Ok("/org/freedesktop/systemd1/job/1".try_into().unwrap()),
            StopReply::Refuse => Err(fdo::Error::AccessDenied("no".into())),
            StopReply::Silent => std::future::pending().await,
        }
    }
}

struct Manager(Asked);

#[interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    fn get_session(&self, id: &str) -> fdo::Result<OwnedObjectPath> {
        let known = id == "7";
        known.then(|| SESSION.try_into().unwrap()).ok_or(fdo::Error::Failed(format!("No session '{id}' known")))
    }

    fn inhibit(&self, what: String, _who: &str, _why: &str, mode: String) -> OwnedFd {
        let (held, theirs) = UnixStream::pair().unwrap();
        self.0.inhibitors.lock().unwrap().push(Inhibitor { what: (what, mode), held });
        std::os::fd::OwnedFd::from(theirs).into()
    }

    async fn suspend(&self, _interactive: bool) {
        let takes = {
            *self.0.suspends.lock().unwrap() += 1;
            *self.0.takes.lock().unwrap()
        };
        async_io::Timer::after(takes).await;
    }

    fn can_hibernate(&self) -> &str {
        *self.0.can.lock().unwrap()
    }

    fn can_suspend_then_hibernate(&self) -> &str {
        *self.0.can.lock().unwrap()
    }

    fn hibernate(&self, _interactive: bool) {
        self.0.hibernates.lock().unwrap().push("at once");
    }

    fn suspend_then_hibernate(&self, _interactive: bool) {
        self.0.hibernates.lock().unwrap().push("after a while");
    }

    async fn reboot(&self, interactive: bool) -> fdo::Result<()> {
        assert!(!interactive);
        *self.0.restarts.lock().unwrap() += 1;
        while *self.0.thinks.lock().unwrap() {
            async_io::Timer::after(Duration::from_millis(5)).await;
        }
        Err(fdo::Error::AccessDenied("no".into()))
    }

    fn power_off(&self, _interactive: bool) {
        *self.0.ends.lock().unwrap() += 1;
    }

    #[zbus(property)]
    fn block_inhibited(&self) -> &str {
        *self.0.blocks.lock().unwrap()
    }

    fn list_inhibitors(&self) -> Vec<(String, String, String, String, u32, u32)> {
        let (me, by) = (rustix::process::geteuid().as_raw(), *self.0.of.lock().unwrap());
        let held = |what: &str, how: &str, user| (what.into(), "Somebody".into(), "a test".into(), how.into(), user, 1);
        let blocks = *self.0.blocks.lock().unwrap();
        let blocks = (!blocks.is_empty()).then(|| held(blocks, "block", me + by));
        // One that only delays holds nothing off.
        blocks.into_iter().chain([held("idle", "delay", me)]).collect()
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn preparing_for_sleep(&self) -> bool {
        *self.0.prepares.lock().unwrap()
    }

    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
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
    asked: Asked,
}

impl Logind {
    fn start(dir: &Path) -> Self {
        Self::that(dir, false)
    }

    fn that(dir: &Path, refuses: bool) -> Self {
        let (hints, asked) = (Hints::default(), Asked::default());
        let bus = async_io::block_on(async {
            let builder = Builder::address(&*address(dir)).unwrap().name("org.freedesktop.login1").unwrap();
            let builder = builder.name("org.freedesktop.systemd1").unwrap();
            let builder = builder.serve_at("/org/freedesktop/systemd1", Systemd(asked.clone())).unwrap();
            let builder = builder.serve_at(MANAGER, Manager(asked.clone())).unwrap();
            let session = Session { hints: hints.clone(), refuses };
            builder.serve_at(SESSION, session).unwrap().build().await.unwrap()
        });
        Self { bus, hints, asked }
    }

    fn signal(&self, lock: bool) {
        let emitter = SignalEmitter::new(&self.bus, SESSION).unwrap();
        async_io::block_on(async {
            if lock { Session::lock(&emitter).await } else { Session::unlock(&emitter).await }.unwrap();
        });
    }

    /// The machine is about to sleep, or is awake again.
    fn sleeps(&self, start: bool) {
        let emitter = SignalEmitter::new(&self.bus, MANAGER).unwrap();
        async_io::block_on(Manager::prepare_for_sleep(&emitter, start)).unwrap();
    }

    /// Somebody takes an inhibitor for this, or lets go of it.
    fn blocks(&self, what: &'static str) {
        *self.asked.blocks.lock().unwrap() = what;
        async_io::block_on(async {
            let manager = self.bus.object_server().interface::<_, Manager>(MANAGER).await.unwrap();
            manager.get().await.block_inhibited_changed(manager.signal_emitter()).await.unwrap();
        });
    }

    fn hints(&self) -> Vec<bool> {
        self.hints.lock().unwrap().clone()
    }

    /// Ends without another word, as a program does that stops.
    fn ends(self) {
        async_io::block_on(self.bus.close()).unwrap();
    }
}

struct Machine {
    compositor: Compositor,
    dir: TempDir,
}

impl Machine {
    /// With a compositor that looks for its bus in `dir`.
    fn start(dir: TempDir, session: Option<&str>) -> Self {
        Self::with(dir, session, |bus| bus)
    }

    fn with(dir: TempDir, session: Option<&str>, wrap: impl FnOnce(Box<dyn Bus>) -> Box<dyn Bus>) -> Self {
        // A laptop.
        Self::of(dir, &["640x480+notch=60x20"], session, wrap)
    }

    fn of(
        dir: TempDir,
        outputs: &[&str],
        session: Option<&str>,
        wrap: impl FnOnce(Box<dyn Bus>) -> Box<dyn Bus>,
    ) -> Self {
        Self::with_shell(dir, outputs, session, wrap, Vec::new())
    }

    fn with_shell(
        dir: TempDir,
        outputs: &[&str],
        session: Option<&str>,
        wrap: impl FnOnce(Box<dyn Bus>) -> Box<dyn Bus>,
        shell: Vec<OsString>,
    ) -> Self {
        // SAFETY: this is the only thread there is yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
        std::fs::write(dir.path().join("mode"), "works").unwrap();
        let lock = vec![program("dwerg-lock").into(), dir.path().into()];
        let options = Options { clock: ClockKind::Real, lock, shell, ..Options::default() };
        let outputs: Vec<_> = outputs.iter().map(|output| output.parse().unwrap()).collect();
        let mut compositor = Compositor::new(options, |_| Headless::open(&outputs, ClockKind::Real)).unwrap();
        let places = Places {
            system: Some(address(dir.path())),
            user: Some(address(dir.path())),
            session: session.map(Into::into),
        };
        compositor.connect_bus(|teller| dwerg_bus::start(places, teller).map(wrap)).unwrap();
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
        // As long as the bus has not said that the machine is awake nobody gets in, and the user tries again.
        let mut tried: Option<Instant> = None;
        self.until("it is unlocked", |compositor| {
            if compositor.state().is_locked() && tried.is_none_or(|tried| tried.elapsed() > Duration::from_millis(200))
            {
                key(compositor, ENTER, true);
                key(compositor, ENTER, false);
                tried = Some(Instant::now());
            }
            !compositor.state().is_locked()
        });
        std::fs::remove_file(keys).unwrap();
    }

    /// A key locks, and the user gets in again.
    fn works_alone(&mut self) {
        let begin = Instant::now();
        self.compositor.state().lock(Why::Key);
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

/// Whoever goes back to it waits for the hint, so that nothing of the desktop is seen on the way.
#[test]
fn a_session_without_the_displays_says_that_it_is_locked_and_comes_back_with_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    let away = |machine: &mut Machine, away| {
        let state = machine.compositor.state();
        state.backend::<Headless>().unwrap().away = away;
        state.note_power();
    };
    machine.until("it says that it is not locked", |_| logind.hints() == [false]);
    // Asked before it hears that the displays are gone, or after.
    for (round, first) in [true, false].into_iter().enumerate() {
        if first {
            machine.compositor.state().lock(Why::Key);
            assert!(!machine.compositor.state().shows_lock());
            away(&mut machine, true);
        } else {
            away(&mut machine, true);
            logind.signal(true);
        }
        machine.until("the hint is set", |_| logind.hints().len() == 2 * round + 2);
        let state = machine.compositor.state();
        assert!(state.is_locked() && !state.shows_lock(), "the other session may have drawn nothing yet");
        away(&mut machine, false);
        machine.compositor.state().redraw_all();
        machine.until("the lock is seen", |compositor| {
            assert!(compositor.state().is_locked());
            compositor.state().shows_lock()
        });
        machine.unlock();
        machine.until("the hint is gone", |_| logind.hints().len() == 2 * round + 3);
        assert_eq!(logind.hints(), [false, true].repeat(round + 1).into_iter().chain([false]).collect::<Vec<_>>());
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
    machine.compositor.state().lock(Why::Key);
    let _daemon = Daemon::start(machine.dir.path());
    let logind = Logind::start(machine.dir.path());
    machine.until("the hint is set", |_| logind.hints().last() == Some(&true));
    machine.unlock();
    machine.until("the hint is gone", |_| logind.hints().last() == Some(&false));
    logind.signal(true);
    machine.until("it is locked", |compositor| compositor.state().is_locked());
}

#[test]
fn the_machine_sleeps_once_every_display_that_is_on_shows_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    assert_eq!(logind.asked.held("handle-power-key", "block"), 1);
    for unlocks in [true, false] {
        logind.sleeps(true);
        machine.until("it is locked", |compositor| compositor.state().is_locked());
        machine.until("it lets go", |compositor| {
            let seen = compositor.state().shows_lock();
            let lets = !logind.asked.holds_up_sleep();
            assert!(seen || !lets, "the desktop would be there when it wakes");
            lets
        });
        // Somebody gets in between that and the sleep.
        machine.compositor.state().hands_did(HandEvent::Key { key: ENTER, pressed: true });
        machine.compositor.state().hands_did(HandEvent::Key { key: ENTER, pressed: false });
        let begin = Instant::now();
        machine.until("nothing comes of that", |_| begin.elapsed() > Duration::from_millis(300));
        assert!(machine.compositor.state().is_locked());
        logind.sleeps(false);
        machine.until("it holds up the next one", |_| logind.asked.holds_up_sleep());
        assert!(machine.compositor.state().is_locked());
        // The next one can come while it is locked still.
        if unlocks {
            machine.unlock();
        }
    }
    logind.sleeps(true);
    machine.until("it was locked already", |_| !logind.asked.holds_up_sleep());
    logind.sleeps(false);
    machine.until("it holds up sleep again", |_| logind.asked.holds_up_sleep());
    machine.unlock();
}

/// Keeps what the compositor says of a sleep for later.
struct Slow(Rc<RefCell<Box<dyn Bus>>>, Rc<RefCell<Vec<u64>>>);

impl Bus for Slow {
    fn locked(&mut self, locked: bool) {
        self.0.borrow_mut().locked(locked);
    }

    fn may_sleep(&mut self, night: u64) {
        self.1.borrow_mut().push(night);
    }

    fn lid_is_yours(&mut self, yours: bool) {
        self.0.borrow_mut().lid_is_yours(yours);
    }

    fn is_asleep(&mut self, night: u64) {
        self.0.borrow_mut().is_asleep(night);
    }

    fn suspend(&mut self, _: Sleep) {}

    fn power_off(&mut self) {}
    fn end_session(&mut self, _: End) {}

    fn lit_at_lock(&mut self) {}

    fn input_method_hangs(&mut self) {}

    fn apps_need(&mut self, _: Vec<Needs>) {}

    fn key(&mut self, _: KeyEvent) {}
}

impl Machine {
    /// Turns for a moment, in which nothing is to happen.
    fn rests(&mut self) {
        let begin = Instant::now();
        self.until("nothing comes of that", |_| begin.elapsed() > Duration::from_millis(300));
    }
}

/// logind can wait for another program for longer than the keyboard is away.
#[test]
fn nobody_gets_in_while_logind_says_that_the_machine_still_goes_to_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let (mut bus, nights) = (None, Rc::new(RefCell::new(Vec::new())));
    let mut machine = Machine::with(dir, Some("7"), |real| {
        let real = Rc::new(RefCell::new(real));
        bus = Some(real.clone());
        Box::new(Slow(real, nights.clone()))
    });
    let bus = bus.unwrap();
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    for (round, says) in [true, false].into_iter().enumerate() {
        logind.sleeps(true);
        *logind.asked.prepares.lock().unwrap() = true;
        machine.until("it could sleep", |_| nights.borrow().len() == round + 1);
        let night = nights.borrow()[round];
        bus.borrow_mut().is_asleep(night);
        machine.rests();
        key(&mut machine.compositor, ENTER, true);
        key(&mut machine.compositor, ENTER, false);
        machine.rests();
        assert!(machine.compositor.state().is_locked());
        *logind.asked.prepares.lock().unwrap() = false;
        bus.borrow_mut().is_asleep(night - 1);
        machine.rests();
        key(&mut machine.compositor, ENTER, true);
        key(&mut machine.compositor, ENTER, false);
        machine.rests();
        assert!(machine.compositor.state().is_locked(), "that was about another one");
        if says {
            bus.borrow_mut().is_asleep(night);
            machine.unlock();
            logind.sleeps(false);
        }
    }
    drop(daemon);
    machine.unlock();
}

#[test]
fn an_answer_about_one_sleep_lets_no_other_begin() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let (mut bus, nights) = (None, Rc::new(RefCell::new(Vec::new())));
    let mut machine = Machine::with(dir, Some("7"), |real| {
        let real = Rc::new(RefCell::new(real));
        bus = Some(real.clone());
        Box::new(Slow(real, nights.clone()))
    });
    let bus = bus.unwrap();
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    logind.sleeps(true);
    machine.until("the first could begin", |_| nights.borrow().len() == 1);
    logind.sleeps(false);
    machine.until("another inhibitor is taken", |_| logind.asked.taken("sleep") == 2);
    logind.sleeps(true);
    machine.until("the second could begin", |_| nights.borrow().len() == 2);
    let [first, second] = nights.borrow()[..] else { unreachable!() };
    machine.until("it holds up the second", |_| logind.asked.holds_up_sleep());
    bus.borrow_mut().may_sleep(first);
    let begin = Instant::now();
    machine.until("nothing comes of that", |_| begin.elapsed() > Duration::from_millis(300));
    assert!(logind.asked.holds_up_sleep());
    bus.borrow_mut().may_sleep(second);
    machine.until("it lets go", |_| !logind.asked.holds_up_sleep());
    // Said again once that is over, it is not about the third.
    logind.sleeps(false);
    machine.until("it holds up the next", |_| logind.asked.holds_up_sleep());
    bus.borrow_mut().may_sleep(second);
    let begin = Instant::now();
    machine.until("nothing comes of that", |_| begin.elapsed() > Duration::from_millis(300));
    assert!(logind.asked.holds_up_sleep());
}

#[test]
fn the_power_button_turns_the_machine_off_when_the_settings_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    key(&mut machine.compositor, POWER, true);
    key(&mut machine.compositor, POWER, false);
    assert!(machine.compositor.state().is_locked());
    machine.until("it is to sleep", |_| *logind.asked.suspends.lock().unwrap() == 1);
    let layer = (Origin::User, "[power]\nbutton = \"power-off\"".to_owned());
    let (settings, _) = Settings::from_layers([layer], &Settings::default());
    machine.compositor.state().set_settings(settings);
    key(&mut machine.compositor, POWER, true);
    machine.until("it is to be turned off", |_| *logind.asked.ends.lock().unwrap() == 1);
    assert_eq!(*logind.asked.suspends.lock().unwrap(), 1);
}

#[test]
fn the_machine_hibernates_where_it_can_and_only_sleeps_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    let suspends = || *logind.asked.suspends.lock().unwrap();
    let hibernates = || logind.asked.hibernates.lock().unwrap().clone();
    let mut press = |toml: &str| {
        let (settings, mistakes) = Settings::from_layers([(Origin::User, toml.to_owned())], &Settings::default());
        assert_eq!(mistakes, []);
        machine.compositor.state().set_settings(settings);
        key(&mut machine.compositor, POWER, true);
        key(&mut machine.compositor, POWER, false);
        let before = suspends() as usize + hibernates().len();
        machine.until("logind is asked", |_| suspends() as usize + hibernates().len() > before);
        // Until logind has answered nothing else is asked of it.
        machine.rests();
    };
    *logind.asked.can.lock().unwrap() = "na";
    press("[power]\nbutton = \"hibernate\"");
    press("[power]\nhibernate-after = 7200");
    assert_eq!((suspends(), hibernates()), (2, vec![]));
    *logind.asked.can.lock().unwrap() = "yes";
    press("[power]\nbutton = \"hibernate\"");
    press("[power]\nhibernate-after = 7200");
    assert_eq!((suspends(), hibernates()), (2, vec!["at once", "after a while"]));
}

/// The machine would go to sleep in the hands of whoever has just come back to it.
#[test]
fn a_wish_that_logind_did_not_hear_at_once_is_not_carried_out_later() {
    let dir = tempfile::tempdir().unwrap();
    let mut machine = Machine::start(dir, Some("7"));
    let press = |machine: &mut Machine| {
        key(&mut machine.compositor, POWER, true);
        key(&mut machine.compositor, POWER, false);
    };
    press(&mut machine);
    let _daemon = Daemon::start(machine.dir.path());
    let logind = Logind::start(machine.dir.path());
    let suspends = || *logind.asked.suspends.lock().unwrap();
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    machine.rests();
    assert_eq!(suspends(), 0, "nobody was there to hear it");
    *logind.asked.takes.lock().unwrap() = Duration::from_millis(500);
    press(&mut machine);
    machine.until("it is to sleep", |_| suspends() == 1);
    press(&mut machine);
    let begin = Instant::now();
    machine.until("the first is over", |_| begin.elapsed() > Duration::from_secs(1));
    assert_eq!(suspends(), 1, "it sleeps already");
    press(&mut machine);
    machine.until("it is to sleep again", |_| suspends() == 2);
}

#[test]
fn logind_has_the_lid_for_as_long_as_the_compositor_says() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut bus = None;
    let mut machine = Machine::with(dir, Some("7"), |real| {
        let real = Rc::new(RefCell::new(real));
        bus = Some(real.clone());
        Box::new(Slow(real, Rc::default()))
    });
    let bus = bus.unwrap();
    let ours = || logind.asked.held("handle-lid-switch", "block");
    for _ in 0..2 {
        machine.until("the compositor has it", |_| ours() == 1);
        bus.borrow_mut().lid_is_yours(true);
        machine.until("logind has it", |_| ours() == 0);
        assert_eq!(logind.asked.held("handle-power-key", "block"), 1);
        bus.borrow_mut().lid_is_yours(false);
    }
}

#[test]
fn a_lid_that_closes_beside_a_monitor_has_the_machine_sleep_when_the_settings_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::of(dir, &["640x480+notch=60x20", "800x600"], Some("7"), |bus| bus);
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    let layer = (Origin::User, "[power]\nlid-docked = \"suspend\"".to_owned());
    let (settings, _) = Settings::from_layers([layer], &Settings::default());
    machine.compositor.state().set_settings(settings);
    machine.compositor.state().lid_moved(true);
    assert!(machine.compositor.state().is_locked(), "before anybody else says so");
    machine.until("logind is asked", |_| *logind.asked.suspends.lock().unwrap() == 1);
    machine.compositor.state().lid_moved(true);
    machine.compositor.state().lid_moved(false);
    machine.unlock();
    assert_eq!(*logind.asked.suspends.lock().unwrap(), 1);
}

#[test]
fn a_window_that_fills_the_screen_behind_the_lock_does_not_keep_the_machine_awake() {
    for asks in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let _daemon = Daemon::start(dir.path());
        let logind = Logind::start(dir.path());
        let mut machine = Machine::start(dir, Some("7"));
        machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
        let suspends = || *logind.asked.suspends.lock().unwrap();
        let toml = "[power]\nsuspend-plugged = 2\nsuspend-battery = 2";
        let (settings, mistakes) = Settings::from_layers([(Origin::User, toml.to_owned())], &Settings::default());
        assert!(mistakes.is_empty());
        let socket = machine.dir.path().join(machine.compositor.socket());
        let (is_there, there) = mpsc::channel();
        let (_ends, end) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut app = ScriptedClient::connect(&socket);
            let window = app.window("org.example.Film", (640, 480), 0xff80_8080);
            window.toplevel.set_fullscreen(None);
            app.sync();
            app.acknowledge(&window);
            app.commit(&window.surface, (640, 480), 0xff80_8080);
            app.sync();
            is_there.send(()).unwrap();
            end.recv().ok();
        });
        machine.until("the window is there", |_| there.try_recv().is_ok());
        machine.compositor.state().set_settings(settings);
        let begin = Instant::now();
        machine.until("nothing comes of that", |_| begin.elapsed() > Duration::from_secs(4));
        assert_eq!(suspends(), 0, "it is looked at");

        let bus = async_io::block_on(Builder::address(&*address(machine.dir.path())).unwrap().build()).unwrap();
        if asks {
            let name = "org.gnome.SessionManager";
            let body = ("download", 0u32, "a file", SUSPEND);
            let call = bus.call_method(Some(name), "/org/gnome/SessionManager", Some(name), "Inhibit", &body);
            async_io::block_on(call).unwrap();
        }
        machine.compositor.state().lock(Why::Key);
        if asks {
            let begin = Instant::now();
            machine.until("nothing comes of that", |_| begin.elapsed() > Duration::from_secs(4));
            assert_eq!(suspends(), 0, "somebody asked for the machine");
            drop(bus);
        }
        machine.until("it is to sleep", |_| suspends() > 0);
    }
}

#[test]
fn an_idle_inhibitor_of_loginds_keeps_the_machine_awake_while_the_session_is_not_locked() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    // Somebody had it before the session was there.
    logind.blocks("sleep:idle");
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    let suspends = || *logind.asked.suspends.lock().unwrap();
    let waits = |machine: &mut Machine, time| {
        let begin = Instant::now();
        machine.until("the time is over", |_| begin.elapsed() > Duration::from_millis(time));
    };
    waits(&mut machine, 500);
    let toml = "[power]\nsuspend-plugged = 2\nsuspend-battery = 2";
    let (settings, mistakes) = Settings::from_layers([(Origin::User, toml.to_owned())], &Settings::default());
    assert!(mistakes.is_empty());
    machine.compositor.state().set_settings(settings);
    waits(&mut machine, 4000);
    assert_eq!(suspends(), 0, "it is held");
    assert!(!machine.compositor.state().is_locked());
    logind.blocks("sleep:handle-power-key");
    machine.until("it is to sleep", |_| suspends() > 0);
    assert!(machine.compositor.state().is_locked());
    logind.blocks("idle");
    waits(&mut machine, 500);
    let before = suspends();
    machine.until("it is to sleep behind the lock", |_| suspends() > before);
}

/// Has the time without a hand lock the session after a second, which is where an idle inhibitor is seen from outside.
fn locks_soon(machine: &mut Machine) {
    let (settings, mistakes) =
        Settings::from_layers([(Origin::User, "[power]\nscreen-off = 1".to_owned())], &Settings::default());
    assert!(mistakes.is_empty());
    machine.compositor.state().set_settings(settings);
}

fn stays_unlocked(machine: &mut Machine) {
    let begin = Instant::now();
    machine.until("the time is over", |_| begin.elapsed() > Duration::from_secs(3));
    assert!(!machine.compositor.state().is_locked(), "it is held");
}

#[test]
fn the_idle_inhibitors_of_a_logind_end_with_it_and_those_of_the_next_one_count() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let first = Logind::start(dir.path());
    first.blocks("idle");
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| first.asked.holds_up_sleep());
    machine.rests();
    locks_soon(&mut machine);
    stays_unlocked(&mut machine);
    // Neither of the two says that anything has changed.
    first.ends();
    let next = Logind::start(machine.dir.path());
    machine.until("nothing holds it any more", |compositor| compositor.state().is_locked());
    next.blocks("sleep:idle");
    machine.rests();
    machine.unlock();
    stays_unlocked(&mut machine);
    next.blocks("sleep");
    machine.until("it is let go", |compositor| compositor.state().is_locked());
}

#[test]
fn an_idle_inhibitor_of_another_user_does_not_keep_the_session_unlocked() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    *logind.asked.of.lock().unwrap() = 1;
    logind.blocks("idle");
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    machine.rests();
    locks_soon(&mut machine);
    machine.until("the session is locked", |compositor| compositor.state().is_locked());
    // The user has one now too, of which logind says nothing.
    *logind.asked.of.lock().unwrap() = 0;
    let begin = Instant::now();
    machine.until("it is looked for again", |_| begin.elapsed() > Duration::from_secs(12));
    machine.unlock();
    stays_unlocked(&mut machine);
    // And lets it go while the other one stays, which logind does not say either.
    *logind.asked.of.lock().unwrap() = 1;
    machine.until("the other one alone holds nothing", |compositor| compositor.state().is_locked());
}

#[test]
fn a_logind_that_does_not_answer_at_first_is_asked_again_for_its_idle_inhibitors() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let server = logind.bus.object_server();
    async_io::block_on(server.remove::<fdo::Properties, _>(MANAGER)).unwrap();
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    machine.rests();
    assert!(async_io::block_on(server.at(MANAGER, fdo::Properties)).unwrap());
    logind.blocks("idle");
    // The pause before the second time.
    let begin = Instant::now();
    machine.until("it is asked again", |_| begin.elapsed() > Duration::from_secs(2));
    locks_soon(&mut machine);
    stays_unlocked(&mut machine);
    logind.blocks("");
    machine.until("it is let go", |compositor| compositor.state().is_locked());
}

#[test]
fn the_log_says_what_locked_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let log = dir.path().join("log");
    let writes = Arc::new(std::fs::File::create(&log).unwrap());
    let writes = tracing_subscriber::fmt().with_ansi(false).with_writer(writes).finish();
    let _writes = tracing::subscriber::set_default(writes);
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    let set = |machine: &mut Machine, toml: &str| {
        let (settings, mistakes) = Settings::from_layers([(Origin::User, toml.to_owned())], &Settings::default());
        assert!(mistakes.is_empty());
        machine.compositor.state().set_settings(settings);
    };
    let locked = |compositor: &mut Compositor| compositor.state().is_locked();

    (0..2).for_each(|_| machine.compositor.state().lock(Why::Key));
    machine.unlock();
    logind.signal(true);
    machine.until("logind locks", locked);
    machine.unlock();
    Locks::start(&mut machine).call("Lock", &()).unwrap();
    machine.until("a program locks", locked);
    machine.unlock();
    set(&mut machine, "[power]\nlid = \"lock\"");
    machine.compositor.state().lid_moved(true);
    machine.until("the lid locks", locked);
    machine.compositor.state().lid_moved(false);
    machine.unlock();
    logind.sleeps(true);
    machine.until("sleep locks", locked);
    logind.sleeps(false);
    machine.unlock();
    set(&mut machine, "[power]\nscreen-off = 1");
    machine.until("the time without a hand locks", locked);

    let log = std::fs::read_to_string(log).unwrap();
    let why = log.lines().filter_map(|line| Some(line.split_once("the session is locked reason=")?.1));
    assert_eq!(why.collect::<Vec<_>>(), ["Key", "Logind", "Bus", "Lid", "Sleep", "Idle"], "{log}");
}

#[test]
fn logout_stops_the_graphical_session_once_and_keeps_its_display() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("the session is there", |_| logind.hints() == [false]);
    let state = machine.compositor.state();
    state.end_session(End::LogOut);
    state.end_session(End::PowerOff);
    assert!(state.is_locked());
    machine.until("the user manager heard", |_| !logind.asked.stops.lock().unwrap().is_empty());
    assert!(machine.compositor.state().shows_lock());
    machine.compositor.state().end_session(End::LogOut);
    machine.rests();
    logind.asked.check_stop();
    assert_eq!(*logind.asked.ends.lock().unwrap(), 0);
}

fn logout_without_a_stop_job(reply: StopReply) {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    *logind.asked.stop_reply.lock().unwrap() = reply;
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("the session is there", |_| logind.hints() == [false]);
    let begin = Instant::now();
    machine.compositor.state().end_session(End::LogOut);
    machine.until("the manager heard", |_| !logind.asked.stops.lock().unwrap().is_empty());
    machine.rests();
    assert!(machine.compositor.state().shows_lock());
    machine.compositor.run().unwrap();
    assert!(begin.elapsed() >= Duration::from_secs(10));
    logind.asked.check_stop();
}

#[test]
fn logout_ends_after_a_refused_stop_unit() {
    logout_without_a_stop_job(StopReply::Refuse);
}

#[test]
fn logout_ends_after_an_unanswered_stop_unit() {
    logout_without_a_stop_job(StopReply::Silent);
}

#[test]
fn a_refused_restart_brings_the_desktop_back_and_it_can_leave_again() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    machine.compositor.state().end_session(End::Restart);
    assert!(machine.compositor.state().is_locked());
    machine.until("the user is back in", |compositor| !compositor.state().is_locked());
    assert_eq!(*logind.asked.restarts.lock().unwrap(), 1);
    machine.compositor.state().end_session(End::PowerOff);
    machine.until("logind will turn it off", |_| *logind.asked.ends.lock().unwrap() == 1);
    assert!(machine.compositor.state().shows_lock());
}

#[test]
fn a_shell_that_went_in_a_refused_restart_is_back_once_and_one_that_stayed_is_the_same() {
    for goes in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let _daemon = Daemon::start(dir.path());
        let logind = Logind::start(dir.path());
        let starts = dir.path().join("shells");
        let script = format!("echo $$ >>'{}'; exec sleep 60", starts.display());
        let shell = ["sh", "-c", &script].map(Into::into).into();
        let mut machine = Machine::with_shell(dir, &["640x480"], Some("7"), |bus| bus, shell);
        let shells = || std::fs::read_to_string(&starts).unwrap_or_default().lines().map(str::to_owned).collect();
        let mut first: Vec<String> = Vec::new();
        machine.until("there is a shell and a session", |_| {
            first = shells();
            first.len() == 1 && logind.asked.holds_up_sleep()
        });
        *logind.asked.thinks.lock().unwrap() = true;
        machine.compositor.state().end_session(End::Restart);
        machine.until("logind has heard", |_| *logind.asked.restarts.lock().unwrap() == 1);
        if goes {
            assert!(Command::new("kill").args(["-9", &first[0]]).status().unwrap().success());
            let process = Path::new("/proc").join(&first[0]);
            machine.until("the shell has gone", |_| !process.exists());
            machine.rests();
            assert_eq!(shells(), first, "none starts while the session ends");
        }
        *logind.asked.thinks.lock().unwrap() = false;
        machine.until("the user is back in", |compositor| !compositor.state().is_locked());
        assert_eq!(*logind.asked.restarts.lock().unwrap(), 1);
        let count = 1 + usize::from(goes);
        machine.until("there is a shell", |_| shells().len() == count);
        machine.rests();
        let all = shells();
        assert_eq!(all.len(), count, "{all:?}");
        Command::new("kill").args(&all).stderr(std::process::Stdio::null()).status().unwrap();
    }
}

/// What the picture's process asks of the user's bus would start services that end with the session.
#[test]
fn the_last_picture_has_no_bus() {
    let dir = tempfile::tempdir().unwrap();
    let mut machine = Machine::start(dir, None);
    let bus = |compositor: &mut Compositor| {
        let pid = compositor.state().lock_pid()?;
        let all = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let all = String::from_utf8(all).unwrap();
        // Before it runs its own program it has the compositor's.
        all.contains("DWERG_LOCK_WAIT").then(|| all.split('\0').any(|one| one == "DBUS_SESSION_BUS_ADDRESS=disabled:"))
    };
    machine.compositor.state().lock(Why::Key);
    machine.until("the lock is there", |compositor| bus(compositor) == Some(false));
    machine.compositor.state().end_session(End::LogOut);
    machine.until("the picture is there", |compositor| bus(compositor) == Some(true));
}

#[test]
fn a_refused_restart_never_unlocks_a_locked_session() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.compositor.state().lock(Why::Key);
    machine.until("the lock is there", |compositor| compositor.state().lock_pid().is_some());
    machine.compositor.state().end_session(End::Restart);
    let clock = machine.compositor.state().lock_pid();
    machine.until("a new lock asks for proof", |compositor| {
        let state = compositor.state();
        assert!(state.is_locked());
        *logind.asked.restarts.lock().unwrap() == 1 && state.lock_pid().is_some() && state.lock_pid() != clock
    });
    machine.unlock();
}

#[test]
fn the_lock_key_during_a_restart_still_needs_proof_when_logind_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let logind = Logind::start(dir.path());
    let mut machine = Machine::start(dir, Some("7"));
    machine.until("it holds up sleep", |_| logind.asked.holds_up_sleep());
    machine.compositor.state().end_session(End::Restart);
    let clock = machine.compositor.state().lock_pid().unwrap();
    for (code, down) in [(SUPER, true), (L, true), (L, false), (SUPER, false)] {
        key(&mut machine.compositor, code, down);
    }
    machine.until("a new lock asks for proof", |compositor| {
        let state = compositor.state();
        assert!(state.is_locked());
        *logind.asked.restarts.lock().unwrap() == 1 && state.lock_pid().is_some_and(|pid| pid != clock)
    });
    machine.unlock();
}

/// A signal, and what it says of the lock.
type Heard = Vec<(String, Option<bool>)>;

/// What a program finds by GNOME's name for the lock.
struct Locks(Connection, Arc<Mutex<Heard>>);

impl Locks {
    const NAME: &str = "org.gnome.ScreenSaver";
    const PATH: &str = "/org/gnome/ScreenSaver";

    fn start(machine: &mut Machine) -> Self {
        let bus = async_io::block_on(Builder::address(&*address(machine.dir.path())).unwrap().build()).unwrap();
        let names = async_io::block_on(fdo::DBusProxy::new(&bus)).unwrap();
        machine.until("the name is there", |_| {
            async_io::block_on(names.name_has_owner(Self::NAME.try_into().unwrap())).unwrap()
        });
        let heard = Arc::new(Mutex::new(Vec::new()));
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(Self::NAME).unwrap();
        let signals = zbus::MessageStream::for_match_rule(rule.build(), &bus, None);
        let mut signals = async_io::block_on(signals).unwrap();
        let tells = heard.clone();
        std::thread::spawn(move || {
            while let Some(Ok(signal)) = async_io::block_on(signals.next()) {
                let name = signal.header().member().unwrap().to_string();
                tells.lock().unwrap().push((name, signal.body().deserialize().ok()));
            }
        });
        Self(bus, heard)
    }

    fn call<B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType>(
        &self,
        method: &str,
        body: &B,
    ) -> zbus::Result<zbus::Message> {
        async_io::block_on(self.0.call_method(Some(Self::NAME), Self::PATH, Some(Self::NAME), method, body))
    }

    fn state(&self) -> (bool, u32) {
        let active = self.call("GetActive", &()).unwrap().body().deserialize().unwrap();
        (active, self.call("GetActiveTime", &()).unwrap().body().deserialize().unwrap())
    }

    fn heard(&self) -> Heard {
        std::mem::take(&mut self.1.lock().unwrap())
    }
}

#[test]
fn a_program_locks_by_gnomes_name_and_nothing_on_the_bus_ends_that() {
    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let mut machine = Machine::start(dir, None);
    let toml = "[power]\nscreen-off = 1\n[lock]\non-screen-off = false\n".to_owned();
    machine.compositor.state().set_settings(Settings::from_layers([(Origin::User, toml)], &Settings::default()).0);
    let locks = Locks::start(&mut machine);
    let changed = |active| ("ActiveChanged".to_owned(), Some(active));

    let xml = async_io::block_on(
        fdo::IntrospectableProxy::builder(&locks.0)
            .destination(Locks::NAME)
            .unwrap()
            .path(Locks::PATH)
            .unwrap()
            .build(),
    )
    .unwrap();
    let xml = async_io::block_on(xml.introspect()).unwrap();
    let own = xml.split("<interface name=\"").find(|part| part.starts_with(Locks::NAME)).unwrap();
    let methods: Vec<_> = own.split("<method name=\"").skip(1).map(|part| part.split('"').next().unwrap()).collect();
    assert_eq!(
        methods.into_iter().collect::<std::collections::BTreeSet<_>>(),
        ["GetActive", "GetActiveTime", "Lock", "SetActive"].into()
    );

    assert_eq!(locks.state(), (false, 0));
    locks.call("SetActive", &(false,)).unwrap();
    machine.rests();
    assert!(!machine.compositor.state().is_locked());
    for method in ["Lock", "SetActive"] {
        if method == "Lock" { locks.call(method, &()) } else { locks.call(method, &(true,)) }.unwrap();
        machine.until("it is locked", |compositor| compositor.state().shows_lock());
        machine.until("the program hears of it", |_| locks.state().0);
        machine.until("the displays are dark", |compositor| compositor.state().are_all_dark());
        locks.call("SetActive", &(false,)).unwrap();
        assert!(locks.call("SimulateUserActivity", &()).is_err());
        locks.call("Lock", &()).unwrap();
        locks.call("SetActive", &(true,)).unwrap();
        machine.rests();
        let state = machine.compositor.state();
        assert!(state.is_locked() && state.shows_lock() && state.are_all_dark(), "{method}");
        machine.until("it counts", |_| locks.state().1 >= 1);
        assert_eq!(locks.heard(), [changed(true)], "{method}");
        machine.unlock();
        machine.until("the program hears of that", |_| locks.state() == (false, 0));
        let mut heard = Vec::new();
        machine.until("both were said", |_| {
            heard.extend(locks.heard());
            heard.len() >= 2
        });
        // Nothing orders the two.
        heard.sort();
        assert_eq!(heard, [changed(false), ("WakeUpScreen".to_owned(), None)], "{method}");
    }
}

/// Who has a name, as the bus calls them.
fn owner(bus: &Connection, name: &str) -> Option<String> {
    let names = async_io::block_on(fdo::DBusProxy::new(bus)).unwrap();
    async_io::block_on(names.get_name_owner(name.try_into().unwrap())).ok().map(|owner| owner.to_string())
}

fn request(bus: &Connection, name: &str, flags: &[fdo::RequestNameFlags]) -> zbus::Result<fdo::RequestNameReply> {
    async_io::block_on(bus.request_name_with_flags(name, flags.iter().copied().collect()))
}

#[test]
fn only_the_logins_hold_of_the_locks_name_is_replaced_and_only_by_us() {
    use fdo::RequestNameFlags::{AllowReplacement, DoNotQueue, ReplaceExisting};

    let dir = tempfile::tempdir().unwrap();
    let _daemon = Daemon::start(dir.path());
    let connect = |dir: &Path| async_io::block_on(Builder::address(&*address(dir)).unwrap().build()).unwrap();
    let (login, other) = (connect(dir.path()), connect(dir.path()));
    let is = |bus: &Connection| bus.unique_name().map(ToString::to_string);
    request(&login, "org.dwerg.Login", &[]).unwrap();
    request(&login, Locks::NAME, &[AllowReplacement]).unwrap();
    let mut machine = Machine::start(dir, None);
    machine.until("the compositor has it", |_| owner(&other, Locks::NAME) != is(&login));
    let ours = owner(&other, Locks::NAME);
    for flags in [&[ReplaceExisting, DoNotQueue][..], &[ReplaceExisting, DoNotQueue, AllowReplacement]] {
        assert!(request(&other, Locks::NAME, flags).is_err());
    }
    assert_eq!(owner(&other, Locks::NAME), ours);
}

/// On another terminal of the same user. Its service lets anybody replace it, and may not have been started yet.
#[test]
fn gnome_keeps_the_locks_name_while_it_is_there() {
    for has_service in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let _daemon = Daemon::start(dir.path());
        let gnome = async_io::block_on(Builder::address(&*address(dir.path())).unwrap().build()).unwrap();
        request(&gnome, "org.gnome.Shell", &[]).unwrap();
        if has_service {
            request(&gnome, Locks::NAME, &[fdo::RequestNameFlags::AllowReplacement]).unwrap();
        }
        let before = owner(&gnome, Locks::NAME);
        assert_eq!(before.is_some(), has_service);
        let mut machine = Machine::start(dir, None);
        machine.until("the bus is served", |_| owner(&gnome, "org.gnome.SessionManager").is_some());
        machine.rests();
        assert_eq!(owner(&gnome, Locks::NAME), before);
        machine.works_alone();
    }
}
