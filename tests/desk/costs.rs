//! What the shell that is shipped, `dwerg-shell`, costs with the bar, the dash and its menu, at a real time.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Report, Role, budget, probe, program};
use tempfile::TempDir;

use crate::{dash::APPS, stage::*};

pub struct Real {
    pub desk: Desk,
    /// Its process.
    pub shell: u32,
    pub folder: TempDir,
}

pub fn start(arguments: &[&str]) -> Real {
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
fn begin_a_minute() {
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
    begin_a_minute();
    let woken = probe::wakeups(&[shell]);
    println!("{woken:?}");
    budget!("shell", "wakeups", woken.values().sum::<u64>() as u32);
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
