//! The apps that people use, each in a compositor of its own: it opens, takes what is typed, has it dragged over and copied,
//! takes what another program copied, opens its menu, asks to be moved by its title bar and closes. `just apps` has them all, and
//! `artifacts/apps` gets a picture of each. No app has an account here, or a way out to the network.
//!
//! Those that only know X11 are in `x11`.

#![allow(clippy::unwrap_used, clippy::print_stderr, reason = "a test ends at the first thing that is wrong")]

mod background;
mod compose;
mod emoji;
mod look;
mod qt;
mod share;
mod tabs;
mod x11;

use std::{
    fs::File,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::{ClockKind, control};
use dwerg_test::{Client, Desk, DeskOptions, Image, Touch, golden, root};

const LEFT: u32 = 272;
const RIGHT: u32 = 273;
const MIDDLE: u32 = 274;
const ESCAPE: u32 = 1;
const CONTROL: u32 = 29;
const SHIFT: u32 = 42;
const C: u32 = 46;
const V: u32 = 47;
const SUPER: u32 = 125;

const TYPED: &str = "dwerg types 123";
const FOREIGN: &str = "from elsewhere";

struct App {
    name: &'static str,
    /// The program and its arguments, with `HOME` for a directory of its own and `APPS` for the one of this file.
    command: &'static [&'static str],
    /// Where its text begins, from the corner of its window.
    text: (f64, f64),
    /// A place on its title bar with nothing to press, or none for an app that leaves the bar to the desktop.
    bar: Option<(f64, f64)>,
    /// Whether a finger moves it by that bar as well.
    finger: bool,
    /// Copy and paste are with the shift key as well, and what is pasted is put behind what is there: a terminal.
    terminal: bool,
}

/// An app that runs, and ends with this value.
struct Running {
    child: Child,
    home: tempfile::TempDir,
}

impl Drop for Running {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Without what `WAYLAND_DEBUG` adds.
            let said = std::fs::read_to_string(self.home.path().join("log")).unwrap_or_default();
            let said: Vec<_> = said.lines().filter(|line| !line.starts_with('[')).collect();
            eprintln!("--- the app's messages\n{}\n---", said.join("\n"));
        }
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

impl Running {
    fn ended(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().unwrap()
    }
}

/// Waits for something that another process does in its own time.
fn until<T>(what: &str, mut so: impl FnMut() -> Option<T>) -> T {
    let begin = Instant::now();
    loop {
        if let Some(it) = so() {
            return it;
        }
        assert!(begin.elapsed() < Duration::from_secs(40), "never so: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pause(milliseconds: u64) {
    std::thread::sleep(Duration::from_millis(milliseconds));
}

fn key(desk: &Desk, codes: &[u32]) {
    let press = |code: &u32, pressed| desk.control(&control::Command::Key { code: *code, pressed });
    codes.iter().for_each(|code| drop(press(code, true)));
    codes.iter().rev().for_each(|code| drop(press(code, false)));
    pause(10);
}

fn write(desk: &Desk, text: &str) {
    for letter in text.chars() {
        let rows = [(2, "1234567890"), (16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm"), (57, " ")];
        let code = rows.iter().find_map(|(first, row)| Some(first + row.find(letter)? as u32));
        key(desk, &[code.unwrap()]);
    }
}

fn point(desk: &Desk, (x, y): (f64, f64)) {
    desk.control(&control::Command::Pointer { x, y });
    pause(10);
}

fn button(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&control::Command::Button { code, pressed });
    pause(30);
}

fn drag(desk: &Desk, from: (f64, f64), to: (f64, f64)) {
    point(desk, from);
    button(desk, LEFT, true);
    for step in 1..=30 {
        let part = f64::from(step) / 30.;
        point(desk, (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part));
    }
    pause(100);
    button(desk, LEFT, false);
}

/// The picture once nothing moves any more. A caret that blinks is given up on.
fn still(desk: &Desk) -> Image {
    let mut last = desk.capture(1);
    for _ in 0..10 {
        pause(200);
        let next = desk.capture(1);
        if next == last {
            break;
        }
        last = next;
    }
    last
}

/// The picture once this is on it, and more of it is different from the one before than a caret.
fn changed(desk: &Desk, before: &Image, what: &str) -> Image {
    until(what, || {
        let now = still(desk);
        let different = before.pixels.chunks(4).zip(now.pixels.chunks(4)).filter(|(a, b)| a != b).count();
        (different > 500).then_some(now)
    })
}

fn keep(image: &Image, name: &str) {
    golden::write(&root().join(format!("artifacts/apps/{name}.png")), image).unwrap();
}

fn of(desk: &Desk, program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("XDG_RUNTIME_DIR", desk.dir()).env("WAYLAND_DISPLAY", desk.socket());
    command
}

fn pasted(desk: &Desk) -> String {
    let said = of(desk, "wl-paste").args(["--no-newline", "--type", "text"]).output().unwrap();
    String::from_utf8(said.stdout).unwrap()
}

/// The most of something in a second, by the times in what `WAYLAND_DEBUG` writes.
fn busiest(log: &Path, weight: impl Fn(&str) -> usize) -> usize {
    let log = String::from_utf8_lossy(&std::fs::read(log).unwrap()).into_owned();
    let of_line = |line: &str| {
        // The time of day, or milliseconds from a libwayland before 1.24.
        let time = line.strip_prefix('[')?.split_once(']')?.0.trim();
        let parts: Vec<f64> = time.split(':').map(|part| part.parse().ok()).collect::<Option<_>>()?;
        let time =
            if parts.len() == 1 { parts[0] } else { parts.iter().fold(0., |sum, part| sum * 60. + part) * 1000. };
        Some((time, weight(line))).filter(|(_, weight)| *weight > 0)
    };
    let all: Vec<_> = log.lines().filter_map(of_line).collect();
    let from = |begin: f64| all.iter().filter(|(time, _)| (begin..begin + 1000.).contains(time)).map(|(_, w)| w).sum();
    all.iter().map(|(time, _)| from(*time)).max().unwrap_or(0)
}

/// How long the app took for each new size while the border of its half of the screen was pulled to and fro for five seconds.
/// In order of length.
fn answers(desk: &Desk, window: u32, at: (f64, f64)) -> Vec<Duration> {
    let hold = |pressed| desk.control(&control::Command::Key { code: SUPER, pressed });
    hold(true);
    drag(desk, at, (5., 400.));
    let half = || desk.report().places.iter().find(|(id, _)| *id == window).unwrap().1 == [0., 0., 640., 800.];
    until("it has the left half", || half().then_some(()));
    let bare = desk.capture(1).at(1200, 700);
    until("it has drawn that", || (desk.capture(1).at(600, 400) != bare).then_some(()));
    still(desk);
    point(desk, (600., 400.));
    button(desk, MIDDLE, true);
    for step in 0..500 {
        let part = (f64::from(step) * std::f64::consts::TAU / 125.).sin();
        point(desk, (850. + 300. * part, 400.));
    }
    button(desk, MIDDLE, false);
    hold(false);
    still(desk);
    let mut all: Vec<_> = desk.report().answers.iter().map(|(_, took)| Duration::from_nanos(*took)).collect();
    all.sort();
    all
}

fn check(app: &App) {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let (apps, log) = (root().join("tests/apps"), home.path().join("log"));
    let word =
        |word: &&str| word.replace("HOME", home.path().to_str().unwrap()).replace("APPS", apps.to_str().unwrap());
    let words: Vec<_> = app.command.iter().map(word).collect();
    let output = File::create(&log).unwrap();
    let mut command = of(&desk, "dbus-run-session");
    command.arg("--").args(words).env("HOME", home.path()).env("WAYLAND_DEBUG", "1").env("NO_AT_BRIDGE", "1");
    command.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
    let mut app_runs = Running { child: command.spawn().unwrap(), home };

    let window = until("its window is ready", || {
        assert!(app_runs.ended().is_none(), "it ended");
        let windows = desk.report().windows;
        windows.into_iter().find(|(_, _, title)| title.contains("ready")).map(|(id, app_id, _)| (id, app_id))
    });
    let (window, app_id) = window;
    let place = || desk.report().places.iter().find(|(id, _)| *id == window).unwrap().1;
    still(&desk);
    let [left, top, ..] = place();
    let text = (left + app.text.0, top + app.text.1);

    point(&desk, text);
    button(&desk, LEFT, true);
    button(&desk, LEFT, false);
    pause(100);
    write(&desk, TYPED);
    pause(600);
    let end = (text.0 + 350., text.1);
    let shift = if app.terminal { &[SHIFT][..] } else { &[] };
    let with = |code: u32| [&[CONTROL], shift, &[code]].concat();
    drag(&desk, text, end);
    keep(&still(&desk), app.name);
    key(&desk, &with(C));
    let mut last = String::new();
    // The clipboard's programs open a window for a moment, which has the keyboard then.
    let alone = || {
        until("the keyboard is the app's again", || (desk.report().windows.last()?.0 == window).then_some(()));
    };
    let mut comes = |what: &str, expected: &str| {
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(10) {
            last = pasted(&desk);
            alone();
            if last.trim_end() == expected {
                return;
            }
            pause(100);
        }
        panic!("{what}: {last:?} was copied, not {expected:?}");
    };
    comes("typed", TYPED);

    // What another program copied takes the place of what is chosen.
    assert!(of(&desk, "wl-copy").arg(FOREIGN).status().unwrap().success());
    alone();
    let before = still(&desk);
    key(&desk, &with(V));
    changed(&desk, &before, "it pastes");
    write(&desk, " 4");
    pause(600);
    drag(&desk, text, end);
    pause(200);
    key(&desk, &with(C));
    let all = if app.terminal { format!("{TYPED}{FOREIGN} 4") } else { format!("{FOREIGN} 4") };
    comes("pasted", &all);

    let before = still(&desk);
    point(&desk, (text.0, text.1 + 60.));
    button(&desk, RIGHT, true);
    button(&desk, RIGHT, false);
    keep(&changed(&desk, &before, "it has a menu"), &format!("{}-menu", app.name));
    key(&desk, &[ESCAPE]);
    pause(300);

    if let Some((x, y)) = app.bar {
        let bar = (left + x, top + y);
        drag(&desk, bar, (bar.0 + 90., bar.1 + 60.));
        until("it asks to be moved by its title bar", || {
            let said = std::fs::read(&log).unwrap();
            let said = String::from_utf8_lossy(&said);
            said.lines().any(|line| line.contains("xdg_toplevel") && line.contains(".move(")).then_some(())
        });
        if app.finger {
            // It went with the pointer.
            let [left, top, ..] = place();
            let at = |by: f64| (left + x + by, top + y);
            desk.touch(Touch::Down { finger: 0, x: at(0.).0, y: at(0.).1 });
            for (x, y) in (1..=30).map(|step| at(f64::from(step) * 3.)) {
                desk.touch(Touch::Move { finger: 0, x, y });
                pause(10);
            }
            until("it asks to be moved with the finger that is on its title bar", || {
                let said = std::fs::read(&log).unwrap();
                let said = String::from_utf8_lossy(&said);
                let serial = said.lines().find_map(|line| line.split_once(".down(")?.1.split(',').next())?;
                let moves = |line: &str| line.contains(".move(") && line.ends_with(&format!(", {serial})"));
                said.lines().any(moves).then_some(())
            });
            desk.touch(Touch::Up { finger: 0 });
            pause(100);
        }
    }

    let [left, top, ..] = place();
    let sizes = answers(&desk, window, (left + app.text.0, top + app.text.1));
    assert!(sizes.len() > 10, "it answers sizes: {sizes:?}");

    let mut shell = desk.connect_as(Client::Shell);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    model.close_window(window);
    shell.sync();
    let status = until("it ends when its window is closed", || app_runs.ended());
    assert!(status.success(), "it ended with {status}");
    assert!(desk.report().windows.is_empty());

    let named = |line: &str| {
        let source = line.contains("wl_data_source") || line.contains("primary_selection_source");
        let name = line.split_once(".offer(\"").filter(|_| source).map(|(_, name)| name.trim_end_matches("\")"));
        name.map_or(0, |name| name.len() + 16)
    };
    let names = busiest(&log, named);
    eprintln!("{}: {app_id}, in a second at most {names} bytes of names copied", app.name);
    let of = |hundredth: usize| sizes[(sizes.len() - 1) * hundredth / 100].as_secs_f64() * 1000.;
    let [half, most, longest] = [50, 95, 100].map(of);
    eprintln!("{}: {} sizes, half in {half:.0} ms, 95% in {most:.0} ms, all in {longest:.0} ms", app.name, sizes.len());
}

#[test]
fn gtk3() {
    let command = &["python3", "APPS/gtk.py", "3.0"];
    check(&App { name: "gtk3", command, text: (22., 65.), bar: Some((300., 18.)), finger: false, terminal: false });
}

#[test]
fn gtk4() {
    let command = &["python3", "APPS/gtk.py", "4.0"];
    check(&App { name: "gtk4", command, text: (22., 65.), bar: Some((300., 18.)), finger: false, terminal: false });
}

#[test]
fn qt6() {
    let command = &["python3", "APPS/qt.py", "-platform", "wayland"];
    check(&App { name: "qt6", command, text: (6., 45.), bar: Some((300., 15.)), finger: false, terminal: false });
}

/// Without what it asks of whoever runs it for the first time, and without its sandbox, which a container has no room for.
#[test]
fn chromium() {
    let command = &[
        "chromium",
        "--ozone-platform=wayland",
        "--no-sandbox",
        "--test-type",
        "--no-first-run",
        "--password-store=basic",
        "--user-data-dir=HOME/profile",
        "--window-size=700,500",
        "file://APPS/page.html",
    ];
    check(&App {
        name: "chromium",
        command,
        text: (22., 118.),
        bar: Some((500., 18.)),
        finger: false,
        terminal: false,
    });
}

#[test]
fn electron() {
    let command = &["electron", "--ozone-platform=wayland", "--no-sandbox", "APPS/electron"];
    check(&App { name: "electron", command, text: (22., 60.), bar: None, finger: false, terminal: false });
}

#[test]
fn firefox() {
    let command = &[
        "sh",
        "-c",
        "mkdir HOME/profile && cp APPS/firefox.js HOME/profile/user.js && \
        exec firefox --no-remote --profile HOME/profile --width 700 --height 500 file://APPS/page.html",
    ];
    check(&App { name: "firefox", command, text: (22., 105.), bar: Some((500., 18.)), finger: false, terminal: false });
}

#[test]
fn ghostty() {
    let command = &[
        "ghostty",
        "--title=ready",
        "--gtk-single-instance=false",
        "--window-width=70",
        "--window-height=16",
        "--confirm-close-surface=false",
        "-e",
        "cat",
    ];
    check(&App { name: "ghostty", command, text: (5., 60.), bar: Some((300., 18.)), finger: false, terminal: true });
}

#[test]
fn nativedesktop() {
    let command = &["APPS/../../target/apps/debug/nativedesktop-app"];
    check(&App {
        name: "nativedesktop",
        command,
        text: (30., 90.),
        bar: Some((300., 18.)),
        finger: true,
        terminal: false,
    });
}

/// The program that copied takes a second to answer. What is typed meanwhile belongs behind what is pasted.
#[test]
fn nativedesktop_types_behind_a_paste_that_is_slow() {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let output = File::create(home.path().join("log")).unwrap();
    let mut command = of(&desk, "dbus-run-session");
    command.arg("--").arg(root().join("target/apps/debug/nativedesktop-app")).env("HOME", home.path());
    command.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
    // `wl-copy` has `cat` write what it was given on its standard input.
    let (slow, text) = (home.path().join("cat"), home.path().join("text"));
    std::fs::write(&slow, "#!/bin/sh\nsleep 1\nexec /usr/bin/cat \"$@\"\n").unwrap();
    std::fs::set_permissions(&slow, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(&text, FOREIGN).unwrap();
    let path = format!("{}:/usr/bin", home.path().display());
    let _app = Running { child: command.spawn().unwrap(), home };
    until("its window is ready", || {
        desk.report().windows.iter().any(|window| window.2.contains("ready")).then_some(())
    });
    still(&desk);
    let [left, top, ..] = desk.report().places[0].1;
    point(&desk, (left + 30., top + 90.));
    button(&desk, LEFT, true);
    button(&desk, LEFT, false);
    pause(300);
    let mut copy = of(&desk, "wl-copy");
    copy.args(["--type", "text/plain;charset=utf-8"]).env("PATH", path).stdin(File::open(&text).unwrap());
    assert!(copy.status().unwrap().success());
    until("the app has the keyboard again", || (desk.report().windows.len() == 1).then_some(()));
    key(&desk, &[CONTROL, V]);
    write(&desk, " 4");
    pause(3000);
    key(&desk, &[CONTROL, 30]);
    pause(200);
    key(&desk, &[CONTROL, C]);
    pause(1000);
    assert_eq!(pasted(&desk), format!("{FOREIGN} 4"));
}
