//! Programs that ask over a bus of the test's own that the displays stay on.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_bus::Places;
use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless, input::HandEvent};
use dwerg_settings::Settings;
use tempfile::TempDir;
use zbus::{Connection, Message, connection::Builder};

const SCREENSAVER: [&str; 3] =
    ["org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", "org.freedesktop.ScreenSaver"];
const SESSION: [&str; 3] = ["org.gnome.SessionManager", "/org/gnome/SessionManager", "org.gnome.SessionManager"];
const IDLE: u32 = 8;
const SUSPEND: u32 = 4;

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

struct Machine {
    compositor: Compositor,
    dir: TempDir,
    _daemon: Daemon,
}

impl Machine {
    /// Whose display goes off after a second, with more lines for its settings.
    fn start(more: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let daemon = Daemon::start(dir.path());
        // SAFETY: this is the only thread there is yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
        let toml = "[power]\nscreen-off = 1\ngame-idle = 10\n[lock]\non-screen-off = false\n".to_owned() + more;
        let (settings, mistakes) = Settings::from_layers([(dwerg_settings::Origin::User, toml)], &Settings::default());
        assert!(mistakes.is_empty());
        let options = Options { clock: ClockKind::Real, ..Options::default() };
        let outputs = ["640x480".parse().unwrap()];
        let mut compositor = Compositor::new(options, |_| Headless::open(&outputs, ClockKind::Real)).unwrap();
        compositor.state().set_settings(settings);
        let places =
            Places { system: Some("unix:path=/nowhere".into()), user: Some(address(dir.path())), session: None };
        compositor.connect_bus(|teller| dwerg_bus::start(places, teller)).unwrap();
        let mut machine = Self { compositor, dir, _daemon: daemon };
        machine.until("the names are there", |machine| {
            let bus = machine.program();
            [SCREENSAVER[0], SESSION[0]].iter().all(|name| {
                let there = call(&bus, ["org.freedesktop.DBus", "/", "org.freedesktop.DBus"], "NameHasOwner", &(name,));
                there.unwrap().body().deserialize::<bool>().unwrap()
            })
        });
        machine
    }

    fn program(&self) -> Connection {
        connect(&address(self.dir.path()))
    }

    fn until(&mut self, what: &str, mut so: impl FnMut(&mut Self) -> bool) {
        let begin = Instant::now();
        while !so(self) {
            assert!(begin.elapsed() < Duration::from_secs(60), "never so: {what}");
            self.compositor.dispatch(Some(Duration::from_millis(5))).unwrap();
        }
    }

    fn touch(&mut self) {
        for pressed in [true, false] {
            self.compositor.state().hands_did(HandEvent::Key { key: 30, pressed });
        }
    }

    /// Whether the display is on two seconds from now.
    fn stays_on(&mut self) -> bool {
        let begin = Instant::now();
        self.until("two seconds", |_| begin.elapsed() > Duration::from_secs(2));
        !self.compositor.state().are_all_dark()
    }
}

fn connect(address: &str) -> Connection {
    async_io::block_on(Builder::address(address).unwrap().build()).unwrap()
}

fn call<B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType>(
    bus: &Connection,
    [name, path, interface]: [&str; 3],
    method: &str,
    body: &B,
) -> zbus::Result<Message> {
    async_io::block_on(bus.call_method(Some(name), path, Some(interface), method, body))
}

/// Asks for something, and gives the number to end it with.
fn ask<B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType>(
    bus: &Connection,
    whom: [&str; 3],
    body: &B,
) -> zbus::Result<u32> {
    call(bus, whom, "Inhibit", body)?.body().deserialize()
}

#[test]
fn a_program_holds_the_displays_by_each_name_until_it_lets_go_or_leaves() {
    type Ask = dyn Fn(&Connection) -> u32;
    let mut machine = Machine::start("");
    assert!(!machine.stays_on());
    let kinds: [(_, &Ask, _); 3] = [
        (SCREENSAVER, &|bus| ask(bus, SCREENSAVER, &("player", "a film")).unwrap(), "UnInhibit"),
        (
            ["org.freedesktop.ScreenSaver", "/ScreenSaver", "org.freedesktop.ScreenSaver"],
            &|bus| ask(bus, [SCREENSAVER[0], "/ScreenSaver", SCREENSAVER[2]], &("player", "a film")).unwrap(),
            "UnInhibit",
        ),
        (SESSION, &|bus| ask(bus, SESSION, &("player", 0u32, "a film", IDLE)).unwrap(), "Uninhibit"),
    ];
    for (whom, ask, end) in kinds {
        let path = whom[1];
        let (one, two) = (machine.program(), machine.program());
        let cookie = ask(&one);
        ask(&two);
        machine.touch();
        assert!(machine.stays_on(), "{path}");
        // It is not that one's to end.
        call(&two, whom, end, &(cookie,)).unwrap();
        drop(two);
        assert!(machine.stays_on(), "{path}");
        call(&one, whom, end, &(cookie,)).unwrap();
        assert!(!machine.stays_on(), "{path}");
        let left = machine.program();
        ask(&left);
        machine.touch();
        assert!(machine.stays_on(), "{path}");
        drop(left);
        assert!(!machine.stays_on(), "{path}");
    }
    let bus = machine.program();
    ask(&bus, SESSION, &("download", 0u32, "a file", SUSPEND)).unwrap();
    machine.touch();
    assert!(!machine.stays_on(), "only the machine is to stay awake");
    let has = |flags: u32| {
        let said = call(&bus, SESSION, "IsInhibited", &(flags,));
        said.unwrap().body().deserialize::<bool>().unwrap()
    };
    assert!(has(SUSPEND) && !has(IDLE));
}

/// The game is this program once more, from a file in a library of Steam's.
#[test]
fn a_paused_game_holds_an_oled_by_a_name_only_for_its_time() {
    let mut machine = Machine::start("[[display]]\nconnector = \"HEADLESS-1\"\noled = true");
    let game = machine.dir.path().join("steamapps/common/game");
    fs::create_dir_all(game.parent().unwrap()).unwrap();
    fs::copy(std::env::current_exe().unwrap(), &game).unwrap();
    let mut command = Command::new(&game);
    command.args(["--ignored", "--exact", GAME]).env(ADDRESS, address(machine.dir.path()));
    #[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
    let mut game = command.stdin(Stdio::piped()).spawn().unwrap();
    let bus = machine.program();
    machine.until("it has asked", |_| {
        call(&bus, SESSION, "IsInhibited", &(IDLE,)).unwrap().body().deserialize::<bool>().unwrap()
    });
    machine.touch();
    assert!(machine.stays_on());
    machine.until("its time is over", |machine| machine.compositor.state().are_all_dark());
    assert!(game.try_wait().unwrap().is_none(), "it still asks");
    drop(game.stdin.take());
    assert!(game.wait().unwrap().success());
}

const GAME: &str = "the_game";
const ADDRESS: &str = "DWERG_TEST_BUS";

#[test]
#[ignore = "is started by the test above, as another program"]
fn the_game() {
    let bus = connect(&std::env::var(ADDRESS).unwrap());
    ask(&bus, SESSION, &("game", 0u32, "it is played", IDLE)).unwrap();
    std::io::stdin().read_line(&mut String::new()).unwrap();
}

#[test]
fn a_program_that_asks_without_an_end_costs_the_desktop_nothing() {
    let mut machine = Machine::start("");
    let address = address(machine.dir.path());
    let greedy = std::thread::spawn(move || {
        let bus = connect(&address);
        let taken = (0..20_000).filter(|_| ask(&bus, SCREENSAVER, &("greedy", "")).is_ok()).count();
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(2) {
            // Each of these is a change.
            let bus = connect(&address);
            ask(&bus, SCREENSAVER, &("greedy", "")).unwrap();
        }
        taken
    });
    machine.until("it has had enough", |_| greedy.is_finished());
    assert_eq!(greedy.join().unwrap(), 64);
    assert!(!machine.stays_on(), "nothing of it is left");
    let bus = machine.program();
    ask(&bus, SCREENSAVER, &("player", "a film")).unwrap();
    machine.touch();
    assert!(machine.stays_on(), "others are heard");
}
