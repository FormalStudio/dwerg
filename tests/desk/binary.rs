//! The program that is shipped, `dwerg`, where it could be different from `dwerg-desk`, which the other tests start.

use std::{
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::ClockKind;
use dwerg_test::{Desk, DeskOptions, ScriptedClient, budget, probe, program};
use tempfile::TempDir;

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
        let dir = tempfile::tempdir().unwrap();
        let child = Self::command(&dir).spawn().unwrap();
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
    fn drop(&mut self) {
        for shell in probe::children(self.child.id()) {
            Command::new("kill").arg(shell.to_string()).status().ok();
        }
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[test]
fn it_takes_no_more_memory_than_the_one_that_is_tested() {
    // Without Mesa's shader cache its compiler leaves 18 MB behind, so the first one only fills that.
    let first = Dwerg::start();
    probe::settle(PATIENCE);
    drop(first);
    let dwerg = Dwerg::start();
    let mut app = ScriptedClient::connect(&dwerg.socket());
    app.window("org.example.App", (640, 32), 0xff00_0000);
    std::thread::sleep(Duration::from_secs(1));
    probe::settle(PATIENCE);
    budget!("core", "shipped-compositor-memory", probe::memory(dwerg.child.id()));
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
