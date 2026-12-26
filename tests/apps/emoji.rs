//! The emoji picker over fields of real apps, which say themselves what is in them: `just apps emoji`.

use dwerg_test::program;

use super::*;

const BACKSPACE: u32 = 14;
const ENTER: u32 = 28;
const PERIOD: u32 = 52;
const P: u32 = 25;
const Z: u32 = 44;

const FIRE: &str = "🔥";
/// Two code points.
const HEART: &str = "❤\u{fe0f}";

/// Where an app says what is in its field.
enum Says {
    /// Behind `text` on its standard output, after each change.
    Text,
    /// Behind `ready` in the title of its window.
    Title,
    /// In this file, once a line is whole.
    Line(&'static str),
}

/// An app with a field that is in use, and Dwerg's own shell.
struct Writing {
    desk: Desk,
    app: Running,
    says: Says,
    /// Settings, state and fonts of the shell.
    _shell: tempfile::TempDir,
}

fn writing(command: &[&str], says: Says, click: Option<(f64, f64)>) -> Writing {
    let folder = tempfile::tempdir().unwrap();
    let settings = folder.path().join("settings.toml");
    std::fs::write(&settings, "appearance.style = \"dark\"").unwrap();
    std::os::unix::fs::symlink(root().join("tests/fonts"), folder.path().join("fonts")).unwrap();
    let mut shell = vec!["env".into(), "LANG=en_US.UTF-8".into()];
    shell.push(format!("XDG_DATA_HOME={}", folder.path().display()).into());
    shell.push(format!("XDG_STATE_HOME={}", folder.path().join("state").display()).into());
    shell.extend([program("examples/stage").into(), settings.into_os_string(), "Dec 24\u{2002}10:10".into()]);
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell });
    until("the picker is ready", || {
        desk.report().surfaces.iter().any(|s| s.name == "emoji" && s.picture.is_some()).then_some(())
    });

    let home = tempfile::tempdir().unwrap();
    let apps = root().join("tests/apps");
    let word =
        |word: &&str| word.replace("HOME", home.path().to_str().unwrap()).replace("APPS", apps.to_str().unwrap());
    let file = |name: &str| File::create(home.path().join(name)).unwrap();
    let mut run = of(&desk, "dbus-run-session");
    run.arg("--").args(command.iter().map(word)).env("HOME", home.path()).env("NO_AT_BRIDGE", "1");
    run.env("LANG", "C.UTF-8").env("DISPLAY", desk.report().x11.unwrap());
    run.stdin(Stdio::null()).stdout(file("said")).stderr(file("log"));
    let mut app = Running { child: run.spawn().unwrap(), home };
    let window = until("its window is ready", || {
        assert!(app.ended().is_none(), "it ended");
        desk.report().windows.into_iter().find(|(.., title)| title.contains("ready")).map(|(id, ..)| id)
    });
    still(&desk);
    if let Some((x, y)) = click {
        let [left, top, ..] = desk.report().places.iter().find(|(id, _)| *id == window).unwrap().1;
        point(&desk, (left + x, top + y));
        button(&desk, LEFT, true);
        button(&desk, LEFT, false);
        pause(300);
    }
    Writing { desk, app, says, _shell: folder }
}

impl Writing {
    fn text(&self) -> String {
        let read = |name: &str| std::fs::read_to_string(self.app.home.path().join(name)).unwrap_or_default();
        match self.says {
            Says::Text => {
                read("said").lines().rev().find_map(|line| line.strip_prefix("text ")).unwrap_or_default().into()
            }
            Says::Title => {
                let titles = self.desk.report().windows;
                let text = titles.iter().find_map(|(.., title)| title.strip_prefix("ready"));
                // The browser puts its own name behind it.
                let text = text.unwrap_or_default().trim_start();
                text.split(" - ").next().unwrap_or_default().into()
            }
            Says::Line(file) => read(file).lines().last().unwrap_or_default().into(),
        }
    }

    fn has(&self, text: &str) {
        let begin = Instant::now();
        while self.text() != text {
            assert!(begin.elapsed() < Duration::from_secs(20), "it has {:?} and not {text:?}", self.text());
            pause(20);
        }
        // Nothing comes after it.
        pause(300);
        assert_eq!(self.text(), text);
    }

    fn report(&self) -> dwerg_test::Report {
        self.desk.report()
    }

    fn is_open(&self) -> bool {
        self.report().surfaces.iter().any(|surface| surface.name == "emoji" && surface.open)
    }

    /// Opens the picker and types what to look for without a wait, as somebody who knows it does.
    fn look_for(&self, name: &str) {
        key(&self.desk, &[SUPER, PERIOD]);
        write(&self.desk, name);
        assert!(self.is_open());
        still(&self.desk);
    }

    /// The caret of the field, where the picker hangs.
    fn hangs_at_the_caret(&self) {
        let report = self.report();
        let [left, top, _, high] = report.caret.expect("the app says where its caret is");
        let place = report.surfaces.iter().find(|surface| surface.name == "emoji").unwrap().rect.unwrap();
        let expected = [left - 20., top + high + 8., 386., 386.];
        assert!(place.iter().zip(expected).all(|(is, should)| (is - should).abs() <= 1.), "{place:?}, {expected:?}");
    }

    fn closes(&self) {
        until("the picker is closed", || (!self.is_open()).then_some(()));
    }
}

/// An app that says where its caret is and takes text from an input method.
fn takes_text(name: &str, command: &[&str], says: Says, click: Option<(f64, f64)>) -> Writing {
    let it = writing(command, says, click);
    write(&it.desk, "ab");
    it.has("ab");
    // A browser says so with a frame, which comes after the title.
    until("the app says where its caret is", || it.report().caret);
    it.look_for("fire");
    it.hangs_at_the_caret();
    keep(&still(&it.desk), &format!("emoji-{name}"));
    it.has("ab");
    key(&it.desk, &[ENTER]);
    it.has(&format!("ab{FIRE}"));
    it.closes();

    // Several in a row, of which one is taken back.
    it.look_for("cora");
    key(&it.desk, &[CONTROL, P]);
    key(&it.desk, &[ENTER]);
    key(&it.desk, &[ENTER]);
    it.has(&format!("ab{FIRE}{HEART}{HEART}"));
    key(&it.desk, &[CONTROL, BACKSPACE]);
    key(&it.desk, &[BACKSPACE]);
    it.has(&format!("ab{FIRE}{HEART}"));
    key(&it.desk, &[BACKSPACE]);
    it.has(&format!("ab{FIRE}"));
    key(&it.desk, &[ESCAPE]);
    it.closes();
    write(&it.desk, "c");
    it.has(&format!("ab{FIRE}c"));
    it
}

#[test]
fn emoji_gtk4() {
    takes_text("gtk4", &["python3", "APPS/gtk.py", "4.0", "text"], Says::Text, None);
}

#[test]
fn emoji_chromium() {
    let command = &[
        "chromium",
        "--ozone-platform=wayland",
        "--no-sandbox",
        "--test-type",
        "--no-first-run",
        "--password-store=basic",
        "--user-data-dir=HOME/profile",
        "--window-size=700,500",
        "file://APPS/compose.html",
    ];
    takes_text("chromium", command, Says::Title, None);
}

#[test]
fn emoji_nativedesktop() {
    let command = &["APPS/../../target/apps/debug/nativedesktop-app"];
    let it = takes_text("nativedesktop", command, Says::Text, Some((30., 90.)));
    // What was typed before is another step than the emoji.
    let before = format!("ab{FIRE}c");
    it.look_for("fire");
    key(&it.desk, &[ENTER]);
    it.has(&format!("{before}{FIRE}"));
    it.closes();
    key(&it.desk, &[CONTROL, Z]);
    it.has(&before);
}

/// An app that only knows X11 hears keys, and the picker does not know where its caret is.
#[test]
fn emoji_gtk2() {
    let build = "cc -o HOME/gtk2 APPS/gtk2.c $(pkg-config --cflags --libs gtk+-2.0) && exec HOME/gtk2";
    let it = writing(&["sh", "-c", build], Says::Text, Some((200., 40.)));
    write(&it.desk, "ab");
    it.has("ab");
    for (name, text) in [("fire", format!("ab{FIRE}")), ("cora", format!("ab{FIRE}{HEART}"))] {
        it.look_for(name);
        key(&it.desk, &[ENTER]);
        it.has(&text);
        it.closes();
    }
    // With Ctrl still held, which the app must take for neither a shortcut nor for held afterwards.
    it.look_for("fire");
    key(&it.desk, &[CONTROL, ENTER]);
    it.has(&format!("ab{FIRE}{HEART}{FIRE}"));
    it.closes();
    write(&it.desk, "c");
    it.has(&format!("ab{FIRE}{HEART}{FIRE}c"));
}

#[test]
fn emoji_xterm() {
    let command = &["xterm", "-title", "ready", "-xrm", "*allowTitleOps: false", "-e", "sh -c 'cat > HOME/typed'"];
    let it = writing(command, Says::Line("typed"), Some((100., 100.)));
    write(&it.desk, "ab");
    for name in ["fire", "cora"] {
        it.look_for(name);
        key(&it.desk, &[ENTER]);
        it.closes();
    }
    key(&it.desk, &[ENTER]);
    it.has(&format!("ab{FIRE}{HEART}"));
}
