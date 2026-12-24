//! The real shell on a compositor without a screen, at a time that stands still.

use std::time::{Duration, Instant};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, Report, ScriptedClient, program, root};
use tempfile::TempDir;

/// Codes of `linux/input-event-codes.h`.
pub const LEFT: u32 = 0x110;
pub const MIDDLE: u32 = 0x112;
pub const ESCAPE: u32 = 1;
pub const TAB: u32 = 15;
pub const ENTER: u32 = 28;
pub const RIGHT: u32 = 106;
const STATUS: [&str; 3] = ["network-wired-symbolic", "audio-volume-high-symbolic", "system-shutdown-symbolic"];

/// A scene that is open.
pub struct Stage {
    pub desk: Desk,
    _app: ScriptedClient,
    folder: TempDir,
}

/// What is there when the shell starts.
pub struct Scene<'a> {
    pub outputs: &'a [&'a str],
    pub settings: &'a str,
    pub clock: &'a str,
    pub language: &'a str,
    /// The installed apps: name and icon. The id is `org.example.` and the name, and to start one leaves a file with its
    /// name in the scene's folder.
    pub apps: &'a [(&'a str, &'a str)],
    /// The names of the apps with a window, for each window. With one there are two workspaces.
    pub windows: &'a [&'a str],
    /// What has the keyboard: nothing, `focus-bar` or `focus-dash`.
    pub focus: Option<&'a str>,
}

impl Default for Scene<'_> {
    fn default() -> Self {
        Self {
            outputs: &["1920x1080"],
            settings: "appearance.dark = true",
            clock: "Dec 24\u{2002}10:10",
            language: "en_US.UTF-8",
            apps: &[],
            windows: &["Notes"],
            focus: None,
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
        for (name, icon) in self.apps {
            let started = folder.path().join(name);
            let text = format!(
                "[Desktop Entry]\nType=Application\nName={name}\nIcon={icon}\nExec=touch \"{}\"\n",
                started.display()
            );
            std::fs::write(installed.join(format!("org.example.{name}.desktop")), text).unwrap();
        }
        let mut shell = vec!["env".into(), format!("LANG={}", self.language).into()];
        shell.push(format!("XDG_DATA_HOME={}", folder.path().display()).into());
        shell.extend([program("examples/stage").into(), file.into_os_string(), self.clock.into()]);
        shell.extend(STATUS.map(Into::into));
        shell.extend(self.focus.map(Into::into));
        let outputs = self.outputs.iter().map(ToString::to_string).collect();
        let desk = Desk::with(DeskOptions { outputs, clock: ClockKind::Virtual, shell });
        let mut app = desk.connect();
        for name in self.windows {
            app.window(&format!("org.example.{name}"), (400, 300), 0xff80_8080);
        }
        // Not on the bar, which is under where it begins.
        desk.control(&Command::Pointer { x: 320., y: 300. });
        let stage = Stage { desk, _app: app, folder };
        let panels = self.outputs.len();
        stage.rest(|report| report.surfaces.iter().filter(|s| s.picture.is_some()).count() >= panels);
        stage
    }
}

impl Stage {
    /// Waits until something is so and the shell has nothing more to draw.
    pub fn rest(&self, so: impl Fn(&Report) -> bool) {
        let commits = |report: &Report| report.surfaces.iter().map(|surface| surface.commits).sum::<u64>();
        let (mut last, mut since) = (0, Instant::now());
        self.desk.until("the shell has drawn everything", |report| {
            if commits(report) != last || !so(report) {
                (last, since) = (commits(report), Instant::now());
            }
            since.elapsed() > Duration::from_millis(400)
        });
        self.desk.frame();
    }

    pub fn point(&self, x: f64, y: f64) {
        self.desk.control(&Command::Pointer { x, y });
        self.rest(|_| true);
    }

    pub fn click(&self, code: u32) {
        for pressed in [true, false] {
            self.desk.control(&Command::Button { code, pressed });
        }
        self.rest(|_| true);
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

    /// Whether an app was started.
    pub fn started(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    /// The bar of an output that is this many pixels high.
    pub fn bar(&self, output: u32, height: u32) -> Image {
        crop(&self.desk.capture(output), 0, height)
    }
}

/// These rows of a picture.
pub fn crop(image: &Image, from: u32, height: u32) -> Image {
    let row = image.width as usize * 4;
    let pixels = image.pixels[from as usize * row..][..height as usize * row].to_vec();
    Image { width: image.width, height, pixels }
}

/// Left, top, width and height.
pub type Rect = [i64; 4];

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
