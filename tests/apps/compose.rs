//! A real input method, fcitx5 with an engine for Japanese, that composes in real apps: `just apps compose`.

use super::*;

const BACKSPACE: u32 = 14;
const ENTER: u32 = 28;
const SPACE: u32 = 57;

/// Programs of one user, with a bus and a home that they share.
struct Session {
    desk: Desk,
    bus: Child,
    home: tempfile::TempDir,
}

impl Drop for Session {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for name in ["app.said", "app.log", "fcitx5.log"] {
                let said = std::fs::read(self.home.path().join(name)).unwrap_or_default();
                let said = String::from_utf8_lossy(&said);
                let of_typing =
                    |line: &&str| !line.starts_with('[') || line.contains("input") || line.contains("keyboard");
                let lines: Vec<_> = said.lines().filter(of_typing).collect();
                eprintln!("--- {name}\n{}", lines[lines.len().saturating_sub(40)..].join("\n"));
            }
        }
        self.bus.kill().ok();
        self.bus.wait().ok();
    }
}

impl Session {
    fn start() -> Self {
        let desk =
            Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
        let allowed = "privacy.allowed-programs = [\"/usr/bin/fcitx5\"]";
        desk.control(&control::Command::Settings { toml: allowed.into() });
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/fcitx5");
        std::fs::create_dir_all(&config).unwrap();
        let engines = "[Groups/0]\nName=Default\nDefault Layout=us\nDefaultIM=anthy\n\
            [Groups/0/Items/0]\nName=keyboard-us\n[Groups/0/Items/1]\nName=anthy\n[GroupOrder]\n0=Default\n";
        std::fs::write(config.join("profile"), engines).unwrap();
        std::fs::write(config.join("config"), "[Behavior]\nActiveByDefault=True\n").unwrap();
        let address = format!("--address=unix:path={}", home.path().join("bus").display());
        let mut bus = Command::new("dbus-daemon");
        let bus = bus.args(["--session", "--nofork", &address]).stderr(Stdio::null()).spawn().unwrap();
        until("the bus is there", || home.path().join("bus").exists().then_some(()));
        Self { desk, bus, home }
    }

    fn run(&self, words: &[&str], name: &str) -> Child {
        let file = |kind: &str| File::create(self.home.path().join(format!("{name}.{kind}"))).unwrap();
        let mut command = of(&self.desk, words[0]);
        command.args(&words[1..]).env("HOME", self.home.path()).env("NO_AT_BRIDGE", "1").env("LANG", "C.UTF-8");
        command.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", self.home.path().join("bus").display()));
        command.env("WAYLAND_DEBUG", "1").stdin(Stdio::null()).stdout(file("said")).stderr(file("log"));
        command.spawn().unwrap()
    }

    /// Waits until the input method has the keys, which it takes when a field is in use.
    fn takes_keys(&self) {
        let log = self.home.path().join("fcitx5.log");
        let grabs = || String::from_utf8_lossy(&std::fs::read(&log).unwrap()).contains("grab_keyboard").then_some(());
        until("the input method has the keys", grabs);
        pause(200);
    }

    fn method(&self) -> Method {
        Method(self.run(&["fcitx5"], "fcitx5"))
    }
}

/// The input method. It is killed, as a crash would end it.
struct Method(Child);

impl Drop for Method {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

impl Method {
    fn signal(&self, signal: &str) {
        assert!(Command::new("kill").args([signal, &self.0.id().to_string()]).status().unwrap().success());
    }
}

/// An app with a field that is in use.
struct Field<'a> {
    session: &'a Session,
    app: Method,
}

impl<'a> Field<'a> {
    fn open(session: &'a Session, words: &[&str]) -> Self {
        let (apps, home) = (root().join("tests/apps"), session.home.path().to_str().unwrap());
        let word = |word: &&str| word.replace("HOME", home).replace("APPS", apps.to_str().unwrap());
        let words: Vec<_> = words.iter().map(word).collect();
        let app = Method(session.run(&words.iter().map(String::as_str).collect::<Vec<_>>(), "app"));
        let desk = &session.desk;
        // Its field has the focus from the start. A click would end what is composed when the app gets to it late.
        until("its window is ready", || {
            desk.report().windows.iter().any(|(.., title)| title.contains("ready")).then_some(())
        });
        still(desk);
        Self { session, app }
    }

    /// The last thing it said of its text, or of what is being composed.
    fn says(&self, what: &str) -> String {
        let said = std::fs::read_to_string(self.session.home.path().join("app.said")).unwrap();
        let last = said.lines().rev().find_map(|line| line.strip_prefix(what));
        last.unwrap_or_default().trim_start().to_owned()
    }

    fn has(&self, text: &str, composes: &str) {
        let begin = Instant::now();
        loop {
            let now = (self.says("text"), self.says("composes"));
            if (now.0.as_str(), now.1.as_str()) == (text, composes) {
                return;
            }
            assert!(begin.elapsed() < Duration::from_secs(20), "it has {now:?} and not {:?}", (text, composes));
            pause(20);
        }
    }
}

/// Qt 6.12 `keeps` what was being composed when its window loses the keyboard, although it is told to leave the field.
fn composes(name: &str, words: &[&str], keeps: bool) {
    let session = Session::start();
    let desk = &session.desk;
    let mut method = session.method();
    let mut field = Field::open(&session, words);
    session.takes_keys();

    write(desk, "nihongo");
    field.has("", "にほんご");
    keep(&still(desk), &format!("compose-{name}"));
    key(desk, &[SPACE]);
    field.has("", "日本語");
    key(desk, &[ENTER]);
    field.has("日本語", "");

    // The one that is chosen after the first is what arrives.
    write(desk, "hashi");
    field.has("日本語", "はし");
    key(desk, &[SPACE]);
    let first = until("the first choice", || Some(field.says("composes")).filter(|now| now != "はし"));
    key(desk, &[SPACE]);
    let second = until("the second choice", || Some(field.says("composes")).filter(|now| *now != first));
    key(desk, &[ENTER]);
    let mut text = format!("日本語{second}");
    field.has(&text, "");

    // Its other keyboard hands every key on.
    key(desk, &[CONTROL, SPACE]);
    for _ in 0..5 {
        write(desk, TYPED);
        text += TYPED;
    }
    field.has(&text, "");
    key(desk, &[BACKSPACE]);
    text.pop();
    field.has(&text, "");
    key(desk, &[CONTROL, SPACE]);

    write(desk, "niho");
    field.has(&text, "にほ");
    desk.control(&control::Command::Lock(true));
    pause(300);
    let left = field.says("text");
    write(desk, "secret");
    pause(300);
    desk.control(&control::Command::Lock(false));
    pause(300);
    assert_eq!(field.says("text"), left);
    field.has(&left, if keeps { "にほ" } else { "" });
    assert!([text.clone(), format!("{text}にほ")].contains(&left), "{left}");
    write(desk, "ni");
    field.has(&left, "に");

    drop(method);
    field.has(&left, "");
    write(desk, TYPED);
    text = format!("{left}{TYPED}");
    field.has(&text, "");
    method = session.method();
    session.takes_keys();
    write(desk, "ho");
    field.has(&text, "ほ");
    assert!(field.app.0.try_wait().unwrap().is_none() && method.0.try_wait().unwrap().is_none());
}

#[test]
fn compose_gtk3() {
    composes("gtk3", &["python3", "APPS/gtk.py", "3.0", "text"], false);
}

#[test]
fn compose_gtk4() {
    composes("gtk4", &["python3", "APPS/gtk.py", "4.0", "text"], false);
}

#[test]
fn compose_qt6() {
    composes("qt6", &["python3", "APPS/qt.py", "-platform", "wayland"], true);
}

/// It is stopped as one that hangs, in the middle of a word, and goes on later.
#[test]
fn compose_hangs() {
    let session = Session::start();
    let desk = &session.desk;
    let method = session.method();
    let field = Field::open(&session, &["python3", "APPS/gtk.py", "4.0", "text"]);
    session.takes_keys();
    write(desk, "nihongo");
    field.has("", "にほんご");

    method.signal("-STOP");
    write(desk, TYPED);
    field.has(TYPED, "");
    write(desk, TYPED);
    let text = TYPED.repeat(2);
    field.has(&text, "");
    assert!(desk.log().contains("the input method does not answer"));

    method.signal("-CONT");
    // It works through what it has not read, and is quiet for a while.
    pause(2000);
    field.has(&text, "");
    write(desk, "ni");
    field.has(&text, "に");
}

/// It hears of no field and of no key.
#[test]
fn compose_password() {
    for version in ["3.0", "4.0"] {
        let session = Session::start();
        let _method = session.method();
        let log = || std::fs::read_to_string(session.home.path().join("fcitx5.log")).unwrap_or_default();
        until("the input method is there", || log().contains("get_input_method").then_some(()));
        let field = Field::open(&session, &["python3", "APPS/gtk.py", version, "password"]);
        pause(500);
        write(&session.desk, "nihongo 123");
        field.has("nihongo 123", "");
        let heard = log();
        assert!(!heard.contains(".activate(") && !heard.contains(".key("), "{version}");
    }
}

#[test]
fn compose_private_firefox() {
    let session = Session::start();
    let desk = &session.desk;
    let _method = session.method();
    let command = "mkdir HOME/profile && cp APPS/firefox.js HOME/profile/user.js && \
        exec firefox --no-remote --profile HOME/profile --width 700 --height 500 --private-window file://APPS/compose.html";
    let _field = Field::open(&session, &["sh", "-c", command]);
    session.takes_keys();
    let has = |text: &str| {
        until(text, || desk.report().windows.iter().any(|(.., title)| title.contains(text)).then_some(()));
    };
    write(desk, "nihongo");
    has("ready にほんご");
    key(desk, &[SPACE]);
    has("ready 日本語");
    key(desk, &[ENTER]);
    write(desk, "ni");
    has("ready 日本語に");
    keep(&still(desk), "compose-private-firefox");
}
