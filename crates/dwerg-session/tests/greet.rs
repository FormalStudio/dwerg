//! greetd starts the session wrapper. Only its compositor and logind are stand-ins.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::{PermissionsExt, symlink},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_setup::Sessions;
use rustix::process::{Pid, Signal, kill_process_group};
use zbus::Connection;

#[allow(dead_code, reason = "shared bus fixture")]
#[path = "../../dwerg-setup/tests/daemon/mod.rs"]
mod daemon;
#[allow(dead_code, reason = "shared logind fixture")]
#[path = "../../dwerg-setup/tests/logind/mod.rs"]
mod logind;

fn greet(dir: &Path, address: &str, vt: &str, script: &str) -> Command {
    let program = dir.join("dwerg");
    fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_dwerg-session"));
    command.arg("greet").env_clear().env("PATH", dir).env("HOME", "/").env("XDG_RUNTIME_DIR", dir);
    command.env("DBUS_SYSTEM_BUS_ADDRESS", address).env("XDG_SESSION_ID", "3").env("XDG_VTNR", vt);
    command
}

/// A login screen that is told to end, and does with the next line.
const ENDS_LATE: &str = r#"trap 'ends=1' TERM; echo ready
while [ -z "$ends" ]; do /bin/sleep 0.01; done; echo ending; read -r line"#;

/// A system bus with a locked desktop and the login screen, which is seen.
struct System {
    bus: daemon::Bus,
    _logind: Connection,
}

impl System {
    /// Takes the place of the one that was here.
    fn start(here: &Path) -> Self {
        let (bus, logind) = (daemon::Bus::start(), logind::Logind::default());
        let machine = block_on(logind.on(bus.address()));
        let desktop = logind::One { is_locked: true, ..logind::One::desktop("2", 1000, "first") };
        block_on(logind.opens(&machine, desktop));
        block_on(logind.opens(&machine, logind::One::greeter("3")));
        let new = here.with_extension("new");
        symlink(bus.address().strip_prefix("unix:path=").unwrap(), &new).unwrap();
        fs::rename(new, here).unwrap();
        Self { bus, _logind: machine }
    }

    fn sees(&self, id: &str) {
        let (logind, session) = (Some("org.freedesktop.login1"), Some("org.freedesktop.login1.Session"));
        let bus = block_on(self.bus.connect());
        block_on(bus.call_method(logind, &logind::path(id), session, "Activate", &())).unwrap();
    }
}

/// The wrapper around a login screen that [`ENDS_LATE`].
struct Wrapper {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl Wrapper {
    fn start(dir: &Path, bus: &Path) -> Self {
        let mut command = greet(dir, &format!("unix:path={}", bus.display()), "2", ENDS_LATE);
        let mut child = command.process_group(0).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (says, lines) = channel();
        std::thread::spawn(move || {
            BufReader::new(stdout).lines().map_while(Result::ok).try_for_each(|line| says.send(line))
        });
        Self { child, stdin, lines }
    }

    fn says(&self, what: &str) {
        let line = self.lines.recv_timeout(Duration::from_secs(20));
        assert_eq!(line.as_deref(), Ok(what));
    }
}

impl Drop for Wrapper {
    fn drop(&mut self) {
        // It can have ended, and its group with it.
        kill_process_group(Pid::from_child(&self.child), Signal::KILL).ok();
        self.child.wait().unwrap();
    }
}

#[test]
fn both_login_screens_give_the_renderer_a_writable_cache() {
    let bus = daemon::Bus::start();
    let logind = logind::Logind::default();
    let machine = block_on(logind.on(bus.address()));
    block_on(logind.opens(&machine, logind::One::greeter("3")));
    for vt in ["7", "2"] {
        let dir = tempfile::tempdir().unwrap();
        let output = greet(dir.path(), bus.address(), vt, "echo \"$XDG_CACHE_HOME\"").output().unwrap();
        assert!(output.status.success());
        let cache = String::from_utf8(output.stdout).unwrap();
        let cache = Path::new(cache.trim());
        assert!(cache.starts_with(dir.path()) && cache != dir.path());
        fs::write(cache.join("shader"), b"").unwrap();
    }
}

#[test]
fn the_switch_greeter_ends_when_the_locked_desktop_is_activated_elsewhere() {
    let bus = daemon::Bus::start();
    let logind = logind::Logind::default();
    let machine = block_on(logind.on(bus.address()));
    let sessions = Sessions::new(&block_on(bus.connect()));
    let desktop = logind::One { is_locked: true, ..logind::One::desktop("2", 1000, "first") };
    block_on(logind.opens(&machine, desktop));
    block_on(logind.opens(&machine, logind::One::greeter("3")));
    let dir = tempfile::tempdir().unwrap();
    let mut command = greet(dir.path(), bus.address(), "2", "echo ready; read -r line; exit 0");
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "ready");
    let open = block_on(sessions.open()).unwrap();
    assert!(!open[0].is_seen && open[0].is_locked);
    assert!(child.try_wait().unwrap().is_none());
    block_on(sessions.return_to(&open[0])).unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(5) {
            drop(child.stdin.take());
            child.wait().unwrap();
            panic!("the switch greeter kept running");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(logind.seen(), "2");
    assert!(logind.is_locked("2"));
    assert_eq!(logind.take(), ["activate 2"]);
}

#[test]
fn the_switch_greeter_comes_again_when_somebody_returns_to_it_while_it_ends() {
    let bus = daemon::Bus::start();
    let logind = logind::Logind::default();
    let machine = block_on(logind.on(bus.address()));
    let connection = block_on(bus.connect());
    let desktop = logind::One { is_locked: true, ..logind::One::desktop("2", 1000, "first") };
    block_on(logind.opens(&machine, desktop));
    block_on(logind.opens(&machine, logind::One::greeter("3")));
    let sees = |id: &'static str| {
        let (logind, session) = (Some("org.freedesktop.login1"), Some("org.freedesktop.login1.Session"));
        block_on(connection.call_method(logind, &logind::path(id), session, "Activate", &())).unwrap();
    };
    let dir = tempfile::tempdir().unwrap();
    let mut command = greet(dir.path(), bus.address(), "2", ENDS_LATE);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines().map(Result::unwrap);
    assert_eq!(lines.next().as_deref(), Some("ready"));
    sees("2");
    assert_eq!(lines.next().as_deref(), Some("ending"));
    sees("3");
    writeln!(stdin).unwrap();
    assert_eq!(lines.next().as_deref(), Some("ready"), "the login screen that somebody returned to is gone");
    sees("2");
    assert_eq!(lines.next().as_deref(), Some("ending"));
    writeln!(stdin).unwrap();
    assert_eq!(lines.next(), None);
    assert!(child.wait().unwrap().success());
}

#[test]
fn the_switch_greeter_comes_again_after_the_system_bus_has_ended_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let bus = dir.path().join("system");
    let first = System::start(&bus);
    let mut wrapper = Wrapper::start(dir.path(), &bus);
    wrapper.says("ready");
    first.sees("2");
    wrapper.says("ending");
    let _second = System::start(&bus);
    drop(first);
    writeln!(wrapper.stdin).unwrap();
    wrapper.says("ready");
}

#[test]
fn the_switch_greeter_still_ends_for_the_desktop_after_the_system_bus_has_ended() {
    let dir = tempfile::tempdir().unwrap();
    let bus = dir.path().join("system");
    let first = System::start(&bus);
    let mut wrapper = Wrapper::start(dir.path(), &bus);
    wrapper.says("ready");
    let second = System::start(&bus);
    drop(first);
    second.sees("2");
    wrapper.says("ending");
    writeln!(wrapper.stdin).unwrap();
    assert!(wrapper.child.wait().unwrap().success());
}
