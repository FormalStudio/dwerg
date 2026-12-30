//! The program that is shipped, `dwerg`, where it could be different from `dwerg-desk`, which the other tests start.

use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::ClockKind;
use dwerg_settings::{Monitor, Trial};
use dwerg_test::{Desk, DeskOptions, ScriptedClient, budget, probe, program};
use tempfile::TempDir;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
    },
};

const PATIENCE: Duration = Duration::from_secs(30);

struct Dwerg {
    dir: TempDir,
    child: Child,
}

impl Dwerg {
    fn command(dir: &TempDir) -> Command {
        let mut command = Command::new(program("dwerg"));
        command
            .args(["--backend", "headless", "--output", "640x480@120", "--output", "640x480@60"])
            .args(["--socket", "wayland-test", "--shell", "sleep", "300"])
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .stdin(Stdio::null());
        command
    }

    fn start() -> Self {
        Self::start_with(|command| command)
    }

    fn start_with(more: impl FnOnce(&mut Command) -> &mut Command) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let child = more(&mut Self::command(&dir)).spawn().unwrap();
        Self::wait(dir, child)
    }

    /// Until it takes clients.
    fn wait(dir: TempDir, child: Child) -> Self {
        let dwerg = Self { dir, child };
        let begin = Instant::now();
        while UnixStream::connect(dwerg.socket()).is_err() {
            assert!(begin.elapsed() < PATIENCE, "the compositor did not open its socket");
            std::thread::sleep(Duration::from_millis(5));
        }
        dwerg
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("wayland-test")
    }
}

impl Drop for Dwerg {
    /// It is stopped before its shell ends, or it would start another. Until its exec that one has the lock of the socket,
    /// which the next compositor wants.
    fn drop(&mut self) {
        let signal = |signal: &str, pid: u32| Command::new("kill").args([signal, &pid.to_string()]).status().ok();
        let until = |pid: u32, states: &str| {
            let begin = Instant::now();
            while probe::states(pid).iter().any(|state| !states.contains(*state)) && begin.elapsed() < PATIENCE {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let pid = self.child.id();
        signal("-STOP", pid);
        until(pid, "TZX");
        let shells = probe::children(pid);
        self.child.kill().ok();
        self.child.wait().ok();
        for shell in shells {
            signal("-KILL", shell);
            until(shell, "ZX");
        }
    }
}

#[test]
fn it_takes_no_more_memory_than_the_one_that_is_tested() {
    // Without Mesa's shader cache its compiler leaves 18 MB behind, so the first one only fills that.
    let first = Dwerg::start();
    probe::settle(PATIENCE);
    drop(first);
    budget!("core", "shipped-compositor-memory", memory_with_a_window(&Dwerg::start()));
}

/// The cache is full after about three starts, and until then shaders are compiled that a machine with a full one has.
#[test]
fn it_gives_back_what_compiling_its_shaders_took() {
    let cache = tempfile::tempdir().unwrap();
    let start = || Dwerg::start_with(|command| command.env("MESA_SHADER_CACHE_DIR", cache.path()));
    let first = start();
    probe::settle(PATIENCE);
    drop(first);
    budget!("core", "compositor-memory-after-compiling", memory_with_a_window(&start()));
}

fn memory_with_a_window(dwerg: &Dwerg) -> f64 {
    let mut app = ScriptedClient::connect(&dwerg.socket());
    app.window("org.example.App", (640, 32), 0xff00_0000);
    std::thread::sleep(Duration::from_secs(1));
    probe::settle(PATIENCE);
    probe::memory(dwerg.child.id())
}

/// What the displays have when a program first hears of them.
#[derive(Default)]
struct Sizes(Vec<(i32, i32)>);

impl Sizes {
    fn of(socket: &Path) -> Vec<(i32, i32)> {
        let connection = Connection::from_socket(UnixStream::connect(socket).unwrap()).unwrap();
        let mut queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut sizes = Self::default();
        // The displays are named in the first one, and say what they are in the second.
        for _ in 0..2 {
            queue.roundtrip(&mut sizes).unwrap();
        }
        sizes.0
    }
}

impl Dispatch<WlRegistry, ()> for Sizes {
    fn event(
        _: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event
            && interface == "wl_output"
        {
            registry.bind::<WlOutput, _, _>(name, 4, handle, ());
        }
    }
}

impl Dispatch<WlOutput, ()> for Sizes {
    fn event(sizes: &mut Self, _: &WlOutput, event: wl_output::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Mode { width, height, .. } = event {
            sizes.0.push((width, height));
        }
    }
}

/// Whoever could not see anything in a new mode switches the machine off, and nobody opens the Settings app in the dark.
#[test]
fn a_mode_that_nobody_said_can_be_seen_is_gone_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dwerg/settings.toml");
    let kept = file.with_file_name("last-settings.toml");
    let mine = "# mine\n[power]\nscreen-off = 600\n";
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, mine).unwrap();
    let start = |dir: TempDir| {
        let child = Dwerg::command(&dir).spawn().unwrap();
        let mut dwerg = Dwerg::wait(dir, child);
        let size = Sizes::of(&dwerg.socket());
        // The next one has the same files.
        (std::mem::replace(&mut dwerg.dir, tempfile::tempdir().unwrap()), size)
    };
    let monitors = [Monitor { connector: "HEADLESS-1".into(), ..Monitor::default() }];
    let mode = [(0, vec![("mode", Some("800x600".into()))])];
    let trial = Trial::start(&file, Some(&kept), &monitors, &mode).unwrap();
    let (dir, sizes) = start(dir);
    assert_eq!(sizes, [(800, 600), (640, 480)], "somebody still asks");
    drop(trial);
    let (_dir, sizes) = start(dir);
    assert_eq!(sizes, [(640, 480); 2]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), mine);
}

/// Its own are small, and what it starts gets them as the system has them.
#[test]
fn only_the_compositor_goes_without_huge_pages() {
    let dwerg = Dwerg::start();
    ScriptedClient::connect(&dwerg.socket());
    let desk = Desk::with(DeskOptions {
        outputs: vec!["640x480".into()],
        clock: ClockKind::Virtual,
        shell: vec!["sleep".into(), "300".into()],
    });
    // While it starts a program the setting is the system's.
    desk.settle();
    for compositor in [dwerg.child.id(), desk.pid()] {
        let [shell] = probe::children(compositor)[..] else { panic!("one shell is started") };
        assert_eq!([compositor, shell].map(probe::has_huge_pages), [false, probe::has_huge_pages(std::process::id())]);
        assert!(probe::has_huge_pages(shell), "nobody has them here, so this says nothing");
    }
    for shell in probe::children(desk.pid()) {
        Command::new("kill").arg(shell.to_string()).status().unwrap();
    }
}

/// The report's signal, sent as soon as the compositor runs, finds it alive, and what it starts can be ended by it.
#[test]
fn a_report_that_is_asked_for_too_early_ends_nothing() {
    const REPORT: u64 = 1 << (10 - 1);
    let has = |pid: u32, what: &str| {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        let signals = status.lines().find_map(|line| line.strip_prefix(what));
        signals.is_some_and(|signals| u64::from_str_radix(signals.trim(), 16).unwrap() & REPORT != 0)
    };
    let dir = tempfile::tempdir().unwrap();
    let mut child = Dwerg::command(&dir).spawn().unwrap();
    let begin = Instant::now();
    while !has(child.id(), "SigCgt:") {
        assert!(begin.elapsed() < PATIENCE, "nobody handles the signal");
        assert!(child.try_wait().unwrap().is_none());
    }
    assert!(Command::new("kill").args(["-USR1", &child.id().to_string()]).status().unwrap().success());
    let mut dwerg = Dwerg::wait(dir, child);
    let shell = loop {
        if let [shell] = probe::children(dwerg.child.id())[..] {
            break shell;
        }
        assert_eq!(dwerg.child.try_wait().unwrap(), None, "the signal ended it");
        assert!(begin.elapsed() < PATIENCE, "the shell is not started");
    };
    // Until its exec a child has every signal blocked, by the C library.
    while ["SigBlk:", "SigIgn:"].iter().any(|what| has(shell, what)) {
        assert!(begin.elapsed() < PATIENCE, "the shell cannot be ended by the signal");
        std::thread::sleep(Duration::from_millis(1));
    }
}
