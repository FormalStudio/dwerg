//! The real shell on a compositor without a screen, at a time that stands still.

use std::{
    cell::RefCell,
    path::Path,
    time::{Duration, Instant},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, Report, ScriptedClient, Window, program, root};
use tempfile::TempDir;

/// Codes of `linux/input-event-codes.h`.
pub const LEFT: u32 = 0x110;
pub const RIGHT_BUTTON: u32 = 0x111;
pub const MIDDLE: u32 = 0x112;
pub const ESCAPE: u32 = 1;
pub const TAB: u32 = 15;
pub const ENTER: u32 = 28;
pub const ALT: u32 = 56;
pub const LEFT_KEY: u32 = 105;
pub const RIGHT: u32 = 106;
pub const DOWN: u32 = 108;
pub const UP: u32 = 103;
pub const MENU: u32 = 127;
const STATUS: [&str; 3] = ["network-wired-symbolic", "audio-volume-high-symbolic", "system-shutdown-symbolic"];

/// A scene that is open.
pub struct Stage {
    pub desk: Desk,
    pub app: RefCell<ScriptedClient>,
    /// The windows of the scene, in its order.
    pub windows: Vec<Window>,
    folder: TempDir,
}

/// What is there when the shell starts.
pub struct Scene<'a> {
    pub outputs: &'a [&'a str],
    pub settings: &'a str,
    /// What the clock says for ever, or nothing for one that goes.
    pub clock: &'a str,
    pub language: &'a str,
    /// The installed apps: name and icon. The id is `org.example.` and the name, or the name itself where that has dots
    /// in it, and to start one leaves a file with its name in the scene's folder.
    pub apps: &'a [(&'a str, &'a str)],
    /// For each window the name of its app, and its title after `: ` where that matters. With one there are two workspaces.
    pub windows: &'a [&'a str],
    /// Variables of the shell, like `NAME=value`.
    pub environment: &'a [&'a str],
    /// What has the keyboard: nothing, `focus-bar` or `focus-dash`.
    pub focus: Option<&'a str>,
    /// What the machine has, like `speakers=40`. The example `stage` says what there is.
    pub machine: &'a [&'a str],
}

impl Default for Scene<'_> {
    fn default() -> Self {
        Self {
            outputs: &["1920x1080"],
            settings: "appearance.style = \"dark\"",
            clock: "Dec 24\u{2002}10:10",
            language: "en_US.UTF-8",
            apps: &[],
            windows: &["Notes"],
            environment: &[],
            focus: None,
            machine: &[],
        }
    }
}

impl Scene<'_> {
    pub fn open(self) -> Stage {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        std::fs::write(&file, self.settings).unwrap();
        let installed = folder.path().join("applications");
        std::fs::create_dir(&installed).unwrap();
        // The container has no letters that are written from the right, and no emoji.
        std::os::unix::fs::symlink(root().join("tests/fonts"), folder.path().join("fonts")).unwrap();
        for (name, icon) in self.apps {
            let started = folder.path().join(name);
            let text = format!(
                "[Desktop Entry]\nType=Application\nName={}\nIcon={icon}\nExec=touch \"{}\"\n",
                name.rsplit('.').next().unwrap(),
                started.display()
            );
            let id = if name.contains('.') { (*name).into() } else { format!("org.example.{name}") };
            std::fs::write(installed.join(format!("{id}.desktop")), text).unwrap();
        }
        let mut shell = vec!["env".into(), format!("LANG={}", self.language).into()];
        shell.push(format!("XDG_DATA_HOME={}", folder.path().display()).into());
        // In a session of Dwerg's the shell writes into the files of Qt's apps there.
        shell.push(format!("XDG_CONFIG_HOME={}", folder.path().join("config").display()).into());
        shell.push(format!("XDG_STATE_HOME={}", folder.path().join("state").display()).into());
        // What the search finds in it is what a test puts there.
        std::fs::create_dir(folder.path().join("home")).unwrap();
        shell.push(format!("HOME={}", folder.path().join("home").display()).into());
        shell.extend(self.environment.iter().map(Into::into));
        shell.extend([program("examples/stage").into(), file.into_os_string(), self.clock.into()]);
        // The bar has the icons of a machine that says what it is.
        if !self.machine.iter().any(|given| given.starts_with("machine=")) {
            shell.extend(STATUS.map(Into::into));
        }
        shell.extend(self.focus.map(Into::into));
        shell.extend(self.machine.iter().map(Into::into));
        let outputs = self.outputs.iter().map(ToString::to_string).collect();
        let desk = Desk::with(DeskOptions { outputs, clock: ClockKind::Virtual, shell });
        // Where a window opens depends on the room that the bars leave.
        let panels = self.outputs.len();
        let drawn = move |report: &Report| report.surfaces.iter().filter(|s| s.picture.is_some()).count() >= panels;
        desk.until("the bars are there", drawn);
        let mut app = desk.connect();
        let mut windows = Vec::new();
        for name in self.windows {
            let (name, title) = name.split_once(": ").unwrap_or((name, name));
            let window = app.window(&format!("org.example.{name}"), (400, 300), 0xff80_8080);
            window.toplevel.set_title(title.into());
            windows.push(window);
        }
        app.sync();
        // Not on the bar, which is under where it begins.
        desk.control(&Command::Pointer { x: 320., y: 300. });
        let stage = Stage { desk, app: RefCell::new(app), windows, folder };
        stage.rest(drawn);
        stage
    }
}

/// The seconds that what moves in the shell goes by, once they are held.
pub struct Held(TempDir);

impl Held {
    pub fn new() -> Self {
        Self(TempDir::new().unwrap())
    }

    pub fn variable(&self) -> String {
        format!("STAGE_TIME={}", self.0.path().join("time").display())
    }

    pub fn hold(&self, milliseconds: u32) {
        // The shell may read it at any moment.
        let next = self.0.path().join("next");
        std::fs::write(&next, (90_000. + f64::from(milliseconds) / 1000.).to_string()).unwrap();
        std::fs::rename(&next, self.0.path().join("time")).unwrap();
    }
}

impl Stage {
    /// Puts other settings into the file that the shell follows, and waits until it has drawn with them.
    pub fn follow(&self, text: &str) {
        let before = self.drawn();
        std::fs::write(self.folder.path().join("settings.toml"), text).unwrap();
        self.desk.until("the shell has the settings", |_| self.drawn() != before);
        self.rest(|_| true);
    }

    /// Waits until something is so and the shell has nothing more to draw.
    pub fn rest(&self, so: impl Fn(&Report) -> bool) {
        let changes = |report: &Report| {
            let commits: u64 = report.surfaces.iter().map(|surface| surface.commits).sum();
            (commits, report.frames.iter().filter(|frame| frame.changed).count())
        };
        self.desk.control(&Command::Reset);
        let (mut last, mut since, mut frame) = ((0, 0), Instant::now(), 0);
        self.desk.until("the shell has drawn everything", |report| {
            // On a slow machine many seconds of the desk pass here, and an app that does not answer so long hangs.
            self.app.borrow_mut().sync();
            if changes(report) != last || !so(report) {
                (last, since, frame) = (changes(report), Instant::now(), report.now);
            }
            if since.elapsed() <= Duration::from_millis(400) {
                return false;
            }
            // What can not be seen yet is told of a frame ten times a second of the desk's time only. That time goes on at once
            // here: frame by frame a busy machine would need longer for it than a clock with seconds stands still.
            let left = (frame + 250_000_000).saturating_sub(report.now);
            if left > 0 {
                self.desk.advance(Duration::from_nanos(left));
            }
            left == 0
        });
        self.desk.frame();
    }

    /// How often the shell has drawn a surface.
    pub fn drawn(&self) -> u64 {
        self.desk.report().surfaces.iter().map(|surface| surface.commits).sum()
    }

    /// The folder of the scene, with its settings and what its apps leave.
    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// Closes the overview with 0, and opens it with 1, or with 2 for the app grid.
    pub fn overview(&self, view: u32) {
        self.desk.control(&Command::Overview { view });
        self.rest(|_| true);
    }

    pub fn point(&self, x: f64, y: f64) {
        self.desk.control(&Command::Pointer { x, y });
        self.rest(|_| true);
    }

    /// Points at something and waits until a popup of it has been drawn.
    pub fn point_for_popup(&self, x: f64, y: f64) {
        self.desk.control(&Command::Pointer { x, y });
        self.rest(has_popup);
    }

    /// Presses the left button or lets go of it.
    pub fn button(&self, pressed: bool) {
        self.desk.control(&Command::Button { code: LEFT, pressed });
        self.rest(|_| true);
    }

    pub fn click(&self, code: u32) {
        for pressed in [true, false] {
            self.desk.control(&Command::Button { code, pressed });
        }
        self.rest(|_| true);
    }

    /// Takes along what is at one place to another, and waits until it hangs there and what is below has answered.
    pub fn carry(&self, from: (f64, f64), to: (f64, f64)) {
        self.point(from.0, from.1);
        self.desk.control(&Command::Button { code: LEFT, pressed: true });
        self.point(from.0 + 4., from.1 - 6.);
        self.point(to.0, to.1);
        self.settle();
    }

    /// Waits until what the compositor moves has come to rest too.
    pub fn settle(&self) {
        for _ in 0..12 {
            self.desk.advance(Duration::from_millis(100));
        }
        self.rest(|_| true);
    }

    /// Goes on until the first output has just shown a frame. A picture shows the last one before its moment, and how much
    /// time has passed until here is different in every run, so the moments of a film count from there.
    pub fn after_a_refresh(&self) {
        let report = self.desk.report();
        let next = report.now.next_multiple_of(report.outputs[0].period);
        self.desk.advance(Duration::from_nanos(next + 10_000 - report.now));
    }

    /// Goes on by whole frames, each only when the shell has done what it does in the one before, until something is so. The
    /// moments of a film count from there.
    pub fn frame_by_frame_until(&self, what: &str, so: impl Fn(&Report) -> bool) {
        let frame = Duration::from_nanos(self.desk.report().outputs[0].period);
        let is_so = || {
            (0..60).any(|_| {
                std::thread::sleep(Duration::from_millis(5));
                so(&self.desk.report())
            })
        };
        let begin = Instant::now();
        while !is_so() {
            assert!(begin.elapsed() < Duration::from_secs(60), "never so: {what}");
            self.desk.advance(frame);
        }
    }

    pub fn press(&self, code: u32) {
        for pressed in [true, false] {
            self.desk.control(&Command::Key { code, pressed });
        }
    }

    pub fn key(&self, code: u32) {
        self.press(code);
        self.rest(|_| true);
    }

    /// The user's settings as they are now.
    pub fn settings(&self) -> String {
        std::fs::read_to_string(self.folder.path().join("settings.toml")).unwrap()
    }

    /// Changes them as the user does with an editor.
    pub fn edit_settings(&self, from: &str, to: &str) {
        let text = self.settings();
        assert!(text.contains(from));
        std::fs::write(self.folder.path().join("settings.toml"), text.replace(from, to)).unwrap();
    }

    /// Waits until an app was started: the shell does not wait for what it starts.
    pub fn starts(&self, name: &str) {
        self.desk.until("the app has started", |_| self.started(name));
    }

    /// Whether an app was started.
    pub fn started(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    /// The bar of an output that is this many pixels high.
    pub fn bar(&self, output: u32, height: u32) -> Image {
        crop(&self.desk.capture(output), 0, height)
    }
}

/// Whether a popup of a surface of the shell has been drawn since the last reset.
pub fn has_popup(report: &Report) -> bool {
    let popup = |commit: &(Option<u32>, String)| commit.0.is_none() && commit.1.is_empty();
    report.frames.iter().any(|frame| frame.commits.iter().any(popup))
}

/// These rows of a picture.
pub fn crop(image: &Image, from: u32, height: u32) -> Image {
    let row = image.width as usize * 4;
    let pixels = image.pixels[from as usize * row..][..height as usize * row].to_vec();
    Image { width: image.width, height, pixels }
}

/// Left, top, width and height.
pub type Rect = [i64; 4];

impl Stage {
    /// Where the overview has its previews, in the order of the windows from the lowest on. Only right after it opened.
    pub fn previews(&self) -> Vec<Rect> {
        let report = self.desk.report();
        let frame = report.frames.iter().rfind(|frame| !frame.places.is_empty()).expect("windows that moved");
        frame.places.iter().map(|(_, rect)| rect.map(|side| side.round() as i64)).collect()
    }
}

/// The smallest rectangle round what is different in two pictures.
pub fn changed(before: &Image, after: &Image) -> Rect {
    let places = (0..before.height).flat_map(|y| (0..before.width).map(move |x| (x, y)));
    around(places.filter(|(x, y)| before.at(*x, *y) != after.at(*x, *y)))
}

pub fn around(places: impl Iterator<Item = (u32, u32)>) -> Rect {
    let [mut left, mut top, mut right, mut bottom] = [i64::MAX, i64::MAX, 0, 0];
    for (x, y) in places {
        (left, right) = (left.min(x.into()), right.max(i64::from(x) + 1));
        (top, bottom) = (top.min(y.into()), bottom.max(i64::from(y) + 1));
    }
    assert!(right > 0, "nothing is there");
    [left, top, right - left, bottom - top]
}

/// GNOME's rectangles with this id, from left to right.
pub fn gnome(scene: &str, id: &str) -> Vec<Rect> {
    let file = root().join("docs/research/gnome/geometry.json");
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let nodes = all[scene].as_array().unwrap().iter().filter(|node| node["id"] == id);
    nodes.map(|node| ["x", "y", "w", "h"].map(|key| node[key].as_f64().unwrap() as i64)).collect()
}

pub fn near(what: &str, ours: Rect, theirs: Rect) {
    let edges = |[x, y, width, height]: Rect| [x, y, x + width, y + height];
    let off = edges(ours).into_iter().zip(edges(theirs)).map(|(a, b)| (a - b).abs()).max();
    assert!(off <= Some(1), "{what} is at {ours:?}, GNOME's at {theirs:?}");
}

impl Stage {
    /// A frame of the right size is no reason to ask for that size again.
    #[track_caller]
    pub fn sized(&self, shown: &[(dwerg_test::Role, &str)]) {
        use dwerg_test::Role;
        let requests = || {
            let report = self.desk.report();
            shown
                .iter()
                .map(|&(role, name)| {
                    let found = report.surfaces.iter().find(|s| s.role == u32::from(role) && s.name == name);
                    let surface = found.unwrap_or_else(|| panic!("no {role:?} {name}"));
                    assert!(surface.picture.is_some() && surface.size_requests > 0, "{surface:?}");
                    if !matches!(role, Role::Panel | Role::Labels | Role::Search | Role::Dash | Role::BarItem) {
                        assert!(surface.open, "{surface:?}");
                    }
                    surface.size_requests
                })
                .collect::<Vec<_>>()
        };
        self.settle();
        let before = requests();
        // A light bar also needs a second picture for the overview. Change only the surface colour.
        let colour = "\nappearance.colours.surface = \"#1c1b1a\"";
        let settings = self.settings();
        match settings.strip_suffix(colour) {
            Some(original) => self.follow(original),
            None => self.follow(&(settings + colour)),
        }
        assert_eq!(before, requests(), "{shown:?}");
    }
}

#[test]
fn fractional_surfaces_keep_their_size() {
    for output in ["1600x1000*1.25", "1920x1200*1.5"] {
        surfaces_at(output);
    }
}

fn surfaces_at(output: &str) {
    use dwerg_test::Role;

    let stage = Scene {
        outputs: &[output],
        apps: &[("Notes", "text-editor"), ("Files", "folder")],
        windows: &["Notes: Shopping", "Files: Pictures"],
        machine: &["speakers=50", "osd=600"],
        ..Scene::default()
    }
    .open();
    stage.overview(1);
    let [x, y, ..] = stage.previews()[0];
    stage.point((x + 40) as f64, (y + 40) as f64);
    stage.sized(&[(Role::Panel, ""), (Role::Labels, ""), (Role::Search, ""), (Role::Dash, "")]);
    stage.overview(0);

    let chord = |held, key, role, name: &str| {
        stage.desk.control(&Command::Key { code: held, pressed: true });
        stage.press(key);
        stage.sized(&[(role, name)]);
        stage.desk.control(&Command::Key { code: held, pressed: false });
        stage.key(ESCAPE);
        stage.settle();
    };
    chord(ALT, 57, Role::Popup, "window-menu");
    chord(ALT, TAB, Role::Switcher, "switcher");
    chord(125, 20, Role::Switcher, "window-layout");
    chord(125, 52, Role::Popup, "emoji");
    stage.press(115);
    stage.sized(&[(Role::Osd, "")]);
}

#[test]
fn the_window_does_not_inherit_the_shells_keys() {
    use wayland_client::protocol::wl_keyboard::Event;

    const SHIFT: u32 = 42;
    let stage = Scene::default().open();
    let key = |code, pressed| stage.desk.control(&Command::Key { code, pressed });
    for held in [ESCAPE, 30] {
        stage.key(125);
        stage.app.borrow_mut().heard.keyboard.clear();
        key(SHIFT, true);
        key(held, true);
        if held != ESCAPE {
            stage.overview(0);
        }
        stage.settle();
        key(held, false);
        key(SHIFT, false);
        stage.key(held);
        let app = stage.app.borrow();
        let events = &app.heard.keyboard;
        let entered = events.iter().find_map(|e| match e {
            Event::Enter { keys, .. } => Some(keys),
            _ => None,
        });
        assert_eq!(entered.map(Vec::as_slice), Some(SHIFT.to_ne_bytes().as_slice()), "{events:?}");
        let keys = events.iter().filter_map(|e| match e {
            Event::Key { key, .. } => Some(*key),
            _ => None,
        });
        assert_eq!(keys.collect::<Vec<_>>(), [SHIFT, held, held], "{events:?}");
        let modifiers = events.iter().filter_map(|e| match e {
            Event::Modifiers { mods_depressed, .. } => Some(mods_depressed & 1),
            _ => None,
        });
        assert_eq!(modifiers.collect::<Vec<_>>(), [1, 0], "{events:?}");
    }
}

#[test]
fn the_window_does_not_inherit_a_search_key_with_an_input_method() {
    use wayland_client::protocol::wl_keyboard::Event;

    use crate::input::typed::{method, told, types};

    for answers in [true, false] {
        let stage = Scene::default().open();
        stage.overview(1);
        let mut program = crate::windows::shell(&stage.desk);
        let (_method, grab, keyboard) = method(&mut program);
        stage.app.borrow_mut().heard.keyboard.clear();
        stage.desk.control(&Command::Key { code: ESCAPE, pressed: true });
        if answers {
            assert!(told(&mut program, &grab).iter().any(|e| e == "Key 1 down"));
            types(&mut program, &keyboard, ESCAPE);
        } else {
            stage.desk.advance(Duration::from_millis(1010));
        }
        stage.settle();
        if answers {
            assert!(!told(&mut program, &grab).iter().any(|e| e == "Key 1 up"));
        }
        stage.desk.control(&Command::Key { code: ESCAPE, pressed: false });
        stage.app.borrow_mut().sync();
        let app = stage.app.borrow();
        let events = &app.heard.keyboard;
        assert!(events.iter().any(|e| matches!(e, Event::Enter { keys, .. } if keys.is_empty())), "{events:?}");
        assert!(!events.iter().any(|e| matches!(e, Event::Key { .. })), "{events:?}");
        let heard = told(&mut program, &grab);
        assert_eq!(heard.iter().any(|e| e == "Key 1 up"), answers, "{heard:?}");
    }
}
