//! What the shell that is shipped, `dwerg-shell`, costs with the bar, the dash and its menu, at a real time.

use std::{
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Report, Role, budget, probe, program};
use tempfile::TempDir;

use crate::{
    dash::APPS,
    notices::{Bus, Hints, send},
    quick::{laptop, monitor::Monitor},
    stage::*,
};

/// `KEY_VOLUMEUP` of `linux/input-event-codes.h`.
const VOLUME_UP: u32 = 115;

pub struct Real {
    pub desk: Desk,
    /// Its process.
    pub shell: u32,
    pub folder: TempDir,
}

pub fn start(arguments: &[&str]) -> Real {
    start_with(&[], arguments)
}

/// With these variables too, like `NAME=value`.
fn start_with(environment: &[String], arguments: &[&str]) -> Real {
    let folder = tempfile::tempdir().unwrap();
    for sub in ["applications", "dwerg"] {
        std::fs::create_dir(folder.path().join(sub)).unwrap();
    }
    let ids: Vec<_> = APPS.iter().map(|(name, _)| format!("org.example.{name}")).collect();
    std::fs::write(folder.path().join("dwerg/settings.toml"), format!("dock.pinned = {ids:?}")).unwrap();
    for (name, icon) in APPS {
        let text = format!("[Desktop Entry]\nType=Application\nName={name}\nIcon={icon}\nExec=true\n");
        std::fs::write(folder.path().join(format!("applications/org.example.{name}.desktop")), text).unwrap();
    }
    let mut shell = vec!["env".into()];
    shell.extend(
        ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"]
            .map(|name| format!("{name}={}", folder.path().display()).into()),
    );
    shell.extend(environment.iter().map(Into::into));
    shell.push(program("dwerg-shell").into());
    shell.extend(arguments.iter().map(Into::into));
    let desk = Desk::with(DeskOptions { outputs: vec!["1920x1080".into()], clock: ClockKind::Real, shell });
    let shell = desk.until("the bar and the dash are drawn", drawn).shell.unwrap();
    Real { desk, shell, folder }
}

/// Its bar and its dash have a picture.
pub fn drawn(report: &Report) -> bool {
    shows(report, Role::Panel) && shows(report, Role::Dash)
}

fn shows(report: &Report, role: Role) -> bool {
    report.surfaces.iter().any(|s| s.role == u32::from(role) && s.picture.is_some())
}

/// The clock draws once a minute. Waits until a minute has just begun, so that none ends in what follows.
pub fn begin_a_minute() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64 % 60_000;
    if !(1_000..15_000).contains(&now) {
        std::thread::sleep(Duration::from_millis((61_000 - now) % 60_000));
    }
}

#[test]
fn the_shell_sleeps_at_rest() {
    let Real { desk, shell, folder: _folder } = start(&[]);
    for view in [1, 0].repeat(10) {
        desk.control(&Command::Overview { view });
        std::thread::sleep(Duration::from_millis(100));
    }
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("shell", "wakeups", woken.values().sum::<u64>() as u32);
}

/// A PipeWire of the test's own, in whose folder the shell looks for it.
pub struct PipeWire(std::process::Child);

impl PipeWire {
    pub fn start(folder: &Path) -> Self {
        let file = folder.join("devices.conf");
        std::fs::write(&file, include_str!("../../crates/dwerg-services/tests/devices.conf")).unwrap();
        let mut program = std::process::Command::new("pipewire");
        program.arg("-c").arg(file).env("XDG_RUNTIME_DIR", folder);
        for name in ["PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            program.env_remove(name);
        }
        Self(program.spawn().unwrap())
    }
}

impl Drop for PipeWire {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// PipeWire starts after the shell, as it can in a session.
#[test]
fn the_shell_sleeps_at_rest_with_sound() {
    let Real { desk, shell, folder: _folder } = start(&[]);
    let _pipewire = PipeWire::start(desk.dir());
    let is_open = |report: &Report| report.surfaces.iter().any(|s| s.role == u32::from(Role::Osd) && s.open);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !is_open(&desk.report()) {
        assert!(Instant::now() < deadline, "the key for the volume shows nothing");
        for pressed in [true, false] {
            desk.control(&Command::Key { code: VOLUME_UP, pressed });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("2F", "sound-wakeups", woken.values().sum::<u64>() as u32);
}

/// One notification had its banner, and another is in the list, which was open.
#[test]
fn the_shell_sleeps_at_rest_with_notifications() {
    let bus = Bus::start();
    let environment = [format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address)];
    let Real { desk, shell, folder: _folder } = start_with(&environment, &[]);
    let app = bus.app();
    let is =
        |report: &Report, role: Role, open| report.surfaces.iter().any(|s| s.role == u32::from(role) && s.open == open);
    send(&app, "Files", "Copied 3 files", "To Harbour", &[], Hints::new());
    desk.until("the banner opens", |report| is(report, Role::Banner, true));
    // Its time begins when somebody is there.
    desk.control(&Command::Pointer { x: 320., y: 300. });
    desk.until("the banner closes", |report| is(report, Role::Banner, false));
    for open in [true, false] {
        desk.control(&Command::Toggle { name: "calendar".into() });
        let is_so = |report: &Report| report.surfaces.iter().any(|s| s.name == "calendar" && s.open == open);
        desk.until("the list opens and closes", is_so);
        std::thread::sleep(Duration::from_millis(400));
    }
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("2F", "notices-wakeups", woken.values().sum::<u64>() as u32);
    drop(app);
}

/// The quick settings were open over a machine that has all there is a tile for, and an app without a window.
#[test]
fn the_shell_sleeps_at_rest_with_the_machine() {
    let machine = laptop();
    let environment = ["SYSTEM", "SESSION"].map(|bus| format!("DBUS_{bus}_BUS_ADDRESS={}", machine.address));
    let app = [("app_id", "org.example.Call"), ("instance", "1")];
    let _portal = async_io::block_on(Monitor::start(&machine.address, &[&app]));
    let Real { desk, shell, folder: _folder } = start_with(&environment, &[]);
    for _ in 0..2 {
        desk.control(&Command::Toggle { name: "quick-settings".into() });
        std::thread::sleep(Duration::from_millis(400));
    }
    // The bus gives everybody 25 seconds for an answer, and what waited for one wakes when they are over.
    std::thread::sleep(Duration::from_secs(26));
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("2F", "machine-wakeups", woken.values().sum::<u64>() as u32);
}

#[test]
fn the_shell_takes_little_memory() {
    let Real { desk, shell, folder: _folder } = start(&[]);
    desk.control(&Command::Overview { view: 1 });
    std::thread::sleep(Duration::from_secs(1));
    let report = desk.report();
    let [x, y, _, height] = report.surfaces.iter().find(|s| s.role == u32::from(Role::Dash)).unwrap().rect.unwrap();
    desk.control(&Command::Reset);
    desk.control(&Command::Pointer { x: x + 50., y: y + height / 2. });
    desk.until("the name of the app is drawn", has_popup);
    desk.control(&Command::Reset);
    for pressed in [true, false] {
        desk.control(&Command::Button { code: RIGHT_BUTTON, pressed });
    }
    desk.until("the menu is drawn", has_popup);
    std::thread::sleep(Duration::from_secs(1));
    budget!("shell", "memory", probe::memory(shell));
}

/// How many bytes a process, or with a thread's number that thread, has read.
pub fn has_read(process: u32, thread: Option<u32>) -> u64 {
    let of = thread.map_or(String::new(), |thread| format!("/task/{thread}"));
    let io = std::fs::read_to_string(format!("/proc/{process}{of}/io")).unwrap();
    io.lines().find_map(|line| line.strip_prefix("rchar: ")).unwrap().parse().unwrap()
}

#[test]
fn the_installed_apps_are_not_read_by_the_thread_that_draws() {
    let Real { desk: _desk, shell, folder } = start(&[]);
    // The first thread of a process has its number.
    let read = || [None, Some(shell)].map(|thread| has_read(shell, thread));
    let before = read();
    let text = format!("[Desktop Entry]\nType=Application\nName=Long\nExec=true\n#{}\n", "x".repeat(1_000_000));
    for i in 0..8 {
        std::fs::write(folder.path().join(format!("applications/org.example.Long{i}.desktop")), &text).unwrap();
    }
    let all = 8 * text.len() as u64;
    let deadline = Instant::now() + Duration::from_secs(20);
    while read()[0] - before[0] < all {
        assert!(Instant::now() < deadline, "they are not read");
        std::thread::sleep(Duration::from_millis(50));
    }
    let main = read()[1] - before[1];
    assert!(main < all / 8, "the main thread has read {main} bytes");
}

#[test]
fn the_shell_starts_without_plugins() {
    let Real { mut desk, folder: _folder, .. } = start(&["--no-plugins"]);
    assert!(desk.is_alive());
}
