//! A compositor in a login session on a virtual terminal of its own.

use std::{
    cell::RefCell,
    fs,
    io::{BufRead, BufReader, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dwerg_comp::control::{self, Reply, Report};
use dwerg_test::{Client, Role, ScriptedClient};
use rustix::time::{ClockId, clock_gettime};

use crate::vkms::Card;

/// The terminal the compositor is on, and the one that is seen when it is not.
pub const OURS: u32 = 5;
pub const OTHER: u32 = 6;

const UNIT: &str = "dwerg-tty-test";
const PATIENCE: Duration = Duration::from_secs(20);

/// Runs a program to its end and gives what it says.
pub fn run(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program).args(arguments).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Waits until something is so.
pub fn until<T>(what: &str, mut so: impl FnMut() -> Option<T>) -> T {
    let begin = Instant::now();
    loop {
        if let Some(value) = so() {
            return value;
        }
        assert!(begin.elapsed() < PATIENCE, "waited too long until {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The terminal that is seen.
pub fn terminal() -> u32 {
    fs::read_to_string("/sys/class/tty/tty0/active").unwrap().trim().trim_start_matches("tty").parse().unwrap()
}

/// Whether the kernel draws text on a terminal, as it does when no compositor has it.
pub fn shows_text(terminal: u32) -> bool {
    run("kbdinfo", &["-C", &format!("/dev/tty{terminal}"), "getmode"]).trim() == "text"
}

/// Waits until each of these displays shows new frames.
pub fn moves(seat: &Seat, outputs: &[u32]) {
    until(&format!("{outputs:?} change"), || {
        seat.act(&control::Command::Reset);
        std::thread::sleep(Duration::from_millis(100));
        let report = seat.report();
        let frames =
            |output: &u32| report.frames.iter().filter(|frame| frame.output == *output && frame.changed).count();
        outputs.iter().all(|output| frames(output) >= 3).then_some(())
    });
}

/// Looks at another terminal.
pub fn switch(to: u32) {
    run("chvt", &[&to.to_string()]);
    until("the other terminal can be seen", || (terminal() == to).then_some(()));
}

/// How many frames the first display has shown.
pub fn frames(seat: &Seat, card: &Card) -> u64 {
    seat.displays()["displays"][&card.connectors()[0]]["frames"].as_u64().unwrap()
}

/// The compositor.
pub struct Seat {
    dir: PathBuf,
    control: RefCell<BufReader<UnixStream>>,
    sockets: RefCell<u32>,
}

impl Seat {
    /// Starts it on a card, with other modes than the best ones for some connectors.
    pub fn start(card: &Card, modes: &str) -> Self {
        Self::start_with(card, modes, &[], &[])
    }

    /// The same with these in its environment, and with this program as its shell.
    pub fn start_with(card: &Card, modes: &str, environment: &[&str], shell: &[&str]) -> Self {
        Self::start_on(&[card], modes, environment, shell)
    }

    /// The same on several cards, of which the first one is for the apps.
    pub fn start_on(cards: &[&Card], modes: &str, environment: &[&str], shell: &[&str]) -> Self {
        let failed = Said;
        // logind starts a login on each terminal that is looked at, and that one hangs up whoever has the terminal.
        for terminal in [OURS, OTHER] {
            let logins = ["getty", "autovt"].map(|kind| format!("{kind}@tty{terminal}.service"));
            run("systemctl", &["mask", "--quiet", "--runtime", "--now", &logins[0], &logins[1]]);
        }
        run("systemctl", &["stop", UNIT]);
        run("chvt", &[&OURS.to_string()]);
        let program = std::env::var("DWERG_TTY_DESK").expect("the path of dwerg-tty-desk");
        let user = "lab";
        run("loginctl", &["enable-linger", user]);
        let id = run("id", &["-u", user]);
        let dir = PathBuf::from(format!("/run/user/{}", id.trim()));
        for left in ["control", "wayland-test", "wayland-test.lock"] {
            let _ = fs::remove_file(dir.join(left));
        }
        let (terminal, utmp) = (format!("TTYPath=/dev/tty{OURS}"), format!("UtmpIdentifier=tty{OURS}"));
        let mut command = Command::new("systemd-run");
        command.args(["--quiet", "--collect", "--unit", UNIT]);
        for property in [
            "PAMName=login",
            &format!("User={user}"),
            &terminal,
            &utmp,
            "StandardInput=tty-force",
            "TTYReset=yes",
            "TTYVHangup=yes",
            "StandardOutput=journal",
            "StandardError=journal",
            "LimitCORE=0",
            "LimitRTPRIO=1",
        ] {
            command.args(["-p", property]);
        }
        command.args(["-E", "XDG_SESSION_TYPE=wayland", "-E", "LIBSEAT_BACKEND=logind", "-E", "RUST_BACKTRACE=1"]);
        let cards: Vec<_> = cards.iter().map(|card| card.path()).collect();
        command.arg("-E").arg(format!("DWERG_GPU={}", cards.join(","))).arg("-E").arg(format!("DWERG_MODES={modes}"));
        for variable in environment {
            command.args(["-E", variable]);
        }
        if let Ok(value) = std::env::var("RUST_LOG") {
            command.arg("-E").arg(format!("RUST_LOG={value}"));
        }
        command.arg(program).arg(dir.join("control")).arg("wayland-test").args(shell);
        assert!(command.status().unwrap().success());
        let stream = until("the compositor has started", || {
            assert!(Self::pid().is_some(), "it has ended");
            UnixStream::connect(dir.join("control")).ok()
        });
        std::mem::forget(failed);
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let seat = Self { dir, control: RefCell::new(BufReader::new(stream)), sockets: RefCell::new(0) };
        // What is drawn on a display here is its bar.
        seat.act(&control::Command::Settings { toml: "bar.displays = \"all\"".into() });
        seat
    }

    /// The compositor's process, while it runs.
    pub fn pid() -> Option<u32> {
        let pid = run("systemctl", &["show", "--value", "-p", "MainPID", UNIT]).trim().parse().ok()?;
        (pid != 0).then_some(pid)
    }

    /// The last it has said.
    pub fn log() -> String {
        // The login has put it in a unit of its own.
        let unit = format!("UNIT={UNIT}.service");
        run("journalctl", &["--no-pager", "-o", "cat", "-n", "60", "-b", &unit, "+", "_COMM=dwerg-tty-desk"])
    }

    /// A path the compositor may write to.
    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Asks the control socket for something.
    pub fn control(&self, command: &control::Command) -> Reply {
        let mut stream = self.control.borrow_mut();
        writeln!(stream.get_mut(), "{}", serde_json::to_string(command).unwrap()).unwrap();
        let mut line = String::new();
        let read = stream.read_line(&mut line);
        assert!(read.as_ref().is_ok_and(|n| *n > 0), "no answer to {command:?}: {read:?}\n{}", Self::log());
        serde_json::from_str(&line).unwrap()
    }

    pub fn report(&self) -> Report {
        match self.control(&control::Command::Report) {
            Reply::Report(report) => *report,
            other => panic!("{other:?}"),
        }
    }

    /// What the displays did, as `dwerg-session report` gets it.
    pub fn displays(&self) -> serde_json::Value {
        let path = self.dir.join("dwerg-displays.json");
        let _ = fs::remove_file(&path);
        run("systemctl", &["kill", "--kill-whom=main", "-s", "USR1", UNIT]);
        serde_json::from_str(&until("the report is written", || fs::read_to_string(&path).ok())).unwrap()
    }

    /// Does something to the compositor that it cannot fail at.
    pub fn act(&self, command: &control::Command) {
        let reply = self.control(command);
        assert!(matches!(reply, Reply::Done | Reply::Captured { .. }), "{command:?}: {reply:?}");
    }

    /// Waits until this many displays are lit.
    pub fn lit(&self, displays: usize) -> Report {
        self.until_lit(displays);
        self.report()
    }

    /// The same where frames are counted, which a report would cost some.
    pub fn until_lit(&self, displays: usize) {
        until(&format!("{displays} displays are lit"), || match self.control(&control::Command::Outputs) {
            Reply::Outputs(outputs) => (outputs == displays).then_some(()),
            other => panic!("{other:?}"),
        });
    }

    /// Connects a client that is the shell, or another kind.
    pub fn connect_as(&self, client: Client) -> ScriptedClient {
        *self.sockets.borrow_mut() += 1;
        let path = self.dir.join(format!("test-{}", self.sockets.borrow()));
        let _ = fs::remove_file(&path);
        let reply = self.control(&control::Command::Listen { path: path.clone(), client });
        assert!(matches!(reply, Reply::Done), "{reply:?}");
        ScriptedClient::connect(&path)
    }

    /// Sends it a signal and waits until it has ended.
    pub fn end(&self, signal: &str) {
        run("systemctl", &["kill", "--kill-whom=main", "-s", signal, UNIT]);
        until("the compositor has ended", || Self::pid().is_none().then_some(()));
    }
}

/// Shows what the compositor has said if the test fails.
struct Said;

impl Drop for Said {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", Seat::log());
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        drop(Said);
        run("systemctl", &["stop", UNIT]);
        run("chvt", &["1"]);
    }
}

/// A game: a fullscreen window that shows one buffer of the card after the other, as fast as it is told to.
pub struct Game(Arc<AtomicBool>, JoinHandle<()>);

/// What kind of buffers a [`Game`] has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Buffers {
    /// A plane can show them as they are.
    Whole,
    /// They are smaller than the screen, and the compositor is to scale them.
    Small,
    /// They are in ordinary memory.
    Memory,
    /// The same as the first, but all have one picture, of which no two corners are the same.
    Corners,
}

impl Game {
    pub fn start(seat: &Seat, card: &Card, size: (i32, i32), buffers: Buffers) -> Self {
        let mut client = seat.connect_as(Client::Sandboxed);
        let window = client.window("game", (320, 200), 0xff00_8000);
        window.toplevel.set_fullscreen(None);
        client.acknowledge(&window);
        let device = card.open();
        let own = if buffers == Buffers::Small { (size.0 / 2, size.1 / 2) } else { size };
        let pictures: Vec<_> = [0xff20_4080, 0xff80_4020, 0xff40_8020]
            .into_iter()
            .map(|color| match buffers {
                Buffers::Memory => client.buffer(own, color),
                _ => {
                    let corner = |x, y| match (x < own.0 / 3, y < own.1 / 4) {
                        (true, true) => 0xffff_0000,
                        (false, true) => 0xff00_ff00,
                        (true, false) => 0xff00_00ff,
                        (false, false) => 0xffff_ffff,
                    };
                    let (memory, stride) = device.picture(own, |x, y| match buffers {
                        Buffers::Corners => corner(x, y),
                        _ => color,
                    });
                    client.gpu_buffer(memory.as_fd(), own, stride, *b"XR24")
                }
            })
            .collect();
        if buffers == Buffers::Small {
            client.scale(&window.surface, size);
        }
        let ends = Arc::new(AtomicBool::new(false));
        let end = ends.clone();
        let play = move || {
            for picture in pictures.iter().cycle().take_while(|_| !ends.load(Ordering::Relaxed)) {
                let before = client.heard.frames;
                window.surface.attach(Some(picture), 0, 0);
                window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                window.surface.frame(&client.handle, ());
                window.surface.commit();
                while client.heard.frames == before {
                    client.wait();
                }
            }
        };
        Self(end, std::thread::spawn(play))
    }

    pub fn end(self) {
        self.0.store(true, Ordering::Relaxed);
        self.1.join().unwrap();
    }
}

/// A panel on an output that is different in each frame, by an app that draws when it is told to.
pub struct Painter(Arc<AtomicBool>, JoinHandle<()>);

impl Painter {
    pub fn start(seat: &Seat, output: usize) -> Self {
        let mut shell = seat.connect_as(Client::Shell);
        let panel = shell.surface(Role::Panel, "", Some(output), (0, 32));
        let size = shell.size(&panel).unwrap();
        let pictures = [0xff20_2020, 0xff80_8080].map(|color| shell.buffer(size, color));
        let ends = Arc::new(AtomicBool::new(false));
        let end = ends.clone();
        let paint = move || {
            // What is measured is not how late this is.
            run("chrt", &["--rr", "-p", "1", &rustix::thread::gettid().to_string()]);
            for picture in pictures.iter().cycle().take_while(|_| !ends.load(Ordering::Relaxed)) {
                let before = shell.heard.frames;
                panel.surface.attach(Some(picture), 0, 0);
                panel.surface.damage_buffer(0, 0, size.0, size.1);
                panel.surface.frame(&shell.handle, ());
                panel.surface.commit();
                while shell.heard.frames == before {
                    shell.wait();
                }
            }
        };
        Self(end, std::thread::spawn(paint))
    }

    pub fn end(self) {
        self.0.store(true, Ordering::Relaxed);
        self.1.join().unwrap();
    }
}

/// Keeps every processor from sleeping, without taking time from anything else. The host lets a virtual one that sleeps
/// wait for milliseconds, so without this the kernel itself is late with its refreshes.
pub struct Awake(Child);

impl Awake {
    pub fn start() -> Self {
        let spin = "for n in $(seq $(nproc)); do while :; do :; done & done; wait";
        Self(Command::new("setsid").args(["chrt", "-i", "0", "sh", "-c", spin]).spawn().unwrap())
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        run("kill", &["--", &format!("-{}", self.0.id())]);
        let _ = self.0.wait();
    }
}

/// Notes when the host lets the machine's processors wait. Its hypervisor does not count that for it.
struct Host(Arc<AtomicBool>, Vec<JoinHandle<u32>>);

impl Host {
    /// The kernel itself is this late at times, and a frame is not lost by it.
    const LATE: Duration = Duration::from_millis(2);

    fn watch() -> Self {
        let ends = Arc::new(AtomicBool::new(false));
        let processors = std::thread::available_parallelism().unwrap().get();
        let watch = |processor: usize| {
            let ends = ends.clone();
            std::thread::spawn(move || {
                let thread = rustix::thread::gettid().to_string();
                run("taskset", &["-pc", &processor.to_string(), &thread]);
                // Before everything else there is, so that only the host can make it late.
                run("chrt", &["--fifo", "-p", "99", &thread]);
                let mut taken = 0;
                while !ends.load(Ordering::Relaxed) {
                    let begin = Instant::now();
                    std::thread::sleep(Duration::from_millis(1));
                    taken += u32::from(begin.elapsed() > Duration::from_millis(1) + Self::LATE);
                }
                taken
            })
        };
        Self(ends.clone(), (0..processors).map(watch).collect())
    }

    fn taken(self) -> u32 {
        self.0.store(true, Ordering::Relaxed);
        self.1.into_iter().map(|thread| thread.join().unwrap()).sum()
    }
}

/// A new picture on a display.
pub struct Flip {
    /// The pipe.
    pub crtc: u32,
    /// The refresh.
    pub seq: u32,
    /// When the kernel said so, in seconds.
    pub at: f64,
}

impl Flip {
    /// By the clock of the compositor's log, in minutes and seconds.
    fn say(&self) {
        let now = clock_gettime(ClockId::Monotonic);
        let ago = now.tv_sec as f64 + now.tv_nsec as f64 / 1e9 - self.at;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() - ago;
        eprintln!("  none after the one at {:02}:{:09.6}", at as u64 / 60 % 60, at % 60.);
    }
}

/// Every flip the kernel tells anybody of, as its own trace has them. The compositor's word is not taken for it.
pub struct Flips(&'static Path);

impl Flips {
    pub fn trace() -> Self {
        let dir = Path::new("/sys/kernel/tracing");
        fs::write(dir.join("trace_clock"), "mono").unwrap();
        fs::write(dir.join("buffer_size_kb"), "8192").unwrap();
        fs::write(dir.join("events/drm/drm_vblank_event_delivered/enable"), "1").unwrap();
        fs::write(dir.join("trace"), "").unwrap();
        Self(dir)
    }

    /// The least of the refreshes that showed no new frame, in percent and for the worst pipe, in three runs of something.
    /// A run in which the host has taken a processor away from the machine is no fault of what runs in it, and is not
    /// counted while there are others.
    pub fn missed(pipes: u32, mut during: impl FnMut()) -> f64 {
        let flips = Self::trace();
        let mut calm = 0;
        let runs = (0..12).map_while(|_| {
            if calm == 3 {
                return None;
            }
            flips.take();
            let host = Host::watch();
            during();
            let taken = host.taken();
            let seen = flips.take();
            calm += u32::from(taken == 0);
            let shares = (0..pipes).map(|pipe| {
                let at: Vec<_> = seen.iter().filter(|flip| flip.crtc == pipe).collect();
                let all = at.last().unwrap().seq - at.first().unwrap().seq;
                let missed = all + 1 - at.len() as u32;
                eprintln!("pipe {pipe}: {missed} of {all} refreshes without a new frame");
                at.windows(2).filter(|flips| flips[1].seq - flips[0].seq > 1).for_each(|flips| flips[0].say());
                f64::from(missed) * 100. / f64::from(all)
            });
            let worst = shares.fold(0., f64::max);
            eprintln!("the host took a processor away {taken} times");
            Some((taken > 0, worst))
        });
        let better = |a: (bool, f64), b: (bool, f64)| if b < a { b } else { a };
        runs.fold((true, f64::INFINITY), better).1
    }

    /// Those since the last call.
    pub fn take(&self) -> Vec<Flip> {
        let trace = fs::read_to_string(self.0.join("trace")).unwrap();
        fs::write(self.0.join("trace"), "").unwrap();
        let number = |line: &str, name: &str| -> Option<u32> {
            let (_, rest) = line.split_once(name)?;
            rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
        };
        let flip = |line: &str| {
            // "name-thread [processor] flags time: drm_vblank_event_delivered: ... crtc=0, seq=1"
            let (head, tail) = line.split_once(": drm_vblank_event_delivered:")?;
            let at = head.split_whitespace().last()?.parse().ok()?;
            Some(Flip { crtc: number(tail, "crtc=")?, seq: number(tail, "seq=")?, at })
        };
        trace.lines().filter_map(flip).collect()
    }
}

impl Drop for Flips {
    fn drop(&mut self) {
        let _ = fs::write(self.0.join("events/drm/drm_vblank_event_delivered/enable"), "0");
    }
}

/// Something that was asked of the driver, or done.
pub struct Commit {
    pub thread: u32,
    /// In seconds.
    pub at: f64,
    pub flags: u32,
}

impl Commit {
    /// The kernel says when the picture is seen.
    pub const EVENT: u32 = 0x1;
    /// Nothing is to be changed, only looked at.
    pub const TEST: u32 = 0x100;
    /// A mode may be set.
    pub const MODE: u32 = 0x400;
}

/// Every atomic commit there is, by whom and with which flags.
pub struct Commits(&'static Path);

impl Commits {
    pub fn trace() -> Self {
        let commits = Self(Path::new("/sys/kernel/tracing"));
        let probe = "p:dwerg/commit drm_mode_atomic_ioctl flags=+0($arg2):x32";
        fs::write(commits.0.join("kprobe_events"), probe).unwrap();
        fs::write(commits.0.join("buffer_size_kb"), "8192").unwrap();
        fs::write(commits.0.join("trace"), "").unwrap();
        fs::write(commits.0.join("events/dwerg/commit/enable"), "1").unwrap();
        commits
    }

    pub fn take(self) -> Vec<Commit> {
        let trace = fs::read_to_string(self.0.join("trace")).unwrap();
        let commit = |line: &str| {
            // "name-thread [processor] flags time: commit: (...) flags=0x..."
            let (head, tail) = line.split_once(": commit: ")?;
            let (name, rest) = head.split_once(" [")?;
            let thread = name.rsplit_once('-')?.1.trim().parse().ok()?;
            let at = rest.split_whitespace().last()?.parse().ok()?;
            let flags = u32::from_str_radix(tail.split_once("flags=0x")?.1.trim(), 16).ok()?;
            Some(Commit { thread, at, flags })
        };
        trace.lines().filter_map(commit).collect()
    }
}

impl Drop for Commits {
    fn drop(&mut self) {
        let _ = fs::write(self.0.join("events/dwerg/commit/enable"), "0");
        let _ = fs::write(self.0.join("kprobe_events"), "-:dwerg/commit");
    }
}
