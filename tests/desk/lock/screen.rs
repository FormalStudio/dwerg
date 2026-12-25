//! The lock that is shipped, `dwerg-shell --lock`, with PAM services of the tests' own. They are written into the container's
//! `/etc/pam.d`, so nothing here asks a real account.

use std::{collections::BTreeSet, fs, path::Path, time::Duration};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, golden, program, root};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use super::{BLACK, ENTER, ESCAPE, RED, button, point, tap};
use crate::{
    stage::{around, gnome},
    windows::{app, client::App, window_at},
};

const BACKSPACE: u32 = 14;
/// The keys of `linux/input-event-codes.h`, by row and from the first one.
const ROWS: [(u32, &str); 3] = [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];

struct Lock {
    desk: Desk,
    pid: u32,
    _app: App,
    _home: tempfile::TempDir,
}

fn install() {
    assert_eq!(std::env::var("DWERG_DEV").as_deref(), Ok("1"), "these run in the build container only, for /etc/pam.d");
    let script = root().join("tests/desk/lock/proof.sh");
    let service = |options: &str, proof: &str| {
        let asks = format!("auth [success=done default=ignore] pam_exec.so quiet stdout {options}");
        // The account is one that may not log in any more, and its user is still let in again.
        format!("{asks} {} {proof}\nauth required pam_deny.so\naccount required pam_deny.so\n", script.display())
    };
    for (name, text) in [("dwerg", service("expose_authtok", "password")), ("dwerg-fingerprint", service("", "finger"))]
    {
        let file = Path::new("/etc/pam.d").join(name);
        // Other tests read it at the same time.
        let new = file.with_extension(std::process::id().to_string());
        fs::write(&new, text).unwrap();
        fs::rename(new, file).unwrap();
    }
}

impl Lock {
    fn start() -> Self {
        install();
        let home = tempfile::tempdir().unwrap();
        let outputs = vec!["1920x1080".into(), "1280x720".into()];
        let desk = Desk::with(DeskOptions { outputs, clock: ClockKind::Real, shell: Vec::new() });
        // A test that is held up between the two halves of a key would write a letter twice.
        desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = false".into() });
        let mut app = app(&desk);
        window_at(&desk, &mut app, "secret", (0., 0.), (1920, 1080), RED);
        let set = ["XDG_CONFIG_HOME", "XDG_DATA_HOME"].map(|name| format!("{name}={}", home.path().display()));
        let mut command = vec!["env".into(), "LANG=en_US.UTF-8".into()];
        command.extend(set);
        command.extend([program("dwerg-shell").display().to_string(), "--lock".into()]);
        desk.control(&Command::LockProgram(command));
        desk.control(&Command::AskLock);
        let mut lock = Self { desk, pid: 0, _app: app, _home: home };
        lock.pid = lock.shows();
        lock
    }

    /// Waits until every display has a picture of the lock.
    fn shows(&self) -> u32 {
        let drawn = |report: &dwerg_test::Report| report.surfaces.iter().filter(|s| s.picture.is_some()).count() == 2;
        self.desk.until("the lock is drawn", drawn).lock.unwrap()
    }

    fn write(&self, text: &str) {
        for letter in text.chars() {
            let row = ROWS.iter().find_map(|(first, row)| Some(first + row.find(letter)? as u32));
            tap(&self.desk, row.unwrap());
        }
    }

    fn is_open(&self) -> bool {
        !self.desk.report().locked.0
    }

    fn opens(&self) {
        self.desk.until("it is unlocked", |report| !report.locked.0);
        self.desk.until("its processes have ended", |report| report.lock.is_none());
    }

    /// Presses Enter, and gives the picture once PAM has answered. The entry is dimmer until then than in what was there.
    fn answer(&self) -> Image {
        let written = self.rest();
        tap(&self.desk, ENTER);
        self.desk.until("PAM has answered", |_| {
            let now = self.desk.capture(1);
            now != written && now.at(1130, 519) == written.at(1130, 519)
        });
        self.rest()
    }

    /// The picture once nothing changes any more.
    fn rest(&self) -> Image {
        let mut last = self.desk.capture(1);
        let mut same = 0;
        while same < 10 {
            std::thread::sleep(Duration::from_millis(50));
            let next = self.desk.capture(1);
            same = if next == last { same + 1 } else { 0 };
            last = next;
        }
        last
    }

    /// The processes that have read a finger.
    fn readers(&self) -> Vec<Pid> {
        let text = fs::read_to_string(format!("/tmp/dwerg-readers-{}", self.pid)).unwrap_or_default();
        text.lines().filter_map(|line| Pid::from_raw(line.parse().ok()?)).collect()
    }

    fn finger(&self, says: &str) {
        fs::write(format!("/tmp/dwerg-finger-{}", self.pid), says).unwrap();
    }

    fn waits_for_finger(&self) {
        self.desk.until("the reader waits", |_| !self.readers().is_empty());
    }
}

#[test]
fn the_first_letter_is_already_one_of_the_password() {
    let lock = Lock::start();
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_wrong_password_a_pam_that_hangs_and_one_that_crashes_leave_the_way_in_open() {
    let lock = Lock::start();
    lock.waits_for_finger();
    let clock = lock.rest();
    lock.write("wrong");
    golden!("lock", "prompt", lock.rest());
    let wrong = lock.answer();
    golden!("lock", "wrong", wrong);
    lock.write("noon");
    golden!("lock", "told", lock.answer());
    lock.write("crash");
    golden!("lock", "crashed", lock.answer());
    lock.write("hang");
    tap(&lock.desk, ENTER);
    lock.rest();
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.rest();
    assert!(!lock.is_open(), "it still looks at the last one");
    tap(&lock.desk, ESCAPE);
    let back = lock.rest();
    assert!(back.bounds(BLACK) == clock.bounds(BLACK) && back != wrong);
    lock.write("rightx");
    tap(&lock.desk, BACKSPACE);
    tap(&lock.desk, ENTER);
    lock.opens();
    assert_eq!(lock.readers().len(), 1, "one conversation for all of the lock");
}

#[test]
fn what_was_written_is_gone_after_escape_and_an_empty_entry_is_no_try() {
    let lock = Lock::start();
    lock.write("wrong");
    tap(&lock.desk, ESCAPE);
    for _ in 0..3 {
        tap(&lock.desk, ENTER);
    }
    golden!("lock", "empty", lock.rest());
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_click_on_any_display_brings_the_prompt() {
    let lock = Lock::start();
    let clock = lock.rest();
    // The time, the date and the hint are where GNOME's are, and there is nothing but them and the layout.
    let lines = ["time", "date", "hint"].map(|part| gnome("lock", &format!(".unlock-dialog-clock-{part}"))[0]);
    let lit = |y: u32| (0..1920).any(|x| clock.at(x, y) != BLACK);
    let of = |y: u32| lines.iter().position(|[_, top, _, height]| (*top..top + height).contains(&i64::from(y)));
    assert_eq!((40..1080).filter(|y| lit(*y)).map(of).collect::<BTreeSet<_>>(), [Some(0), Some(1), Some(2)].into());
    let [left, _, width, _] =
        around((40..1080).flat_map(|y| (0..1920).map(move |x| (x, y))).filter(|(x, y)| clock.at(*x, *y) != BLACK));
    assert!((left + width / 2 - 960).abs() <= 3, "{left} {width}");
    point(&lock.desk, 2500., 300.);
    button(&lock.desk, true);
    button(&lock.desk, false);
    assert!(lock.rest() != clock);
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_finger_opens_it_and_a_wrong_one_does_not() {
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.finger("right");
    lock.opens();
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.finger("wrong");
    lock.write("a");
    tap(&lock.desk, BACKSPACE);
    golden!("lock", "finger", lock.rest());
    assert!(!lock.is_open());
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn one_that_is_killed_leaves_no_conversation_behind() {
    let mut lock = Lock::start();
    lock.waits_for_finger();
    lock.write("righ");
    let readers = lock.readers();
    kill_process(Pid::from_raw(lock.pid as i32).unwrap(), Signal::KILL).unwrap();
    let old = lock.pid;
    lock.desk.until("another one is there", |report| report.lock.is_some_and(|pid| pid != old));
    lock.pid = lock.shows();
    lock.desk.until("the reader is free", |_| readers.iter().all(|pid| test_kill_process(*pid).is_err()));
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}
