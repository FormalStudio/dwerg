//! The compositor as the login screen: locked from the start, with nothing behind it, and gone once somebody is let in.

use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::OwnedFd,
        unix::net::{UnixDatagram, UnixListener, UnixStream},
    },
    path::Path,
    process,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_curtain::{Access, FACE, Keeper, Login, Look, Nowhere, Part, Terminals, serve};
use dwerg_test::{Desk, Image, Report, golden, program, root};
use rustix::process::{Pid, Signal, kill_process};

#[path = "../../../crates/dwerg-services/tests/logind/mod.rs"]
mod logind;
#[path = "../../../crates/dwerg-setup/tests/logind/mod.rs"]
#[allow(dead_code, reason = "the login screen needs a part of it")]
mod sessions;

use self::logind::Logind;
use super::{A, ENTER, ESCAPE, button, passage::log_out, point, screen::ROWS, tap};
use crate::{notices::Bus, overview::wallpaper::hang, windows::ms};

const BACKSPACE: u32 = 14;
const TAB: u32 = 15;
const DOWN: u32 = 108;
const HOME: u32 = 102;
const END: u32 = 107;
const F6: u32 = 64;

const GREEN: [u8; 4] = [0x2e, 0xc2, 0x7e, 255];

/// A login screen that does this, and where it writes of it.
fn greeter(mode: &str) -> (tempfile::TempDir, Desk) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("mode"), mode).unwrap();
    let program = vec![program("dwerg-lock").into(), dir.path().into()];
    let desk = Desk::greeter(&["640x480"; 2], ClockKind::Real, program, &dir.path().join("curtain"));
    (dir, desk)
}

fn comes(desk: &Desk) -> Report {
    desk.until("the login screen is there", |report| {
        report.lock.is_some() && [1, 2].iter().all(|output| desk.capture(*output).at(300, 200) == GREEN)
    })
}

#[test]
fn a_login_screen_is_locked_from_the_start_and_ends_when_somebody_is_let_in() {
    let (_dir, mut desk) = greeter("works");
    assert!(desk.report().locked.0, "before anything is shown");
    comes(&desk);
    tap(&desk, A);
    assert!(desk.report().locked.0);
    // It ends before it could hear that the key is up again.
    desk.control(&Command::Key { code: ENTER, pressed: true });
    assert!(desk.ends());
}

#[test]
fn a_login_screen_has_no_socket_for_apps_and_none_for_x11() {
    let (_dir, desk) = greeter("works");
    comes(&desk);
    let files = std::fs::read_dir(desk.dir()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap());
    let sockets: Vec<_> = files.filter(|name| name.starts_with("wayland")).collect();
    assert!(sockets.is_empty(), "{sockets:?}");
    assert_eq!(desk.report().x11, None);
}

#[test]
fn a_login_screen_that_dies_comes_again_and_lets_nobody_in() {
    let (dir, mut desk) = greeter("works");
    let first = comes(&desk).lock.unwrap();
    kill_process(Pid::from_raw(first as i32).unwrap(), Signal::KILL).unwrap();
    let begin = Instant::now();
    while desk.report().lock == Some(first) {
        assert!(begin.elapsed() < Duration::from_secs(60), "its end is not heard of");
        std::thread::sleep(ms(5));
    }
    assert!(desk.report().locked.0);
    comes(&desk);
    assert_eq!(std::fs::read_to_string(dir.path().join("starts")).unwrap().lines().count(), 2);
    assert!(desk.is_alive());
}

/// Whoever has started it does so again, and gives up after some of those.
#[test]
fn a_login_screen_whose_program_always_ends_or_is_not_there_ends_with_a_failure() {
    for shows in ["false", "/nowhere/dwerg-shell"] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = process::Command::new(program("dwerg-desk"));
        desk.arg(dir.path().join("control")).args(["unused", "real", "640x480", "--greeter", shows]);
        let mut desk = desk.env("XDG_RUNTIME_DIR", dir.path()).stderr(process::Stdio::null()).spawn().unwrap();
        let begin = Instant::now();
        let ended = loop {
            if let Some(status) = desk.try_wait().unwrap() {
                break Some(status);
            }
            if begin.elapsed() > Duration::from_secs(60) {
                desk.kill().unwrap();
                break None;
            }
            std::thread::sleep(ms(5));
        };
        assert_eq!(ended.map(|status| status.code()), Some(Some(1)), "{shows}");
    }
}

/// A display that takes no frame after its first picture, which has what the login screen shows or is black.
fn lit_with(mode: &str) -> Desk {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("mode"), mode).unwrap();
    // It shows something on the displays that are there when it connects.
    let line = "until [ -e \"$1/go\" ]; do sleep 0.01; done; exec \"$0\" \"$1\"";
    let program = vec!["sh".into(), "-c".into(), line.into(), program("dwerg-lock").into(), dir.path().into()];
    let desk = Desk::greeter(&["640x480"], ClockKind::Virtual, program, &dir.path().join("curtain"));
    desk.until("it runs", |report| report.lock.is_some());
    desk.control(&Command::Come { output: "640x480+fails=1x20".into() });
    fs::write(dir.path().join("go"), "").unwrap();
    let begin = Instant::now();
    while mode == "works" && !dir.path().join("keys").exists() {
        assert!(begin.elapsed() < Duration::from_secs(60), "it shows nothing");
        // Slower than the time there is, for the display waits half a second for it and no longer.
        desk.advance(ms(1));
        std::thread::sleep(ms(5));
    }
    desk.advance(ms(if mode == "works" { 100 } else { 600 }));
    assert!(desk.report().first_pictures.contains(&(2, true)));
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(1100));
    desk
}

#[test]
fn a_display_lit_with_the_login_screen_does_not_owe_a_second_lock_frame() {
    let desk = lit_with("works");
    assert!(desk.report().outputs.iter().all(|output| output.on));
    assert!(!desk.log().contains("a display does not show the lock"));
}

#[test]
fn a_display_that_stays_black_is_lit_again_for_the_login_screen() {
    assert!(lit_with("silent").log().contains("a display does not show the lock"));
}

/// Each has twice as long as the one before, so the third ends more than a minute after the first.
#[test]
fn a_login_screen_that_never_shows_anything_is_given_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = Desk::greeter(
        &["640x480"],
        ClockKind::Virtual,
        vec!["sleep".into(), "600".into()],
        &dir.path().join("curtain"),
    );
    for wait in [10, 20] {
        let before = desk.until("it runs", |report| report.lock.is_some()).lock;
        desk.advance(ms(wait * 1000 + 100));
        desk.until("another one runs", |report| report.lock.is_some_and(|now| Some(now) != before));
    }
    assert!(!desk.ends_within(ms(40_100)));
}

/// Before it has opened anything, too, and also when it is told of the end by nobody.
#[test]
fn a_login_screen_ends_with_whoever_has_started_it() {
    for waits in ["0", "0.02", "1"] {
        let dir = tempfile::tempdir().unwrap();
        let line = "\"$0\" \"$1/control\" unused real 640x480 --greeter cat & echo $! >\"$1/pid\"; sleep $2";
        let mut starts = process::Command::new("sh");
        starts.args(["-c", line]).arg(program("dwerg-desk")).arg(dir.path()).arg(waits);
        assert!(starts.env("XDG_RUNTIME_DIR", dir.path()).stderr(process::Stdio::null()).status().unwrap().success());
        let desk = fs::read_to_string(dir.path().join("pid")).unwrap();
        let folder = Path::new("/proc").join(desk.trim());
        // Nobody may wait for it in the test's container, where its name stays.
        let runs = || fs::read_to_string(folder.join("cmdline")).is_ok_and(|line| line.contains("dwerg-desk"));
        let begin = Instant::now();
        while runs() {
            assert!(begin.elapsed() < Duration::from_secs(60), "it stays, after {waits} s");
            std::thread::sleep(ms(5));
        }
    }
}

/// greetd as far as the login screen needs it: `right` lets anybody in.
struct Greetd {
    asked: Arc<Mutex<Vec<serde_json::Value>>>,
    /// How long it takes until the next login is asked for a password.
    late: Arc<Mutex<Duration>>,
}

impl Greetd {
    fn at(path: &Path) -> Self {
        let listener = UnixListener::bind(path).unwrap();
        let asked = Arc::<Mutex<Vec<_>>>::default();
        let late = Arc::<Mutex<_>>::default();
        let (heard, waits) = (asked.clone(), late.clone());
        std::thread::spawn(move || {
            for login in listener.incoming() {
                let (login, heard, waits) = (login.unwrap(), heard.clone(), waits.clone());
                std::thread::spawn(move || answer(login, &heard, &waits));
            }
        });
        Self { asked, late }
    }

    fn is_late_once(&self, by: Duration) {
        *self.late.lock().unwrap() = by;
    }

    fn asked(&self, what: &str) -> Vec<serde_json::Value> {
        self.asked.lock().unwrap().iter().filter(|request| request["type"] == what).cloned().collect()
    }
}

/// What pam_unix does where a password that was right is too old. greetd waits for an answer to what is only told, too.
fn renews(request: &serde_json::Value, told: &mut usize) -> Option<&'static str> {
    const TELLS: [&str; 5] = [
        r#"{"type":"auth_message","auth_message_type":"info","auth_message":"You are required to change your password immediately (administrator enforced)."}"#,
        r#"{"type":"auth_message","auth_message_type":"info","auth_message":"Changing password for leo."}"#,
        r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Current password: "}"#,
        r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"New password: "}"#,
        r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Retype new password: "}"#,
    ];
    if *told == 0 && request["response"] != "old" {
        return None;
    }
    *told += 1;
    TELLS.get(*told - 1).copied()
}

/// What modules say after these answers, of which the last one ends the try.
fn tells(answer: &str) -> Vec<String> {
    let message = |kind: &str, text: &str| {
        serde_json::json!({"type": "auth_message", "auth_message_type": kind, "auth_message": text}).to_string()
    };
    let paragraph = "Computers in the editing rooms will restart during the night. Save your work and log out first.";
    let refused = || r#"{"type":"error","error_type":"auth_error","description":"no"}"#.to_owned();
    match answer {
        "locked" => vec![
            message("error", "The account is locked due to 3 failed logins."),
            message("error", "(10 minutes left to unlock)"),
            refused(),
        ],
        "news" => {
            let lines = [
                "The studio will close for maintenance on Saturday at 18:00. Save your work and log out before you leave.",
                "",
                paragraph,
                "You can use the computers in the library until 21:00.",
                "",
                "The studio will reopen on Monday at 08:00.",
            ];
            let lines = lines.iter().map(|line| message("info", if line.is_empty() { "\n" } else { line }));
            lines.chain([message("secret", "Password: ")]).collect()
        }
        "long" => {
            let all: Vec<_> = (1..=20).map(|number| format!("{number}. {paragraph}\n")).collect();
            vec![message("info", &all.join("\n")), refused()]
        }
        "code" => {
            let asks =
                "Enter the code that was sent to the telephone whose number ends in 42, or the one from your app:";
            vec![message("visible", asks)]
        }
        _ => Vec::new(),
    }
}

/// Until the login screen closes its end.
fn answer(mut login: UnixStream, heard: &Mutex<Vec<serde_json::Value>>, late: &Mutex<Duration>) {
    let (mut length, mut told, mut next) = ([0; 4], 0, Vec::new().into_iter());
    while login.read_exact(&mut length).is_ok() {
        let mut request = vec![0; u32::from_ne_bytes(length) as usize];
        login.read_exact(&mut request).unwrap();
        let request: serde_json::Value = serde_json::from_slice(&request).unwrap();
        let kind = request["type"].as_str().unwrap();
        let renewed = (kind == "post_auth_message_response").then(|| renews(&request, &mut told)).flatten();
        if kind == "post_auth_message_response" && next.len() == 0 {
            next = tells(request["response"].as_str().unwrap_or_default()).into_iter();
        }
        let said = next.next();
        let reply = match kind {
            _ if said.is_some() => said.as_deref().unwrap(),
            _ if renewed.is_some() => renewed.unwrap(),
            "create_session" => r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#,
            "post_auth_message_response" if told == 0 && request["response"] != "right" => {
                r#"{"type":"error","error_type":"auth_error","description":"no"}"#
            }
            _ => r#"{"type":"success"}"#,
        };
        let is_login = kind == "create_session";
        heard.lock().unwrap().push(request);
        if is_login {
            let late = std::mem::take(&mut *late.lock().unwrap());
            std::thread::sleep(late);
        }
        let length = (reply.len() as u32).to_ne_bytes();
        if login.write_all(&[&length, reply.as_bytes()].concat()).is_err() {
            return;
        }
    }
}

fn write(desk: &Desk, text: &str) {
    for letter in text.chars() {
        tap(desk, ROWS.iter().find_map(|(first, row)| Some(first + row.find(letter)? as u32)).unwrap());
    }
}

const BELOW: (u32, u32, u32, u32) = (0, 440, 1920, 640);

/// The picture below the time.
fn below(desk: &Desk) -> Image {
    desk.capture(1).part(BELOW)
}

/// The picture below the time, once nothing changes any more.
fn rest(desk: &Desk) -> Image {
    rest_of(desk, BELOW)
}

fn rest_of(desk: &Desk, part: (u32, u32, u32, u32)) -> Image {
    let part = || desk.capture(1).part(part);
    let (mut last, mut same) = (part(), 0);
    while same < 10 {
        std::thread::sleep(ms(50));
        let next = part();
        same = if next == last { same + 1 } else { 0 };
        last = next;
    }
    last
}

/// Whether there is anything below the time: behind it is black here.
fn has_prompt(below: &Image) -> bool {
    below.pixels.chunks(4).any(|pixel| pixel[..3] != [0; 3])
}

/// The login screen that is shipped, with these sessions and these people.
fn shipped(sessions: &[&str], people: &[&str]) -> (tempfile::TempDir, Greetd, Desk) {
    shipped_after(None, &[], sessions, people)
}

/// The service that knows who logged in last, in this process.
fn remembers(folder: &Path, boot: &str) {
    remembers_at(folder, boot, Nowhere);
}

/// The same with terminals.
fn remembers_at(folder: &Path, boot: &str, terminals: impl Terminals + 'static) {
    let listener = UnixListener::bind(folder.join(boot)).unwrap();
    let me = rustix::process::getuid().as_raw();
    let keeper = Keeper::new(folder.into(), me, me..=me, boot.into(), terminals);
    std::thread::spawn(move || serve(&listener, keeper));
}

/// After this login, whose desktop did or did not come, and with these variables.
fn shipped_after(
    last: Option<(Login, bool)>,
    environment: &[String],
    sessions: &[&str],
    people: &[&str],
) -> (tempfile::TempDir, Greetd, Desk) {
    let dir = tempfile::tempdir().unwrap();
    if let Some((login, came)) = last {
        // Nobody is asked about a desktop of an earlier start of the machine.
        let before = if came { "before" } else { "curtain" };
        remembers(dir.path(), before);
        dwerg_curtain::tell(&dir.path().join(before), &dwerg_curtain::Order::Opens(login)).unwrap();
        if came {
            remembers(dir.path(), "curtain");
        }
    }
    let folder = dir.path().join("wayland-sessions");
    fs::create_dir(&folder).unwrap();
    for id in sessions {
        let name = match *id {
            "dwerg" => "Dwerg",
            "gnome" => "GNOME",
            other => other,
        };
        let session = format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec=/usr/bin/{id}-session\nDesktopNames={name}\n"
        );
        fs::write(folder.join(format!("{id}.desktop")), session).unwrap();
    }
    let greetd = Greetd::at(&dir.path().join("greetd"));
    let elsewhere = environment.iter().find_map(|set| set.strip_prefix("DWERG_CURTAIN="));
    let curtain = elsewhere.map_or_else(|| dir.path().join("curtain"), Into::into);
    let of = |name, path: std::path::PathBuf| format!("{name}={}", path.display()).into();
    let mut program_of_it = vec![
        "env".into(),
        "LANG=en_US.UTF-8".into(),
        of("GREETD_SOCK", dir.path().join("greetd")),
        of("DWERG_CURTAIN", curtain.clone()),
        // The GPU's drivers are found by it too.
        format!("XDG_DATA_DIRS={}:/usr/local/share:/usr/share", dir.path().display()).into(),
    ];
    // The container can have people of its own.
    let module = dir.path().join("people.so");
    let mut compiler = process::Command::new("cc");
    compiler.args(["-shared", "-fPIC", "-o"]).arg(&module).arg(root().join("tests/desk/lock/people.c"));
    assert!(compiler.status().unwrap().success());
    fs::write(dir.path().join("passwd"), people.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
    program_of_it.extend([of("LD_PRELOAD", module), of("DWERG_TEST_PEOPLE", dir.path().join("passwd"))]);
    program_of_it.extend(environment.iter().map(Into::into));
    program_of_it.extend([program("dwerg-shell").into(), "--greeter".into()]);
    let desk = Desk::greeter(&["1920x1080", "1280x720"], ClockKind::Real, program_of_it, &curtain);
    // A test that is held up between the two halves of a key would write a letter twice.
    desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = false".into() });
    desk.until("the login screen is drawn", |report| {
        report.surfaces.iter().filter(|surface| surface.picture.is_some()).count() == 2
    });
    (dir, greetd, desk)
}

/// Waits until greetd was asked for so many logins.
fn asks(greetd: &Greetd, tries: usize) {
    let begin = Instant::now();
    while greetd.asked("create_session").len() < tries {
        assert!(begin.elapsed() < Duration::from_secs(60), "nobody asks greetd");
        std::thread::sleep(ms(5));
    }
}

fn names(greetd: &Greetd) -> Vec<serde_json::Value> {
    greetd.asked("create_session").iter().map(|asked| asked["username"].clone()).collect()
}

/// The one that is shipped. Nobody is listed here, so whoever logs in writes their name.
#[test]
fn whoever_is_let_in_gets_the_session_and_nobody_else_does() {
    let (_dir, greetd, mut desk) = shipped(&["dwerg"], &[]);
    desk.until("it says what to do once the time was there alone for a moment", |_| has_prompt(&below(&desk)));
    golden!("greeter", "rest", rest(&desk));
    tap(&desk, ENTER);
    golden!("greeter", "name", rest(&desk));
    write(&desk, "kai");
    rest(&desk);
    tap(&desk, ENTER);
    asks(&greetd, 1);
    write(&desk, "wrong");
    golden!("greeter", "password", rest(&desk));
    tap(&desk, ENTER);
    golden!("greeter", "refused", rest(&desk));
    // The prompt goes where somebody presses, and stays there for what they write.
    let press = |x| {
        point(&desk, x, 100.);
        button(&desk, true);
        button(&desk, false);
    };
    let other = || desk.capture(2).part((0, 300, 1280, 420));
    let prompts = || (has_prompt(&rest(&desk)), has_prompt(&other()));
    assert_eq!(prompts(), (true, false));
    press(1920. + 640.);
    desk.until("the prompt is on the other display", |_| has_prompt(&other()));
    write(&desk, "a");
    assert_eq!(prompts(), (false, true));
    press(960.);
    desk.until("it is back", |_| !has_prompt(&other()));
    assert_eq!(prompts(), (true, false));
    tap(&desk, ESCAPE);
    assert!(desk.report().locked.0 && greetd.asked("start_session").is_empty());

    write(&desk, "alejandro");
    tap(&desk, ENTER);
    asks(&greetd, 2);
    write(&desk, "wr");
    // Back to the name, and from there to the time.
    tap(&desk, ESCAPE);
    tap(&desk, ESCAPE);
    write(&desk, "kai");
    tap(&desk, ENTER);
    asks(&greetd, 3);
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(names(&greetd), ["kai", "alejandro", "kai"]);
    let sessions = greetd.asked("start_session");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["cmd"], serde_json::json!(["'/usr/bin/dwerg-session'"]));
    let sent = serde_json::json!(["wrong", "right"]);
    let answers: Vec<_> =
        greetd.asked("post_auth_message_response").iter().map(|asked| asked["response"].clone()).collect();
    assert_eq!(serde_json::json!(answers), sent);
}

/// Which terminal is seen. Any file is one of a card.
#[derive(Clone)]
struct Seen(Arc<AtomicU32>);

impl Terminals for Seen {
    fn active(&self) -> io::Result<u32> {
        Ok(self.0.load(Ordering::Relaxed))
    }

    fn activate(&self, terminal: u32) -> io::Result<()> {
        self.0.store(terminal, Ordering::Relaxed);
        Ok(())
    }

    fn is_card(&self, _: &OwnedFd) -> bool {
        true
    }
}

/// The curtain holds it, on a terminal of its own.
#[test]
fn the_last_picture_stays_for_the_session_and_not_when_the_login_screen_is_stopped() {
    for is_let_in in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let terminals = Seen(Arc::new(AtomicU32::new(7)));
        remembers_at(folder.path(), "socket", terminals.clone());
        let environment = [format!("DWERG_CURTAIN={}", folder.path().join("socket").display())];
        let (_dir, greetd, mut desk) = shipped_after(None, &environment, &["dwerg"], &[]);
        if is_let_in {
            tap(&desk, ENTER);
            write(&desk, "kai");
            tap(&desk, ENTER);
            asks(&greetd, 1);
            write(&desk, "right");
            assert_eq!(terminals.active().unwrap(), 7);
            tap(&desk, ENTER);
        } else {
            desk.control(&Command::Terminate);
        }
        assert!(desk.ends());
        assert_eq!(terminals.active().unwrap(), if is_let_in { 9 } else { 7 });
    }
}

/// The clock can take longer than the end of a session, and so can a display. The wallpaper is a better picture than none.
/// Where it is not for the login screen, the usual one has to come first, and what was shown before is taken back.
#[test]
fn a_session_leaves_its_picture_also_before_the_clock_is_in_it() {
    let own = "appearance.wallpaper = \"#0000c8\"\n";
    let hidden = format!("{own}privacy.show-at-login = false\n");
    for (wallpaper, second) in [("", "@60"), (own, "@60"), ("", "@1"), (&hidden, "@60")] {
        let folder = tempfile::tempdir().unwrap();
        let terminals = Seen(Arc::new(AtomicU32::new(7)));
        remembers_at(folder.path(), "socket", terminals.clone());
        let (socket, me) = (folder.path().join("socket"), rustix::process::getuid().as_raw());
        let papers = vec![dwerg_curtain::Paper { size: (1, 1), at: None }];
        dwerg_curtain::looks(&socket, &Look { mark: 1, papers, ..Look::default() }, vec![vec![0; 3]]).unwrap();
        let mut desk =
            Desk::with_curtain(&["640x480", &format!("640x480{second}")], ClockKind::Real, wallpaper, &socket);
        let is_there = |output: u32| wallpaper.is_empty() || desk.capture(output).at(320, 470) == [0, 0, 200, 255];
        desk.until("the wallpaper is there", |_| [1, 2].into_iter().all(is_there));
        // It shows nothing.
        desk.control(&Command::LockProgram(vec!["cat".into()]));
        desk.control(&Command::Terminate);
        assert!(desk.ends());
        assert_eq!(terminals.active().unwrap(), 9, "{wallpaper}{second}");
        let left = dwerg_curtain::look(&socket, me, None).unwrap().0;
        assert_eq!(left.papers.is_empty(), wallpaper == hidden, "{wallpaper}{second}");
    }
}

/// Whatever was on it before would stay with the picture.
#[test]
fn a_session_leaves_no_picture_while_a_panel_behind_its_lid_is_still_on() {
    let folder = tempfile::tempdir().unwrap();
    let terminals = Seen(Arc::new(AtomicU32::new(7)));
    remembers_at(folder.path(), "socket", terminals.clone());
    let outputs = ["640x480+notch=60x20+stays", "640x480"];
    let mut desk = Desk::with_curtain(&outputs, ClockKind::Real, "", &folder.path().join("socket"));
    desk.control(&Command::LockProgram(vec!["cat".into()]));
    desk.control(&Command::Lid(true));
    desk.until("the panel is no display any more", |report| report.outputs.len() == 1);
    desk.control(&Command::Terminate);
    assert!(desk.ends());
    assert_eq!(terminals.active().unwrap(), 7);
}

/// A session after a login screen that has left its picture, and its folder.
fn arrives() -> (tempfile::TempDir, UnixDatagram, Desk) {
    let dir = tempfile::tempdir().unwrap();
    remembers_at(dir.path(), "curtain", Seen(Arc::new(AtomicU32::new(9))));
    let notify = dir.path().join("notify");
    let systemd = UnixDatagram::bind(&notify).unwrap();
    let desk = Desk::after_greeter(&notify, &dir.path().join("curtain"), &program("dwerg-shell"));
    (dir, systemd, desk)
}

fn is_ready(desk: &Desk) -> bool {
    desk.advance(Duration::from_nanos(1));
    desk.report().first_pictures.contains(&(1, true))
}

/// The time and the wallpaper stand still from one process to the next, and only then the desktop comes.
#[test]
fn a_session_begins_with_the_last_picture_of_the_login_screen() {
    let hills = |x: u32, y: u32| [(x / 8) as u8, (y / 5) as u8, if x > 900 { 200 } else { 40 }, 255];
    // Without the corner, which leaves with the prompt.
    let time = (0, 0, 1800, 480);
    let minute = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() / 60;
    let begin = Instant::now();
    loop {
        let now = minute();
        let (_folder, _greetd, before) = shipped(&["dwerg"], &[]);
        hang(&before, "hills.png", (1920, 1080), hills);
        before.until("the wallpaper is there", |report| report.wallpapers > 0);
        let last = rest_of(&before, time);

        let (_dir, _systemd, desk) = arrives();
        hang(&desk, "hills.png", (1920, 1080), hills);
        desk.control(&Command::Come { output: "1920x1080".into() });
        while !is_ready(&desk) {
            assert!(begin.elapsed() < Duration::from_secs(120), "it has no first picture");
            std::thread::sleep(ms(5));
        }
        let report = desk.report();
        assert!(!report.locked.0, "nothing is locked");
        assert!(report.lock.is_some(), "the clock is there");
        desk.control(&Command::Lit { output: 1 });
        desk.frame();
        let first = desk.capture(1).part(time);
        if now != minute() {
            continue;
        }
        assert!(first.pixels.chunks(4).any(|pixel| pixel[..3] == [255; 3]), "there is no clock");
        // Two processes round the blur and the letters alike.
        assert!(first == last, "it is another picture");
        // It waits one second for the bar, and the clock is gone long before the wallpaper is sharp.
        desk.advance(ms(950));
        assert!(desk.capture(1).part(time) == first);
        desk.advance(ms(300));
        assert!(!desk.capture(1).part(time).pixels.chunks(4).any(|pixel| pixel[..3] == [255; 3]), "the clock stays");
        desk.until("its process ends", |report| report.lock.is_none());
        return;
    }
}

#[test]
fn a_session_without_the_clock_of_the_login_screen_comes_all_the_same() {
    // One that has nothing to show, and one that ends.
    for lock in ["cat", "false"] {
        let dir = tempfile::tempdir().unwrap();
        remembers_at(dir.path(), "curtain", Seen(Arc::new(AtomicU32::new(9))));
        let notify = dir.path().join("notify");
        let _systemd = UnixDatagram::bind(&notify).unwrap();
        let desk = Desk::after_greeter(&notify, &dir.path().join("curtain"), Path::new(lock));
        desk.control(&Command::Come { output: "640x480".into() });
        desk.advance(ms(1100));
        assert!(is_ready(&desk), "{lock}");
        desk.control(&Command::Lit { output: 1 });
        let report = desk.until("nothing is left of it", |report| report.lock.is_none());
        assert!(!report.locked.0);
    }
}

/// Whoever locks in that moment gets the lock, and not the clock that can end nothing.
#[test]
fn a_session_that_is_locked_while_it_comes_has_a_lock_of_its_own() {
    let (_dir, _systemd, desk) = arrives();
    desk.control(&Command::Come { output: "640x480".into() });
    let clock = desk.report().lock;
    desk.control(&Command::AskLock);
    let is_other = |report: &Report| report.locked.0 && report.lock.is_some() && report.lock != clock;
    desk.until("the lock is there", is_other);
}

const PEOPLE: [&str; 5] = [
    "root:x:0:0::/root:/bin/sh",
    "leo:x:1003:1003:Leo Costa:/home/leo:/bin/sh",
    "alba:x:1001:1001:Alba Mart\u{ed}n:/home/alba:/bin/sh",
    "ines:x:1002:1002:In\u{e9}s de la Cruz \u{c1}lvarez de Toledo y Villanueva:/home/ines:/bin/sh",
    "web:x:1004:1004::/srv:/usr/bin/nologin",
];

#[test]
fn one_of_several_is_chosen_and_a_name_that_is_not_there_can_be_written() {
    let (_dir, greetd, mut desk) = shipped(&["dwerg"], &PEOPLE);
    tap(&desk, ENTER);
    golden!("greeter", "people", rest(&desk));
    assert!(names(&greetd).is_empty(), "nobody is chosen yet");
    write(&desk, "i");
    tap(&desk, ENTER);
    asks(&greetd, 1);
    write(&desk, "wr");
    golden!("greeter", "chosen", rest(&desk));
    // Another one instead, whose prompt has nothing of the first one's. The first button after the entry is the arrow.
    tap(&desk, TAB);
    tap(&desk, TAB);
    tap(&desk, ENTER);
    tap(&desk, DOWN);
    golden!("greeter", "other", rest(&desk));
    tap(&desk, ENTER);
    asks(&greetd, 2);
    // Escape goes to the time, and from the list back to whoever it was opened from.
    tap(&desk, ESCAPE);
    tap(&desk, ENTER);
    tap(&desk, TAB);
    tap(&desk, ENTER);
    write(&desk, "kai");
    tap(&desk, ENTER);
    asks(&greetd, 3);
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(names(&greetd), ["ines", "leo", "kai"]);
    let answers = greetd.asked("post_auth_message_response");
    assert_eq!(answers.len(), 1, "nothing that was written for somebody else was sent");
}

#[test]
fn another_desktop_is_opened_for_the_one_login_it_was_chosen_for() {
    let (_dir, greetd, mut desk) = shipped(&["dwerg", "gnome"], &PEOPLE[1..2]);
    tap(&desk, ENTER);
    asks(&greetd, 1);
    write(&desk, "wrong");
    // The arrow, somebody else, and the desktop.
    (0..3).for_each(|_| tap(&desk, TAB));
    tap(&desk, ENTER);
    golden!("greeter", "desktops", rest(&desk));
    tap(&desk, DOWN);
    tap(&desk, ENTER);
    // The keyboard is with the entry again, which has what was written.
    golden!("greeter", "gnome", rest(&desk));
    tap(&desk, ENTER);
    rest(&desk);
    write(&desk, "a");
    asks(&greetd, 2);
    tap(&desk, BACKSPACE);
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(greetd.asked("start_session")[0]["cmd"], serde_json::json!(["'/usr/bin/gnome-session'"]));
}

#[test]
fn a_password_that_is_too_old_is_changed_or_left_as_it_is() {
    let (_dir, greetd, mut desk) = shipped(&["dwerg", "gnome"], &PEOPLE[1..2]);
    let enter = |text| {
        write(&desk, text);
        tap(&desk, ENTER);
        rest(&desk)
    };
    tap(&desk, ENTER);
    asks(&greetd, 1);
    golden!("greeter", "expired", enter("old"));
    enter("old");
    // The arrow, and the one button that there is.
    tap(&desk, TAB);
    tap(&desk, TAB);
    tap(&desk, ENTER);
    asks(&greetd, 2);
    let again = enter("old");
    golden!("greeter", "expired", again);
    golden!("greeter", "expired-new", enter("old"));
    golden!("greeter", "expired-again", enter("new"));
    assert!(greetd.asked("start_session").is_empty());
    write(&desk, "new");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(greetd.asked("start_session").len(), 1);
}

fn ines(desktop: &str) -> Login {
    Login { name: "ines".into(), id: Some(1002), desktop: desktop.into() }
}

/// What greetd was asked to start.
fn started(greetd: &Greetd) -> serde_json::Value {
    greetd.asked("start_session").iter().map(|asked| asked["cmd"][0].clone()).collect()
}

#[test]
fn whoever_logged_in_last_is_asked_first_and_gets_the_desktop_they_had() {
    let (dir, greetd, mut desk) = shipped_after(Some((ines("gnome"), true)), &[], &["dwerg", "gnome"], &PEOPLE);
    tap(&desk, ENTER);
    asks(&greetd, 1);
    write(&desk, "right");
    golden!("greeter", "last", rest(&desk));
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(
        (names(&greetd), started(&greetd)),
        (vec!["ines".into()], serde_json::json!(["'/usr/bin/gnome-session'"]))
    );
    let last = dwerg_curtain::known(&dir.path().join("curtain")).unwrap().last.unwrap();
    assert!(last.login == ines("gnome") && last.is_unseen, "{last:?}");
}

/// Until the button that has the keyboard is there, which has a ring in the accent's colour.
fn says_it_failed(desk: &Desk) -> Image {
    desk.until("it is said that the desktop did not start", |_| {
        below(desk).pixels.chunks(4).any(|pixel| pixel[2] > 128 && pixel[0] < pixel[2] / 2)
    });
    rest(desk)
}

#[test]
fn after_a_desktop_that_did_not_start_another_one_is_a_press_away() {
    let (_dir, greetd, mut desk) = shipped_after(Some((ines("dwerg"), false)), &[], &["dwerg", "gnome"], &PEOPLE);
    says_it_failed(&desk);
    write(&desk, "wr");
    golden!("greeter", "failed", rest(&desk));
    assert!(names(&greetd).is_empty(), "nothing begins by itself");
    tap(&desk, ENTER);
    asks(&greetd, 1);
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(
        (names(&greetd), started(&greetd)),
        (vec!["ines".into()], serde_json::json!(["'/usr/bin/gnome-session'"]))
    );
}

#[test]
fn a_desktop_that_did_not_start_is_tried_again_or_is_one_of_several() {
    let sessions = ["dwerg", "gnome", "sway"];
    let (_dir, greetd, mut desk) = shipped_after(Some((ines("dwerg"), false)), &[], &sessions, &PEOPLE);
    says_it_failed(&desk);
    tap(&desk, DOWN);
    golden!("greeter", "failed-several", rest(&desk));
    // The menu, and then what went wrong.
    tap(&desk, ESCAPE);
    rest(&desk);
    tap(&desk, ESCAPE);
    asks(&greetd, 1);
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(started(&greetd), serde_json::json!(["'/usr/bin/dwerg-session'"]));
}

#[test]
fn the_corner_has_what_is_needed_before_a_login() {
    let corner = |desk: &Desk| rest_of(desk, (1520, 0, 400, 400));
    let press = |desk: &Desk, x| {
        point(desk, x, 30.);
        button(desk, true);
        button(desk, false);
    };
    let (bus, logind) = (Bus::start(), Logind::default());
    let _logind = async_io::block_on(logind.on(&bus.address));
    let environment = [format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address)];
    let (dir, greetd, desk) = shipped_after(Some((ines("dwerg"), true)), &environment, &["dwerg"], &PEOPLE);
    desk.until("logind has said what can be done", |_| has_prompt(&desk.capture(1).part((1872, 4, 36, 40))));
    golden!("greeter", "corner", corner(&desk));
    point(&desk, 1846., 30.);
    desk.until("its name is there", |_| has_prompt(&desk.capture(1).part((1780, 50, 130, 30))));
    golden!("greeter", "tip", corner(&desk));
    press(&desk, 1846.);
    golden!("greeter", "access", corner(&desk));
    // The menu stays, and what it does is seen at once.
    tap(&desk, ENTER);
    tap(&desk, DOWN);
    tap(&desk, ENTER);
    golden!("greeter", "access-on", corner(&desk));
    tap(&desk, ESCAPE);
    assert!(names(&greetd).is_empty(), "none of it is for the prompt");
    let access = Access { large_text: true, high_contrast: true, reduced_motion: false };
    let known = || dwerg_curtain::known(&dir.path().join("curtain")).unwrap().access;
    desk.until("the last of it is remembered", |_| known() == access);
    // The first letter goes to the prompt.
    write(&desk, "a");
    asks(&greetd, 1);
    golden!("greeter", "large", rest(&desk));

    press(&desk, 1884.);
    golden!("greeter", "power", corner(&desk));
    tap(&desk, DOWN);
    tap(&desk, ENTER);
    golden!("greeter", "power-off", rest(&desk));
    // It asks with the way back in use.
    tap(&desk, ENTER);
    rest(&desk);
    assert_eq!(logind.heard(), [""; 0]);
    logind.is_held.store(true, Ordering::Relaxed);
    tap(&desk, F6);
    tap(&desk, TAB);
    tap(&desk, ENTER);
    tap(&desk, ENTER);
    rest(&desk);
    tap(&desk, TAB);
    tap(&desk, ENTER);
    desk.until("logind is asked", |_| logind.heard() == ["restart false"]);
    golden!("greeter", "restart-refused", rest(&desk));
    // What was written before is still there.
    tap(&desk, ESCAPE);
    golden!("greeter", "large", rest(&desk));
    assert_eq!(names(&greetd), ["ines"]);
}

#[test]
fn a_name_is_written_with_the_layout_that_was_chosen() {
    let (_dir, greetd, desk) = shipped(&["dwerg"], &[]);
    let one = rest_of(&desk, (1520, 0, 400, 50));
    desk.control(&Command::Settings { toml: "[keyboard]\nrepeat = false\nlayouts = [\"us\", \"fr\"]".into() });
    desk.until("the first of two is in the corner", |_| desk.capture(1).part((1520, 0, 400, 50)) != one);
    point(&desk, 1846., 30.);
    button(&desk, true);
    button(&desk, false);
    golden!("greeter", "layouts", rest_of(&desk, (1520, 0, 400, 400)));
    tap(&desk, DOWN);
    tap(&desk, ENTER);
    golden!("greeter", "french", rest_of(&desk, (1520, 0, 400, 400)));
    // The key of a Q has an A on a French keyboard.
    write(&desk, "q");
    tap(&desk, ENTER);
    asks(&greetd, 1);
    assert_eq!(names(&greetd), ["a"]);
}

#[test]
fn what_the_system_says_is_read_in_full_where_it_is_too_long_for_a_note() {
    let (_dir, greetd, mut desk) = shipped(&["dwerg"], &PEOPLE[1..2]);
    let enter = |text| {
        write(&desk, text);
        tap(&desk, ENTER);
        rest(&desk)
    };
    tap(&desk, ENTER);
    golden!("greeter", "locked", enter("locked"));
    golden!("greeter", "message", enter("news"));
    // The first button after the arrow.
    [TAB, TAB, ENTER].into_iter().for_each(|key| tap(&desk, key));
    golden!("greeter", "message-read", rest(&desk));
    // Nothing that is written goes to the prompt behind it.
    write(&desk, "a");
    tap(&desk, ENTER);
    let message = rest(&desk);
    golden!("greeter", "message", message);

    let long = enter("long");
    golden!("greeter", "message-long", long);
    let tries = names(&greetd).len();
    let hold = |x, y| {
        point(&desk, x, y);
        button(&desk, true);
    };
    hold(900., 721.);
    button(&desk, false);
    let top = rest(&desk);
    golden!("greeter", "message-top", top);
    assert_eq!(names(&greetd).len(), tries, "a press on the button begins no other try");
    hold(1213., 430.);
    point(&desk, 1213., 1000.);
    button(&desk, false);
    point(&desk, 960., 700.);
    desk.until("the text goes with the thumb", |_| below(&desk) != top);
    let dragged = rest(&desk);
    golden!("greeter", "message-end", dragged);
    tap(&desk, HOME);
    golden!("greeter", "message-top", rest(&desk));
    tap(&desk, END);
    golden!("greeter", "message-end", rest(&desk));
    tap(&desk, ESCAPE);
    assert!(rest(&desk) == long);

    golden!("greeter", "question", enter("code"));
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
}

#[test]
fn a_long_list_goes_with_its_thumb() {
    let people: Vec<_> = (1..=12).map(|id| format!("p{id}:x:{}:1::/home/p{id}:/bin/sh", 1000 + id)).collect();
    let people: Vec<_> = people.iter().map(String::as_str).collect();
    let (_dir, greetd, desk) = shipped(&["dwerg"], &people);
    tap(&desk, ENTER);
    golden!("greeter", "many", rest(&desk));
    point(&desk, 1152., 420.);
    button(&desk, true);
    point(&desk, 1152., 1000.);
    button(&desk, false);
    golden!("greeter", "many-end", rest(&desk));
    assert!(names(&greetd).is_empty(), "nobody is chosen by it");
}

#[test]
fn what_is_pressed_and_written_while_things_move_counts_at_once() {
    let (_dir, greetd, mut desk) = shipped(&["dwerg"], &PEOPLE);
    [ENTER, DOWN, DOWN, DOWN, ENTER].into_iter().for_each(|key| tap(&desk, key));
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(names(&greetd), ["leo"]);
    assert_eq!(greetd.asked("post_auth_message_response")[0]["response"], "right");
}

const PAPERS: [[u8; 3]; 2] = [[0x10, 0x60, 0x30], [0x60, 0x20, 0x10]];

/// A curtain in this folder that has the look of these two, each with a wallpaper and a picture in one colour.
fn curtain_of(folder: &Path, users: [u32; 2]) -> String {
    remembers(folder, "socket");
    let (socket, me) = (folder.join("socket"), rustix::process::getuid().as_raw());
    for (user, colour) in users.into_iter().zip(PAPERS) {
        let pixels = |width: u32, height: u32, colour: [u8; 3]| colour.repeat((width * height) as usize);
        let look = Look {
            mark: 1,
            region: "es_ES.UTF-8".into(),
            is_24_hours: Some(false),
            font: None,
            displays: String::new(),
            has_face: true,
            papers: vec![dwerg_curtain::Paper { size: (1920, 1080), at: None }],
        };
        let face = colour.map(|part| part + 0x50);
        dwerg_curtain::looks(&socket, &look, vec![pixels(FACE, FACE, face), pixels(1920, 1080, colour)]).unwrap();
        // Only this test's own user can leave one.
        fs::rename(folder.join(me.to_string()), folder.join(user.to_string())).unwrap();
    }
    format!("DWERG_CURTAIN={}", socket.display())
}

#[test]
fn everybody_has_their_own_wallpaper_and_picture() {
    let folder = tempfile::tempdir().unwrap();
    let environment = [curtain_of(folder.path(), [1001, 1002])];
    let (_dir, greetd, desk) = shipped_after(None, &environment, &["dwerg"], &PEOPLE);
    let has = |colour: Option<usize>| {
        // It is darker behind the prompt.
        let seen = colour.map_or([0.; 3], |at| PAPERS[at].map(|part| f64::from(part) * 0.65));
        [1, 2].iter().all(|output| {
            let now = desk.capture(*output).at(20, 700);
            seen.iter().zip(now).all(|(seen, now)| (seen - f64::from(now)).abs() < 1.)
        })
    };
    assert!(has(None), "nobody is chosen yet");
    // The first of the list, once the keyboard rests there.
    tap(&desk, ENTER);
    desk.until("the first one's is there", |_| has(Some(0)));
    tap(&desk, DOWN);
    desk.until("the second one's is there", |_| has(Some(1)));
    golden!("greeter", "looks", rest(&desk));
    tap(&desk, DOWN);
    desk.until("the third one has the usual one", |_| has(None));
    write(&desk, "a");
    tap(&desk, ENTER);
    asks(&greetd, 1);
    desk.until("it is that of whoever logs in", |_| has(Some(0)));
    golden!("greeter", "look", rest(&desk));
}

/// Turned as in the last session, or whoever has a display on its side would read the login screen on its side.
#[test]
fn the_displays_are_as_whoever_logged_in_last_has_them() {
    let folder = tempfile::tempdir().unwrap();
    remembers(folder.path(), "socket");
    let socket = folder.path().join("socket");
    let me = rustix::process::getuid().as_raw();
    let login = Login { name: "leo".into(), id: Some(me), desktop: "dwerg".into() };
    dwerg_curtain::tell(&socket, &dwerg_curtain::Order::Opens(login)).unwrap();
    // Nothing but the displays is taken from it.
    let displays = "motion.reduced = true\n[[display]]\nmodel = \"Headless 1\"\nscale = 1.5\ntransform = \"90\"\n";
    let look = Look { displays: displays.into(), ..Look::default() };
    dwerg_curtain::looks(&socket, &look, Vec::new()).unwrap();
    let desk = Desk::greeter(&["1920x1080", "1280x720"], ClockKind::Real, vec!["sleep".into(), "600".into()], &socket);
    let report = desk.report();
    let has = |output: u32| {
        let picture = desk.capture(output);
        (picture.width, picture.height, report.outputs.iter().find(|it| it.number == output).unwrap().scale)
    };
    assert_eq!([1, 2].map(has), [(1080, 1920, 1.5), (1280, 720, 1.)]);
}

/// The side of the session.
#[test]
fn a_session_leaves_what_the_login_screen_shows_of_its_user() {
    let folder = tempfile::tempdir().unwrap();
    remembers(folder.path(), "socket");
    let (socket, me) = (folder.path().join("socket"), rustix::process::getuid().as_raw());
    let settings = "appearance.wallpaper = \"#336699\"\nclock.format = \"24h\"\nfonts.scale = 1.5\n";
    let displays = "[[display]]\nconnector = \"HEADLESS-2\"\nscale = 1.25\n";
    let settings = &format!("{settings}{displays}");
    let desk = Desk::with_curtain(&["640x480", "800x600", "640x480"], ClockKind::Virtual, settings, &socket);
    let look = |part| dwerg_curtain::look(&socket, me, part).ok();
    desk.advance(ms(1000));
    assert!(look(None).is_none(), "nothing rests yet");
    desk.advance(ms(6000));
    desk.until("it is there", |_| look(None).is_some());
    let (first, pixels) = look(Some(Part::Paper(1))).unwrap();
    let sizes: Vec<_> = first.papers.iter().map(|paper| paper.size).collect();
    assert_eq!((sizes.as_slice(), first.is_24_hours), (&[(640, 480), (800, 600)][..], Some(true)));
    let font = first.font.unwrap();
    assert_eq!((font.0.as_str(), font.1), ("Adwaita Sans", 1_500_000));
    assert_eq!(first.displays, displays);
    assert_eq!((pixels.len(), &pixels[..3]), (800 * 600 * 3, &[0x33, 0x66, 0x99][..]));
    desk.control(&Command::Settings { toml: format!("privacy.show-at-login = false\n{settings}") });
    desk.advance(ms(6000));
    desk.until("nothing of it is left", |_| look(None).is_some_and(|(look, _)| look.papers.is_empty()));
}

/// It is started again after a crash, and the user says nothing more meanwhile.
#[test]
fn a_curtain_that_comes_back_hears_what_was_taken_back() {
    let folder = tempfile::tempdir().unwrap();
    let (socket, me) = (folder.path().join("socket"), rustix::process::getuid().as_raw());
    let desk = Desk::with_curtain(&["640x480"], ClockKind::Real, "privacy.show-at-login = false\n", &socket);
    // Time for the first try, which finds none.
    std::thread::sleep(ms(500));
    remembers(folder.path(), "socket");
    desk.until("it hears of it", |_| dwerg_curtain::look(&socket, me, None).is_ok());
}

/// With no display there is no last frame to wait for. Only the withdrawal can keep the session alive.
#[test]
fn logout_waits_for_the_curtain_to_forget_a_wallpaper_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let (socket, me) = (folder.path().join("socket"), rustix::process::getuid().as_raw());
    remembers(folder.path(), "socket");
    let papers = vec![dwerg_curtain::Paper { size: (1, 1), at: None }];
    dwerg_curtain::looks(&socket, &Look { mark: 1, papers, ..Look::default() }, vec![vec![0; 3]]).unwrap();
    let mut desk = Desk::with_curtain(&[], ClockKind::Real, "privacy.show-at-login = true\n", &socket);
    fs::remove_file(&socket).unwrap();
    desk.control(&Command::Settings { toml: "privacy.show-at-login = false\n".into() });
    desk.control(&Command::Terminate);
    // The unit waits a second before it starts a replacement.
    std::thread::sleep(ms(1150));
    remembers(folder.path(), "socket");
    assert!(desk.ends());
    let left = dwerg_curtain::look(&socket, me, None).unwrap().0;
    assert!(left.papers.is_empty(), "the curtain kept the user's wallpaper");
}

#[test]
fn logout_finds_a_curtain_that_returned_before_the_first_update() {
    for before_change in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let (socket, me) = (folder.path().join("socket"), rustix::process::getuid().as_raw());
        let mut desk = Desk::with_curtain(&[], ClockKind::Virtual, "privacy.show-at-login = true\n", &socket);
        let returns = || {
            remembers(folder.path(), "socket");
            let papers = vec![dwerg_curtain::Paper { size: (1, 1), at: None }];
            dwerg_curtain::looks(&socket, &Look { mark: 1, papers, ..Look::default() }, vec![vec![0; 3]]).unwrap();
        };
        // Neither the scheduled update nor the logout deadline can run with the clock stopped.
        if before_change {
            returns();
        }
        desk.control(&Command::Settings { toml: "privacy.show-at-login = false\n".into() });
        if !before_change {
            returns();
        }
        desk.control(&Command::Terminate);
        assert!(desk.ends());
        let left = dwerg_curtain::look(&socket, me, None).unwrap().0;
        assert!(left.papers.is_empty(), "the returning curtain kept the user's wallpaper");
    }
}

#[test]
fn logout_has_a_deadline_for_a_missing_curtain_and_skips_the_wait_for_gdm() {
    for had_curtain in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("socket");
        if had_curtain {
            remembers(folder.path(), "socket");
        }
        let mut desk = Desk::with_curtain(&[], ClockKind::Virtual, "privacy.show-at-login = true\n", &socket);
        if had_curtain {
            fs::remove_file(&socket).unwrap();
        }
        desk.control(&Command::Settings { toml: "privacy.show-at-login = false\n".into() });
        desk.control(&Command::Terminate);
        if had_curtain {
            assert!(desk.ends_within(ms(2500)));
        } else {
            // GDM: even with the clock stopped.
            assert!(desk.ends());
        }
    }
}

/// Who keeps their wallpaper to themselves does not leave it on the displays either, also where the usual one is broken.
#[test]
fn the_last_picture_has_the_usual_wallpaper_where_the_login_screen_may_not_show_the_users() {
    let folder = tempfile::tempdir().unwrap();
    remembers(folder.path(), "socket");
    for (shown, is_broken) in [(true, false), (false, false), (false, true)] {
        let settings = format!("appearance.wallpaper = \"#0000c8\"\nprivacy.show-at-login = {shown}\n");
        let desk = Desk::with_curtain(&["640x480"], ClockKind::Real, &settings, &folder.path().join("socket"));
        desk.control(&Command::LockProgram(vec!["cat".into()]));
        if is_broken {
            let usual = desk.dir().join("backgrounds");
            fs::create_dir_all(&usual).unwrap();
            ["loom-light.webp", "loom-dark.webp"].iter().for_each(|name| fs::write(usual.join(name), "none").unwrap());
        }
        // It is darker in the last picture.
        let is_own = || {
            let [red, green, blue, _] = desk.capture(1).at(320, 470);
            blue > 100 && red.max(green) < 10
        };
        desk.until("the user's own is there", |_| is_own());
        let _bar = log_out(&desk);
        desk.until("the session is held", |report| report.holding_session);
        desk.until("the last picture may be seen", |_| is_own() == shown);
        desk.control(&Command::EndRefused);
        desk.until("the session goes on with its own", |_| is_own());
    }
}

/// A machine where Inés has a session, in this state.
fn with_ines(is_locked: bool) -> (Bus, sessions::Logind, zbus::Connection) {
    let (bus, logind) = (Bus::start(), sessions::Logind::default());
    let machine = async_io::block_on(async {
        let machine = logind.on(&bus.address).await;
        logind.opens(&machine, sessions::One { is_locked, ..sessions::One::desktop("4", 1002, "ines") }).await;
        machine
    });
    (bus, logind, machine)
}

fn choose(desk: &Desk, letter: &str) {
    write(desk, letter);
    tap(desk, ENTER);
}

/// Its lock asks who it is, or this one does where it has none. Neither starts a second one.
#[test]
fn whoever_has_a_session_open_gets_back_to_it() {
    let (bus, logind, _machine) = with_ines(true);
    let environment = [format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address)];
    let (_dir, greetd, mut desk) = shipped_after(Some((ines("dwerg"), true)), &environment, &["dwerg"], &PEOPLE);
    let returns = || desk.until("the session comes", |_| logind.take() == ["activate 4"]);
    tap(&desk, ENTER);
    rest(&desk);
    choose(&desk, "i");
    returns();
    assert!(names(&greetd).is_empty(), "a password was asked for twice");
    rest(&desk);

    logind.change("4", |one| one.is_locked = false);
    tap(&desk, ENTER);
    rest(&desk);
    choose(&desk, "i");
    asks(&greetd, 1);
    write(&desk, "wrong");
    tap(&desk, ENTER);
    rest(&desk);
    assert!(logind.take().is_empty(), "it is open to anybody");
    write(&desk, "a");
    asks(&greetd, 2);
    tap(&desk, BACKSPACE);
    write(&desk, "right");
    tap(&desk, ENTER);
    returns();
    assert!(greetd.asked("start_session").is_empty(), "there are two");
    assert_eq!(greetd.asked("cancel_session").len(), 3, "greetd still waits for a session");
    rest(&desk);
    assert!(desk.is_alive() && desk.report().locked.0);

    tap(&desk, ENTER);
    rest(&desk);
    choose(&desk, "l");
    asks(&greetd, 3);
    write(&desk, "right");
    tap(&desk, ENTER);
    assert!(desk.ends());
    assert_eq!(started(&greetd), serde_json::json!(["'/usr/bin/dwerg-session'"]));
}

/// A key begins another try once the first one is over.
fn tries_again(desk: &Desk, greetd: &Greetd) {
    let begin = Instant::now();
    // One that is written before the password was asked for takes back the Enter.
    while greetd.asked("post_auth_message_response").is_empty() {
        assert!(begin.elapsed() < Duration::from_secs(60), "the password is not sent");
        std::thread::sleep(ms(5));
    }
    while greetd.asked("create_session").len() < 2 {
        assert!(greetd.asked("start_session").is_empty(), "there are two");
        assert!(begin.elapsed() < Duration::from_secs(60), "it waits for logind for ever");
        tap(desk, A);
        std::thread::sleep(ms(100));
    }
}

/// logind says that Inés has a session, and is not there any more for what comes after that.
#[test]
fn whoever_logs_in_while_logind_goes_gets_no_second_session() {
    let (bus, logind, _machine) = with_ines(false);
    let environment = [format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address)];
    let (_dir, greetd, mut desk) = shipped_after(Some((ines("dwerg"), true)), &environment, &["dwerg"], &PEOPLE);
    tap(&desk, ENTER);
    rest(&desk);
    greetd.is_late_once(ms(1000));
    choose(&desk, "i");
    asks(&greetd, 1);
    logind.goes_after_the_list();
    write(&desk, "right");
    tap(&desk, ENTER);
    tries_again(&desk, &greetd);
    assert!(greetd.asked("start_session").is_empty(), "there are two");
    assert!(desk.is_alive() && desk.report().locked.0);
}

/// Whoever is let in while logind is slow has their session still, and does not get a second one that would be refused.
#[test]
fn whoever_logs_in_while_logind_is_silent_gets_no_second_session() {
    for answers in [true, false] {
        let (bus, logind, _machine) = with_ines(false);
        let environment = [format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address)];
        let (_dir, greetd, mut desk) = shipped_after(Some((ines("dwerg"), true)), &environment, &["dwerg"], &PEOPLE);
        tap(&desk, ENTER);
        rest(&desk);
        choose(&desk, "i");
        asks(&greetd, 1);
        logind.keeps_silent(if answers { 2 } else { usize::MAX });
        write(&desk, "right");
        tap(&desk, ENTER);
        if answers {
            desk.until("the session comes", |_| logind.take() == ["activate 4"]);
        } else {
            tries_again(&desk, &greetd);
            assert!(logind.take().is_empty());
        }
        assert!(greetd.asked("start_session").is_empty(), "there are two");
        assert!(desk.is_alive() && desk.report().locked.0);
    }
}

/// The one that comes for a second user shows at once who there is, and ends also when the first one goes back.
#[test]
fn a_login_screen_beside_a_session_ends_with_either_of_them() {
    for is_new in [false, true] {
        let (bus, logind, _machine) = with_ines(true);
        let environment = [format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address), "XDG_VTNR=3".into()];
        let (_dir, greetd, mut desk) = shipped_after(None, &environment, &["dwerg"], &PEOPLE[2..4]);
        // Without a key.
        rest(&desk);
        assert!(names(&greetd).is_empty());
        if is_new {
            tap(&desk, HOME);
            tap(&desk, ENTER);
            asks(&greetd, 1);
            write(&desk, "right");
            tap(&desk, ENTER);
        } else {
            choose(&desk, "i");
        }
        assert!(desk.ends());
        assert_eq!(logind.take().is_empty(), is_new);
        let started = greetd.asked("start_session");
        assert_eq!(started.len(), usize::from(is_new));
        for session in started {
            assert!(!session["env"].to_string().contains("XDG_VTNR"), "greetd has found a terminal: {session}");
        }
    }
}
