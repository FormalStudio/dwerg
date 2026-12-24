//! The real shell: panel, dash, search and labels.

use std::time::{Duration, Instant};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, Report, ScriptedClient, golden, program, root};
use tempfile::TempDir;

const LEFT: u32 = 0x110;
const ESCAPE: u32 = 1;
const TAB: u32 = 15;
const ENTER: u32 = 28;
const RIGHT: u32 = 106;
const NETWORK: &str = "network-wired-symbolic";
const VOLUME: &str = "audio-volume-high-symbolic";
const POWER: &str = "system-shutdown-symbolic";
const STATUS: [&str; 3] = [NETWORK, VOLUME, POWER];

/// The shell at a time that stands still, with a window so that there are two workspaces.
struct Stage {
    desk: Desk,
    _app: ScriptedClient,
    _settings: TempDir,
}

struct Scene<'a> {
    outputs: &'a [&'a str],
    settings: &'a str,
    clock: &'a str,
    language: &'a str,
    windows: usize,
    /// Whether the bar has the keyboard.
    keyboard: bool,
}

impl Default for Scene<'_> {
    fn default() -> Self {
        Self {
            outputs: &["1920x1080"],
            settings: "appearance.dark = true",
            clock: "Dec 24\u{2002}10:10",
            language: "en_US.UTF-8",
            windows: 1,
            keyboard: false,
        }
    }
}

impl Scene<'_> {
    fn open(self) -> Stage {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        std::fs::write(&file, self.settings).unwrap();
        let mut shell = vec!["env".into(), format!("LANG={}", self.language).into(), program("examples/stage").into()];
        shell.extend([file.into_os_string(), self.clock.into()]);
        shell.extend(STATUS.map(Into::into));
        shell.extend(self.keyboard.then(|| "keyboard".into()));
        let outputs = self.outputs.iter().map(ToString::to_string).collect();
        let desk = Desk::with(DeskOptions { outputs, clock: ClockKind::Virtual, shell });
        let mut app = desk.connect();
        for _ in 0..self.windows {
            app.window("org.example.Notes", (400, 300), 0xff80_8080);
        }
        // Not on the bar, which is under where it begins.
        desk.control(&Command::Pointer { x: 320., y: 300. });
        let stage = Stage { desk, _app: app, _settings: folder };
        let panels = self.outputs.len();
        stage.rest(|report| report.surfaces.iter().filter(|s| s.picture.is_some()).count() >= panels);
        stage
    }
}

impl Stage {
    /// Waits until something is so and the shell has nothing more to draw.
    fn rest(&self, so: impl Fn(&Report) -> bool) {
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

    fn point(&self, x: f64, y: f64) {
        self.desk.control(&Command::Pointer { x, y });
        self.rest(|_| true);
    }

    fn click(&self) {
        for pressed in [true, false] {
            self.desk.control(&Command::Button { code: LEFT, pressed });
        }
        self.rest(|_| true);
    }

    fn key(&self, code: u32) {
        for pressed in [true, false] {
            self.desk.control(&Command::Key { code, pressed });
        }
        self.rest(|_| true);
    }

    /// The bar of an output that is this many pixels high.
    fn bar(&self, output: u32, height: u32) -> Image {
        crop(&self.desk.capture(output), 0, height)
    }
}

/// These rows of a picture.
fn crop(image: &Image, from: u32, height: u32) -> Image {
    let row = image.width as usize * 4;
    let pixels = image.pixels[from as usize * row..][..height as usize * row].to_vec();
    Image { width: image.width, height, pixels }
}

/// Left, top, width and height.
type Rect = [i64; 4];

/// The smallest rectangle round what is different in two pictures.
fn changed(before: &Image, after: &Image) -> Rect {
    let places = (0..before.height).flat_map(|y| (0..before.width).map(move |x| (x, y)));
    around(places.filter(|(x, y)| before.at(*x, *y) != after.at(*x, *y)))
}

fn around(places: impl Iterator<Item = (u32, u32)>) -> Rect {
    let [mut left, mut top, mut right, mut bottom] = [i64::MAX, i64::MAX, 0, 0];
    for (x, y) in places {
        (left, right) = (left.min(x.into()), right.max(i64::from(x) + 1));
        (top, bottom) = (top.min(y.into()), bottom.max(i64::from(y) + 1));
    }
    assert!(right > 0, "nothing is there");
    [left, top, right - left, bottom - top]
}

/// The rectangles of GNOME's bar with this id, from left to right.
fn gnome(scene: &str, id: &str) -> Vec<Rect> {
    let file = root().join("docs/research/gnome/geometry.json");
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let nodes = all[scene].as_array().unwrap().iter().filter(|node| node["id"] == id);
    nodes.map(|node| ["x", "y", "w", "h"].map(|key| node[key].as_f64().unwrap() as i64)).collect()
}

fn near(what: &str, ours: Rect, theirs: Rect) {
    let edges = |[x, y, width, height]: Rect| [x, y, x + width, y + height];
    let off = edges(ours).into_iter().zip(edges(theirs)).map(|(a, b)| (a - b).abs()).max();
    assert!(off <= Some(1), "{what} is at {ours:?}, GNOME's at {theirs:?}");
}

#[test]
fn the_bar_is_where_gnomes_is() {
    let stage = Scene::default().open();
    let rest = stage.bar(1, 32);
    let lit = |from: u32, to: u32| {
        around((0..32).flat_map(|y| (from..to).map(move |x| (x, y))).filter(|(x, y)| rest.at(*x, *y)[0] > 40))
    };
    for (dot, span) in gnome("notification", ".workspace-dot").into_iter().zip([(0, 46), (46, 72)]) {
        near("a dot", lit(span.0, span.1), dot);
    }
    for (id, places) in [("#panelActivities.panel-button", 1), (".panel-button.clock-display", 1), (".panel-button", 2)]
    {
        // GNOME's machine had two keyboard layouts, so its first plain button is the input source.
        let button = gnome("notification", id)[places - 1];
        let [x, y, width, height] = button;
        stage.point((x + width / 2) as f64, 1.);
        near(id, changed(&rest, &stage.bar(1, 32)), [x + 3, y + 3, width - 6, height - 6]);
    }
}

#[test]
fn the_bar_in_dark_and_light() {
    let outputs = ["1280x720", "1600x900@60*1.25", "1920x1080@60*1.5", "2560x1440@60*2"];
    for (name, dark) in [("dark", true), ("light", false)] {
        let settings = format!("appearance.dark = {dark}");
        let stage = Scene { outputs: &outputs, settings: &settings, ..Scene::default() }.open();
        for (i, (scale, height)) in [("1", 32), ("1.25", 40), ("1.5", 48), ("2", 64)].into_iter().enumerate() {
            golden!("shell", &format!("bar-{name}-{scale}x"), stage.bar(i as u32 + 1, height));
        }
    }
}

#[test]
fn a_theme_a_large_text_and_a_line_from_the_right() {
    let theme = "[appearance]\ndark = true\ncolours = { bar = \"#100f0f\", on-bar = \"#fffcf0\" }";
    golden!("shell", "bar-theme", Scene { settings: theme, ..Scene::default() }.open().bar(1, 32));
    let large = "appearance.dark = true\nfonts.scale = 2.0";
    golden!("shell", "bar-large", Scene { settings: large, ..Scene::default() }.open().bar(1, 64));
    let arabic = Scene { language: "ar_EG.UTF-8", clock: "10:10\u{2002}24/12", ..Scene::default() };
    golden!("shell", "bar-rtl", arabic.open().bar(1, 32));
    // Lists of its own, a clock that is long and at the edge, and more workspaces than two.
    let settings =
        "appearance.dark = true\nbar = { left = [\"status\"], center = [], right = [\"workspaces\", \"clock\"] }";
    let clock = "miércoles, 24 de septiembre\u{2002}10:10:10";
    let other = Scene { outputs: &["640x480"], settings, clock, ..Scene::default() }.open();
    golden!("shell", "bar-lists", other.bar(1, 32));
}

#[test]
fn a_click_opens_the_overview_and_a_pointer_that_leaves_leaves_no_trace() {
    let stage = Scene { outputs: &["1280x720"], ..Scene::default() }.open();
    let rest = stage.bar(1, 32);
    stage.point(36., 0.);
    let hovered = stage.bar(1, 32);
    stage.click();
    let open = stage.bar(1, 32);
    golden!("shell", "bar-open", open);
    assert!(rest != hovered && hovered != open);
    stage.click();
    stage.point(640., 400.);
    assert!(stage.bar(1, 32) == rest);
}

#[test]
fn keys_go_through_the_bar_and_open_what_they_are_on() {
    let stage = Scene { outputs: &["1280x720"], keyboard: true, ..Scene::default() }.open();
    let first = stage.bar(1, 32);
    stage.key(TAB);
    golden!("shell", "bar-focus", stage.bar(1, 32));
    stage.key(RIGHT);
    assert!(stage.bar(1, 32) != first);
    stage.key(RIGHT);
    assert!(stage.bar(1, 32) == first, "it goes round the end");
    stage.key(ENTER);
    assert!(stage.bar(1, 32) != first);
    stage.key(ENTER);
    assert!(stage.bar(1, 32) == first);
    stage.key(ESCAPE);
    let rest = stage.bar(1, 32);
    stage.key(RIGHT);
    assert!(first != rest && rest == stage.bar(1, 32), "the bar has let go of the keyboard");
}
