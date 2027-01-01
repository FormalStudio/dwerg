//! Programs that ask over a bus of the test's own that the displays stay on.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use dwerg_bus::Places;
use dwerg_comp::{ClockKind, Compositor, Options, backend::headless::Headless, input::HandEvent};
use dwerg_settings::Settings;
use tempfile::TempDir;
use zbus::{
    Connection, Message, MessageStream, connection::Builder, export::ordered_stream::OrderedStreamExt,
    zvariant::OwnedObjectPath,
};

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
        Self::with(more, Options::default())
    }

    fn with(more: &str, options: Options) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let daemon = Daemon::start(dir.path());
        // SAFETY: this is the only thread there is yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", dir.path()) };
        let toml = "[power]\nscreen-off = 1\ngame-idle = 10\n[lock]\non-screen-off = false\n".to_owned() + more;
        let (settings, mistakes) = Settings::from_layers([(dwerg_settings::Origin::User, toml)], &Settings::default());
        assert!(mistakes.is_empty());
        let options = Options { clock: ClockKind::Real, ..options };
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

/// Where all that is held is.
fn inhibitors(bus: &Connection) -> Vec<OwnedObjectPath> {
    call(bus, SESSION, "GetInhibitors", &()).unwrap().body().deserialize().unwrap()
}

/// What everybody holds, as `(app, reason, flags)`.
fn held(bus: &Connection) -> Vec<(String, String, u32)> {
    let of = |path: &OwnedObjectPath| {
        let one = [SESSION[0], path.as_str(), "org.gnome.SessionManager.Inhibitor"];
        let text = |method| call(bus, one, method, &()).unwrap().body().deserialize::<String>().unwrap();
        let flags = call(bus, one, "GetFlags", &()).unwrap().body().deserialize().unwrap();
        (text("GetAppId"), text("GetReason"), flags)
    };
    let mut held: Vec<_> = inhibitors(bus).iter().map(of).collect();
    held.sort();
    held
}

#[test]
fn whoever_holds_something_up_says_who_it_is_and_why_until_it_lets_go_or_leaves() {
    const LOGOUT: u32 = 1;
    let mut machine = Machine::start("");
    let (bus, editor, player) = (machine.program(), machine.program(), machine.program());
    assert_eq!(held(&bus), []);
    let own = |id: &str, why: &str, flags| (id.to_owned(), why.to_owned(), flags);
    let long = "a".repeat(100_000);
    let cookie = ask(&editor, SESSION, &("editor", 0u32, "a letter is not saved", LOGOUT)).unwrap();
    ask(&editor, SESSION, &("editor", 0u32, &long, LOGOUT | SUSPEND)).unwrap();
    ask(&player, SCREENSAVER, &("player", "a film")).unwrap();
    let [cut, letter] = [&long[..400], "a letter is not saved"].map(|why| why.to_owned());
    let (cut, letter) = (own("editor", &cut, LOGOUT | SUSPEND), own("editor", &letter, LOGOUT));
    let film = own("player", "a film", IDLE);
    assert_eq!(held(&bus), [letter.clone(), cut.clone(), film.clone()]);
    // It is not that one's to end.
    call(&player, SESSION, "Uninhibit", &(cookie,)).unwrap();
    assert_eq!(held(&bus).len(), 3);
    call(&editor, SESSION, "Uninhibit", &(cookie,)).unwrap();
    assert_eq!(held(&bus), [cut, film.clone()]);
    let path = format!("{}/Inhibitor{cookie}", SESSION[1]);
    let gone = [SESSION[0], &path, "org.gnome.SessionManager.Inhibitor"];
    let is_there = |of| call(&bus, of, "GetFlags", &()).is_ok();
    assert!(!is_there(gone), "its object goes too");
    drop(editor);
    machine.until("it has left", |_| inhibitors(&bus).len() == 1);
    assert_eq!(held(&bus), [film]);
    let second = format!("{}/Inhibitor{}", SESSION[1], cookie + 1);
    machine.until("its object goes too", |_| !is_there([SESSION[0], &second, gone[2]]));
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

/// The keys that a program hears of: whether each went up, its keysym and its character.
fn keys_of(bus: &Connection) -> mpsc::Receiver<(bool, u32, u32)> {
    let (tells, heard) = mpsc::channel();
    let mut messages = MessageStream::from(bus);
    std::thread::spawn(move || {
        while let Some(Ok(message)) = async_io::block_on(messages.next()) {
            let is_key = message.header().member().is_some_and(|member| member == "KeyEvent");
            if is_key {
                let (released, _, keysym, character, _): (bool, u32, u32, u32, u16) =
                    message.body().deserialize().unwrap();
                if tells.send((released, keysym, character)).is_err() {
                    return;
                }
            }
        }
    });
    heard
}

#[test]
fn a_screen_reader_hears_of_keys_until_it_leaves_and_nobody_else_does() {
    const MONITOR: [&str; 3] =
        ["org.freedesktop.a11y.Manager", "/org/freedesktop/a11y/Manager", "org.freedesktop.a11y.KeyboardMonitor"];
    const A: (u32, u32) = (0x61, 0x61);
    let says = tempfile::tempdir().unwrap();
    fs::write(says.path().join("mode"), "works").unwrap();
    let lock = vec![dwerg_test::program("dwerg-lock").into(), says.path().into()];
    let options = Options { lock, ..Options::default() };

    let mut machine = Machine::with("", options);
    let (reader, other) = (machine.program(), machine.program());
    machine.until("the name is there", |_| {
        let there =
            call(&reader, ["org.freedesktop.DBus", "/", "org.freedesktop.DBus"], "NameHasOwner", &(MONITOR[0],));
        there.unwrap().body().deserialize::<bool>().unwrap()
    });
    assert!(call(&reader, MONITOR, "WatchKeyboard", &()).is_err(), "it has not said that it is one");
    async_io::block_on(reader.request_name("org.gnome.Orca.KeyboardMonitor")).unwrap();
    assert!(call(&other, MONITOR, "WatchKeyboard", &()).is_err());
    let (heard, others) = (keys_of(&reader), keys_of(&other));
    let hears = |machine: &mut Machine, count: usize| {
        let mut all = Vec::new();
        machine.until("the keys are heard", |_| {
            all.extend(heard.try_iter());
            all.len() >= count
        });
        all
    };
    let pressed = |machine: &mut Machine| {
        let begin = Instant::now();
        // What was asked for is on its way to the compositor.
        machine.until("a moment", |_| begin.elapsed() > Duration::from_millis(200));
        machine.touch();
    };
    call(&reader, MONITOR, "WatchKeyboard", &()).unwrap();
    pressed(&mut machine);
    assert_eq!(hears(&mut machine, 2), [(false, A.0, A.1), (true, A.0, A.1)]);
    call(&reader, MONITOR, "UnwatchKeyboard", &()).unwrap();
    call(&reader, MONITOR, "SetKeyGrabs", &(vec![0xff63u32], vec![(A.0, 0u32)])).unwrap();
    pressed(&mut machine);
    assert_eq!(hears(&mut machine, 2).len(), 2);

    // Nothing that is typed at the lock is told, whatever it has asked for.
    call(&reader, MONITOR, "GrabKeyboard", &()).unwrap();
    call(&reader, MONITOR, "WatchKeyboard", &()).unwrap();
    machine.compositor.state().lock(dwerg_comp::lock::Why::Key);
    assert!(machine.compositor.state().is_locked());
    pressed(&mut machine);
    let begin = Instant::now();
    machine.until("a moment", |_| begin.elapsed() > Duration::from_millis(300));
    assert_eq!((heard.try_iter().count(), others.try_iter().count()), (0, 0));
}

/// Stands in for the service that keeps house, and hands on what it is told.
struct House(mpsc::Sender<Vec<(String, bool, bool)>>);

#[zbus::interface(name = "org.dwerg.Housekeeping")]
impl House {
    fn windows(&self, apps: Vec<(String, bool, bool)>) {
        self.0.send(apps).unwrap();
    }
}

#[test]
fn whoever_keeps_house_hears_of_all_apps_each_time_it_comes() {
    let mut machine = Machine::start("");
    for _ in 0..2 {
        let (tells, hears) = mpsc::channel();
        let builder = Builder::address(&*address(machine.dir.path())).unwrap();
        let builder = builder.serve_at("/org/dwerg/Housekeeping", House(tells)).unwrap();
        let house = async_io::block_on(builder.name("org.dwerg.Housekeeping").unwrap().build()).unwrap();
        machine.until("it is told", |_| hears.try_recv().is_ok_and(|apps| apps.is_empty()));
        async_io::block_on(house.close()).unwrap();
    }
}
