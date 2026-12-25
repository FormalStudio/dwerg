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
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let child = Command::new(program("dwerg"))
            .args(["--backend", "headless", "--output", "640x480@120", "--output", "640x480@60"])
            .args(["--socket", "wayland-test", "--shell", "sleep", "300"])
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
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
