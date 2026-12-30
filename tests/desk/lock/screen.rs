//! The lock that is shipped, `dwerg-shell --lock`, with PAM services of the tests' own. They are written into the container's
//! `/etc/pam.d`, so nothing here asks a real account.

use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, golden, program, root};
use rustix::{
    io::Errno,
    process::{Pid, Resource, Rlimit, Signal, kill_process, prlimit, test_kill_process},
};
use zbus::{
    fdo,
    zvariant::{OwnedValue, Value},
};

use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options;

use super::{
    BLACK, ENTER, ESCAPE, RED, button, key, point,
    seen::{allow, program as program_of},
    tap,
};
use crate::{
    protocols::capture::Stream,
    stage::around,
    windows::{app, client::App, window_at},
};

const BACKSPACE: u32 = 14;
const SPACE: u32 = 57;
const CAPS_LOCK: u32 = 58;
/// The keys of `linux/input-event-codes.h`, by row and from the first one.
pub(super) const ROWS: [(u32, &str); 3] = [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];

/// Near the end of the entry on the first display, where nothing is written.
const ENTRY: (u32, u32) = (1130, 611);

/// Where the lower part of the first display begins.
const PROMPT: u32 = 540;

/// The lower part of the first display. Above it is the time, which goes on.
fn prompt(picture: &Image) -> Image {
    picture.part((0, PROMPT, 1920, 540))
}

struct Lock {
    desk: Desk,
    pid: u32,
    _app: App,
    home: tempfile::TempDir,
}

fn install() {
    assert_eq!(std::env::var("DWERG_DEV").as_deref(), Ok("1"), "these run in the build container only, for /etc/pam.d");
    let script = root().join("tests/desk/lock/proof.sh");
    let proves = script.display();
    // One word has PAM wait for longer than anything may hang: 24 s, and up to a half less or more.
    let waits = format!(
        "auth [success=1 default=ignore] pam_exec.so quiet expose_authtok {proves} late\nauth optional pam_faildelay.so delay=24000000\n"
    );
    // One has PAM say that what it needs is not there.
    let away = format!(
        "auth [success=1 default=ignore] pam_exec.so quiet expose_authtok {proves} away\nauth [default=die] pam_debug.so auth=authinfo_unavail\n"
    );
    let waits = away + &waits;
    // Every service asks it first, so where it finds one nobody comes in in any test.
    let [module, reader] = ["socket", "reader"].map(|name| {
        let module = Path::new("/tmp").join(format!("dwerg-{name}-{}.so", std::process::id()));
        let mut compiler = process::Command::new("cc");
        compiler.args(["-shared", "-fPIC", "-o"]).arg(&module).arg(root().join(format!("tests/desk/lock/{name}.c")));
        assert!(compiler.status().unwrap().success());
        module
    });
    let first = format!("auth requisite {}", module.display());
    // The account is one that may not log in any more, and its user is still let in again.
    let last = "account required pam_deny.so\n";
    let asks = format!("auth [success=done default=ignore] pam_exec.so quiet stdout expose_authtok {proves} password");
    let password = format!("{first}\n{asks}\n{waits}auth required pam_deny.so\n{last}");
    let finger = format!("{first}\nauth required {}\n{last}", reader.display());
    for (name, text) in [("dwerg", password), ("dwerg-fingerprint", finger)] {
        let file = Path::new("/etc/pam.d").join(name);
        // Other tests read it at the same time.
        let new = file.with_extension(std::process::id().to_string());
        fs::write(&new, text).unwrap();
        fs::rename(new, file).unwrap();
    }
}

impl Lock {
    fn start() -> Self {
        Self::of(&program("dwerg-shell"), None)
    }

    /// `wait` is what an earlier process has left of a wait, in milliseconds, in place of what the compositor says.
    fn of(shell: &Path, wait: Option<u32>) -> Self {
        Self::with_clock(shell, wait, ClockKind::Real)
    }

    fn with_clock(shell: &Path, wait: Option<u32>, clock: ClockKind) -> Self {
        Self::on("1920x1080", shell, wait, clock, "", None)
    }

    fn with_settings(shell: &Path, wait: Option<u32>, clock: ClockKind, settings: &str, bus: Option<&str>) -> Self {
        Self::on("1920x1080", shell, wait, clock, settings, bus)
    }

    /// With the user's own settings, and with a bus in place of the one that the compositor would give it.
    fn on(display: &str, shell: &Path, wait: Option<u32>, clock: ClockKind, settings: &str, bus: Option<&str>) -> Self {
        install();
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join("dwerg")).unwrap();
        fs::write(home.path().join("dwerg/settings.toml"), settings).unwrap();
        let outputs = vec![display.into(), "1280x720".into()];
        let desk = Desk::with(DeskOptions { outputs, clock, shell: Vec::new() });
        // A test that is held up between the two halves of a key would write a letter twice.
        desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = false".into() });
        let mut app = app(&desk);
        window_at(&desk, &mut app, "secret", (0., 0.), (1920, 1080), RED);
        let set = ["XDG_CONFIG_HOME", "XDG_DATA_HOME"].map(|name| format!("{name}={}", home.path().display()));
        let mut command = vec!["env".into(), "LANG=en_US.UTF-8".into()];
        command.extend(set);
        command.extend(bus.map(|bus| format!("DBUS_SESSION_BUS_ADDRESS={bus}")));
        command.extend(wait.map(|wait| format!("DWERG_LOCK_WAIT={wait}")));
        command.extend([shell.display().to_string(), "--lock".into()]);
        desk.control(&Command::LockProgram(command));
        desk.control(&Command::AskLock);
        let mut lock = Self { desk, pid: 0, _app: app, home };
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
        self.answered();
        self.rest()
    }

    fn answered(&self) {
        let written = prompt(&self.rest());
        tap(&self.desk, ENTER);
        let entry = |prompt: &Image| prompt.at(ENTRY.0, ENTRY.1 - PROMPT);
        self.desk.until("PAM has answered", |_| {
            // The time above it can be another one before the entry is dimmer.
            let now = prompt(&self.desk.capture(1));
            now != written && entry(&now) == entry(&written)
        });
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
fn the_screen_keyboard_unlocks_by_touch_without_a_shell() {
    let lock = Lock::on("1000x720", &program("dwerg-shell"), None, ClockKind::Real, "keyboard.layouts = ['us']", None);
    crate::a11y::tap(&lock.desk, 500., 380.);
    lock.rest();
    for (x, y) in [(352., 485.), (746., 485.), (500., 550.), (598., 550.), (451., 485.), (845., 675.)] {
        crate::a11y::tap(&lock.desk, x, y);
    }
    lock.opens();
}

#[test]
fn space_reveals_the_prompt_and_is_typed_only_afterwards() {
    let lock = Lock::start();
    let clock = prompt(&lock.rest());
    lock.desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = true\nrepeat-delay = 300".into() });
    key(&lock.desk, SPACE, true);
    lock.desk.until("space brings the prompt", |_| prompt(&lock.desk.capture(1)) != clock);
    std::thread::sleep(Duration::from_millis(650));
    key(&lock.desk, SPACE, false);
    lock.desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = false".into() });
    lock.write("ri");
    tap(&lock.desk, SPACE);
    tap(&lock.desk, BACKSPACE);
    lock.write("ght");
    tap(&lock.desk, ENTER);
    lock.opens();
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
    golden!("lock", "prompt", prompt(&lock.rest()));
    let wrong = lock.answer();
    golden!("lock", "wrong", prompt(&wrong));
    lock.write("noon");
    golden!("lock", "told", prompt(&lock.answer()));
    lock.write("crash");
    golden!("lock", "crashed", prompt(&lock.answer()));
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

/// Whatever is done to a try, the next one waits until that is over.
fn waits(word: &str, seconds: u64, meanwhile: impl Fn(&mut Lock)) {
    let mut lock = Lock::start();
    lock.write(word);
    let written = lock.rest();
    let begin = Instant::now();
    tap(&lock.desk, ENTER);
    lock.desk.until("PAM looks at it", |_| lock.desk.capture(1) != written);
    meanwhile(&mut lock);
    lock.write("right");
    tap(&lock.desk, ENTER);
    // PAM makes up to 36 s of 24.
    while !lock.is_open() && begin.elapsed() < Duration::from_secs(40) {
        std::thread::sleep(Duration::from_millis(50));
    }
    lock.opens();
    assert!(begin.elapsed() > Duration::from_secs(seconds), "the next try did not wait: {:?}", begin.elapsed());
}

#[test]
fn escape_is_no_way_around_the_wait_after_a_wrong_password() {
    waits("hold", 4, |lock| tap(&lock.desk, ESCAPE));
}

#[test]
fn a_wait_of_pams_own_is_as_long_as_it_says() {
    waits("late", 12, |lock| tap(&lock.desk, ESCAPE));
}

#[test]
fn the_end_of_the_lock_is_no_way_around_the_wait() {
    waits("hold", 9, |lock| {
        let old = lock.pid;
        // The compositor ends it by itself where the machine is so busy that it does not answer in time.
        let ended = kill_process(Pid::from_raw(old as i32).unwrap(), Signal::KILL);
        assert!(matches!(ended, Ok(()) | Err(Errno::SRCH)), "{ended:?}");
        lock.desk.until("another one is there", |report| report.lock.is_some_and(|pid| pid != old));
        lock.pid = lock.shows();
    });
}

/// The finger and three passwords are four wrong ones.
#[test]
fn the_fourth_wrong_one_has_the_user_wait() {
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.finger("wrong");
    for _ in 0..2 {
        lock.write("wrong");
        lock.answer();
    }
    lock.write("wrong");
    let begin = Instant::now();
    lock.answered();
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
    assert!(begin.elapsed() > Duration::from_secs(5), "{:?}", begin.elapsed());
}

/// The wait is an hour, so however late a picture is looked at, there is another number to come.
#[test]
fn the_prompt_counts_a_wait_down() {
    let lock = Lock::of(&program("dwerg-shell"), Some(3_600_000));
    lock.write("right");
    tap(&lock.desk, ENTER);
    let mut seen: Vec<Image> = Vec::new();
    // What the reader says comes above the number, which is one more picture.
    lock.desk.until("the number has changed", |_| {
        let now = lock.desk.capture(1);
        let says = now.part((775, 637, 370, 60));
        if now.at(ENTRY.0, ENTRY.1) != BLACK && !seen.contains(&says) {
            seen.push(says);
        }
        seen.len() >= 5
    });
    assert!(!lock.is_open());
}

#[test]
fn enter_that_is_held_is_one_try() {
    let lock = Lock::start();
    lock.desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = true".into() });
    lock.write("wrong");
    key(&lock.desk, ENTER, true);
    std::thread::sleep(Duration::from_secs(2));
    key(&lock.desk, ENTER, false);
    lock.rest();
    let tries = fs::read_to_string(format!("/tmp/dwerg-tries-{}", lock.pid)).unwrap();
    assert_eq!(tries.lines().count(), 1);
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

/// The connection that can end the lock, and what goes over the wires to PAM, is nobody else's.
#[test]
fn nobody_looks_into_the_lock_or_its_conversations() {
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.write("a");
    lock.rest();
    let looks = |pid: u32| {
        let file = |name: &str| format!("/proc/{pid}/{name}");
        fs::read_link(file("fd/0")).is_ok() || fs::File::open(file("mem")).is_ok() || fs::read(file("environ")).is_ok()
    };
    let children = fs::read_to_string(format!("/proc/{0}/task/{0}/children", lock.pid)).unwrap();
    let children: Vec<u32> = children.split_whitespace().map(|pid| pid.parse().unwrap()).collect();
    assert_eq!(children.len(), 2, "one for a password and one for a finger");
    assert!(looks(lock.desk.pid()), "the test could");
    assert!(!looks(lock.pid) && !children.into_iter().any(looks));
}

#[test]
fn a_program_that_was_replaced_while_it_is_locked_lets_the_user_in() {
    let shell = program("dwerg-shell");
    let folder = tempfile::tempdir_in(shell.parent().unwrap()).unwrap();
    let ours = folder.path().join("dwerg-shell");
    fs::hard_link(shell, &ours).unwrap();
    let lock = Lock::of(&ours, None);
    fs::remove_file(&ours).unwrap();
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_pam_that_has_not_what_it_needs_is_asked_in_a_new_process() {
    let lock = Lock::start();
    lock.waits_for_finger();
    let children = || fs::read_to_string(format!("/proc/{0}/task/{0}/children", lock.pid)).unwrap();
    lock.write("away");
    lock.rest();
    let before = children();
    let last = before.split_whitespace().last().unwrap().to_owned();
    lock.answer();
    lock.write("right");
    lock.rest();
    assert!(before.split_whitespace().count() == 2 && !children().split_whitespace().any(|pid| pid == last));
    tap(&lock.desk, ENTER);
    lock.opens();
}

/// The time is there again two minutes after the last key. This waits for them: the lock's own timers are GPUI's, which go by
/// the real clock in the program that is shipped.
#[test]
fn a_prompt_that_was_left_alone_is_the_time_again() {
    let lock = Lock::start();
    lock.waits_for_finger();
    let clock = lock.rest();
    lock.write("wrong");
    let begin = Instant::now();
    let is_clock = || lock.desk.capture(1).at(ENTRY.0, ENTRY.1) == clock.at(ENTRY.0, ENTRY.1);
    lock.rest();
    assert!(!is_clock());
    std::thread::sleep(Duration::from_secs(105));
    assert!(!is_clock());
    while !is_clock() {
        assert!(begin.elapsed() < Duration::from_secs(140));
        std::thread::sleep(Duration::from_millis(100));
    }
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

/// It ends only once it was heard, or the unlock would end with it.
#[test]
fn a_compositor_that_is_busy_hears_of_the_unlock_later() {
    let lock = Lock::start();
    lock.waits_for_finger();
    let desk = Pid::from_raw(lock.desk.pid() as i32).unwrap();
    kill_process(desk, Signal::STOP).unwrap();
    lock.finger("right");
    std::thread::sleep(Duration::from_secs(3));
    kill_process(desk, Signal::CONT).unwrap();
    lock.opens();
    assert_eq!(lock.desk.log().matches("the lock's process ended").count(), 0);
}

/// One that has no file left cannot talk to PAM.
#[test]
fn a_lock_that_cannot_ask_pam_makes_place_for_one_that_can() {
    let mut lock = Lock::start();
    lock.waits_for_finger();
    let old = lock.pid;
    let none = Rlimit { current: Some(0), maximum: Some(0) };
    prlimit(Pid::from_raw(old as i32), Resource::Nofile, none).unwrap();
    lock.write("a");
    lock.desk.until("another one is there", |report| report.lock.is_some_and(|pid| pid != old));
    lock.pid = lock.shows();
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn what_was_written_is_gone_after_escape_and_an_empty_entry_is_no_try() {
    let lock = Lock::start();
    lock.write("wrong");
    tap(&lock.desk, ESCAPE);
    for _ in 0..3 {
        tap(&lock.desk, ENTER);
    }
    golden!("lock", "empty", prompt(&lock.rest()));
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_click_on_any_display_brings_the_prompt() {
    let lock = Lock::start();
    lock.waits_for_finger();
    let clock = lock.rest();
    // The time, the date and the sign of the reader with its line are at their shares of the height, and there is nothing but them and the layout.
    let lines = [[151, 118], [298, 33], [561, 47]];
    let lit = |y: u32| (0..1920).any(|x| clock.at(x, y) != BLACK);
    let of = |y: u32| lines.iter().position(|[top, height]| (*top..top + height).contains(&y));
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

/// Who is in front of it sees that somebody else can as well.
#[test]
fn it_has_the_sign_of_a_shared_screen_while_a_program_sees_it() {
    let lock = Lock::start();
    let corner = |picture: &Image| picture.part((1660, 0, 260, 40));
    let without = corner(&lock.rest());
    allow(&lock.desk, true, true);
    let mut stream = Stream::of_output(program_of(&lock.desk), Options::empty());
    stream.ask(None);
    let is_orange = |picture: &Image| {
        let mut pixels = picture.pixels.as_chunks::<4>().0.iter();
        pixels.any(|pixel| matches!(pixel, [230..=255, 100..=150, 0..=60, _]))
    };
    assert!(!is_orange(&without));
    lock.desk.until("the sign is there", |_| is_orange(&corner(&lock.desk.capture(1))));
    golden!("lock", "seen", corner(&lock.rest()));
    lock.desk.until("the program sees it too", |_| {
        if stream.is_answered() {
            let shown = is_orange(&corner(&stream.image()));
            stream.ask(None);
            return shown;
        }
        false
    });
    allow(&lock.desk, true, false);
    lock.desk.until("the sign has gone", |_| corner(&lock.desk.capture(1)) == without);
}

/// It may have lost its power, and its process would wait for it for ever.
#[test]
fn the_reader_is_asked_anew_after_a_sleep() {
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.desk.control(&Command::Sleeps(true));
    lock.desk.control(&Command::Sleeps(false));
    lock.desk.until("another process waits", |_| lock.readers().len() == 2);
    let first = lock.readers()[0];
    lock.desk.until("the first has ended", |_| test_kill_process(first).is_err());
    lock.finger("right");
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
    golden!("lock", "reader", prompt(&lock.rest()));
    lock.finger("wrong");
    lock.write("a");
    tap(&lock.desk, BACKSPACE);
    golden!("lock", "finger", prompt(&lock.rest()));
    assert!(!lock.is_open());
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

/// After a boot and after too many wrong fingers a reader takes none before a password was right.
#[test]
fn why_a_reader_wants_the_password_stays_there_and_is_no_try() {
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.finger("after-boot");
    lock.desk.control(&Command::Sleeps(true));
    lock.desk.control(&Command::Sleeps(false));
    lock.desk.until("another one begins", |_| lock.readers().len() == 2);
    lock.write("wrong");
    let wants = prompt(&lock.rest());
    let first = prompt(&lock.answer());
    lock.write("wrong");
    lock.answer();
    lock.write("wrong");
    lock.answered();
    // The countdown of a wait is gone again by the time that nothing changes any more.
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(2) {
        assert!(prompt(&lock.desk.capture(1)) == first, "nobody has to wait after three");
    }
    golden!("lock", "wants-password", wants);
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_short_display_has_room_for_every_note() {
    let lock = Lock::on("640x420", &program("dwerg-shell"), None, ClockKind::Real, "", None);
    lock.waits_for_finger();
    lock.finger("after-boot");
    lock.desk.control(&Command::Sleeps(true));
    lock.desk.control(&Command::Sleeps(false));
    lock.desk.until("another one begins", |_| lock.readers().len() == 2);
    tap(&lock.desk, CAPS_LOCK);
    lock.write("wrong");
    tap(&lock.desk, ENTER);
    lock.desk.until("PAM has answered", |_| {
        // The line below the sign, its words and the one about Caps Lock. Only one of the displays has the keyboard.
        [(1, 640, 358..374), (2, 1280, 523..539)].into_iter().all(|(output, width, mut line)| {
            let now = lock.desk.capture(output);
            line.any(|y| (0..width).any(|x| now.at(x, y) != BLACK))
        })
    });
    let now = lock.rest();
    let is_lit = |y| (0..640).any(|x| now.at(x, y) != BLACK);
    assert!((60..198).any(is_lit) && !(198..210).any(is_lit), "the time has made room");
    // The time goes on.
    golden!("lock", "short", now.part((0, 204, 640, 216)));
}

/// Each lock reads the settings as they are then.
#[test]
fn no_finger_unlocks_it_when_the_user_wants_none() {
    let mut lock = Lock::start();
    lock.waits_for_finger();
    let settings = lock.home.path().join("dwerg");
    fs::write(settings.join("settings.toml"), "[lock]\nfingerprint = false").unwrap();
    let old = lock.pid;
    kill_process(Pid::from_raw(old as i32).unwrap(), Signal::KILL).unwrap();
    lock.desk.until("another one is there", |report| report.lock.is_some_and(|pid| pid != old));
    lock.pid = lock.shows();
    lock.finger("right");
    let clock = lock.rest();
    assert!((593..1080).all(|y| (0..1920).all(|x| clock.at(x, y) == BLACK)), "the hint is there and no reader");
    lock.desk.control(&Command::Sleeps(true));
    lock.desk.control(&Command::Sleeps(false));
    lock.rest();
    assert!(lock.readers().is_empty() && !lock.is_open());
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.opens();
}

#[test]
fn a_finger_that_is_wrong_is_told_while_the_reader_waits_for_the_next() {
    let lock = Lock::start();
    lock.waits_for_finger();
    lock.finger("no-match");
    lock.write("a");
    lock.desk.until("it asks for another one", |_| !Path::new(&format!("/tmp/dwerg-finger-{}", lock.pid)).exists());
    golden!("lock", "no-match", prompt(&lock.rest()));
    lock.finger("right");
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

#[test]
fn the_last_picture_says_that_the_session_ends_and_cannot_ask_for_a_password() {
    use crate::windows::shell;
    use dwerg_protocol::client::dwerg_desktop_v1::End;

    let lock = Lock::with_clock(&program("dwerg-shell"), None, ClockKind::Virtual);
    lock.waits_for_finger();
    lock.write("a");
    let mut bar = shell(&lock.desk);
    let model = bar.shell.as_ref().unwrap().get_desktop(&bar.handle, ());
    model.end_session(End::LogOut);
    bar.sync();
    lock.desk.until("only the picture is left", |r| r.holding_session && r.lock != Some(lock.pid));
    lock.shows();
    lock.desk.frame();
    let picture = lock.desk.capture(1);
    let ground = picture.at(30, 30);
    let part = |top, height| picture.part((0, top, 1920, height)).pixels.as_chunks::<4>().0.to_vec();
    assert!(part(500, 80).iter().any(|p| p[0] > 200), "it says nothing");
    assert!(part(0, 500).iter().chain(&part(580, 500)).all(|p| *p == ground), "there is more than the words");
    lock.write("right");
    tap(&lock.desk, ENTER);
    lock.desk.advance(Duration::from_secs(2));
    assert!(lock.desk.capture(1) == picture);
    assert!(!lock.is_open());
}

/// A portal whose look is another one than that of the user's settings.
struct OtherLook(Arc<AtomicBool>);

#[zbus::interface(name = "org.freedesktop.portal.Settings")]
impl OtherLook {
    fn read(&self, namespace: &str, key: &str) -> fdo::Result<OwnedValue> {
        self.read_one(namespace, key)
    }

    fn read_one(&self, _namespace: &str, key: &str) -> fdo::Result<OwnedValue> {
        let dark = Value::from(1_u32);
        let value = (key == "color-scheme").then_some(dark).ok_or_else(|| fdo::Error::Failed("no such key".into()))?;
        self.0.store(true, Ordering::Release);
        Ok(value.try_into().unwrap())
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// Its look is that of the settings file, so it needs nobody on the bus for it.
#[test]
fn the_last_picture_is_the_same_without_a_bus() {
    use crate::{notices::Bus, windows::shell};
    use dwerg_protocol::client::dwerg_desktop_v1::End;

    const SETTINGS: &str = "appearance.style = \"light\"\nclock.format = \"12h\"\nfonts.interface = \"Adwaita Mono 11\"\nfonts.scale = 1.5\n";
    let bus = Bus::start();
    let asked = Arc::new(AtomicBool::new(false));
    let portal = zbus::connection::Builder::address(&*bus.address).unwrap();
    let portal = portal.name("org.freedesktop.portal.Desktop").unwrap();
    let portal = portal.serve_at("/org/freedesktop/portal/desktop", OtherLook(asked.clone())).unwrap();
    let _portal = async_io::block_on(portal.build()).unwrap();
    let picture = |settings: &str, bus: Option<&str>| {
        let lock = Lock::with_settings(&program("dwerg-shell"), None, ClockKind::Virtual, settings, bus);
        asked.store(false, Ordering::Release);
        let mut bar = shell(&lock.desk);
        bar.shell.as_ref().unwrap().get_desktop(&bar.handle, ()).end_session(End::LogOut);
        bar.sync();
        lock.desk.until("only the picture is left", |r| r.holding_session && r.lock != Some(lock.pid));
        lock.shows();
        let asks = || bus.is_some() && !asked.load(Ordering::Acquire);
        lock.desk.until("the portal has said what it has", |_| !asks());
        // What it said would be drawn by then.
        std::thread::sleep(Duration::from_millis(300));
        lock.desk.frame();
        [lock.desk.capture(1), lock.desk.capture(2)]
    };
    let minute = || std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() / 60;
    let [with, without, plain] = loop {
        let begin = minute();
        let all = [picture(SETTINGS, Some(&bus.address)), picture(SETTINGS, None), picture("", None)];
        if minute() == begin {
            break all;
        }
    };
    assert!(with == without);
    assert!(plain != without, "the settings are not in it");
}
