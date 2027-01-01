//! Now Playing in the bar and its panel, beside the pictures of the extension for GNOME in `docs/design/now-playing`.

use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path, sync::mpsc::Receiver, time::Duration};

use async_io::block_on;
use dwerg_comp::control::{Command, Surface};
use dwerg_test::{Desk, Image, Report, Role, budget, golden, probe, root};
use zbus::{Connection, interface};

use crate::{
    costs, notices,
    panel::tray::{App, RED, discs},
    protocols::capture::opaque,
    stage::*,
};

#[path = "../../crates/dwerg-services/tests/players/mod.rs"]
pub(crate) mod players;
use players::{
    Bus, Kopuz, PLAYING, Track, change,
    cider::{ASK, Cider},
};
#[path = "../../crates/dwerg-services/tests/listening/mod.rs"]
pub mod listening;
use listening::EAR;

/// The output of the extension's pictures.
const SCREEN: [&str; 2] = ["1512x982*1", "3024x1964*2"];
const DARK: &str = "appearance.style = \"dark\"";
const LIGHT: &str = "appearance.style = \"light\"";
const LONG: &str =
    "The Long Way Home from the Lighthouse, Past the Boatyard and the Old Salt Road (Live at the Harbour Hall)";
const SPACE: u32 = 57;

/// A bus with players, and what they need.
struct Band {
    bus: Bus,
    kopuz: Kopuz,
    players: BTreeMap<&'static str, (Connection, Receiver<String>)>,
}

impl Band {
    /// The one of the pictures, which has a Kopuz' own channel to say what is liked.
    fn new() -> Self {
        let bus = Bus::start();
        let folder = bus.folder.path();
        draw_cover(&folder.join("cover.png"));
        for (name, color) in [("Cider", "#e01b5a"), ("Web", "#1c71d8"), ("Videos", "#613583")] {
            let icon = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"128\" height=\"128\"><rect x=\"12\" y=\"12\" \
                 width=\"104\" height=\"104\" rx=\"24\" fill=\"{color}\"/><circle cx=\"64\" cy=\"64\" r=\"26\" \
                 fill=\"#ffffff\"/></svg>"
            );
            std::fs::write(folder.join(name).with_extension("svg"), icon).unwrap();
        }
        let track = song(folder);
        let kopuz = Kopuz::start(&folder.join("kopuz/kopuzd.sock"), track.title);
        kopuz.change(|kopuz| {
            (kopuz.shuffle, kopuz.repeat) = (true, 2);
            kopuz.favorites.insert(format!("key of {}", track.title));
        });
        let mut band = Self { bus, kopuz, players: BTreeMap::new() };
        band.play("kopuz", &track);
        band
    }

    fn play(&mut self, name: &'static str, track: &Track) {
        let player = block_on(self.bus.play(name, *track));
        self.players.insert(name, player);
    }

    /// Opens a scene with two more before the one of the pictures, each after the shell knows of the last.
    fn open_with_others(mut self, scene: Scene) -> (Self, Stage) {
        let films = Track {
            identity: "Videos",
            desktop_entry: "org.example.Videos",
            title: "Night Ferry",
            artist: "",
            length: 5_400_000_000,
            ..players::PAUSED
        };
        let web = Track {
            identity: "Web",
            desktop_entry: "org.example.Web",
            title: "Coastal Radio",
            artist: "",
            length: 0,
            ..PLAYING
        };
        let own = self.players.remove("kopuz").unwrap();
        block_on(own.0.close()).unwrap();
        self.play("films", &films);
        let stage = self.open(scene);
        self.play("web", &web);
        stage.settle();
        self.play("kopuz", &song(self.folder()));
        stage.settle();
        // One that fits holds still in the bar.
        block_on(change(&self.players["web"].0, Track { title: "Coastal Radio, live from the pier", ..web }));
        stage.settle();
        (self, stage)
    }

    fn folder(&self) -> &Path {
        self.bus.folder.path()
    }

    /// Has the one of the pictures play something else, which its own channel says as well.
    fn change(&self, track: &Track) {
        self.kopuz.change(|kopuz| {
            kopuz.title = track.title;
            kopuz.favorites.insert(format!("key of {}", track.title));
        });
        let state = self.kopuz.0.lock().unwrap().state();
        self.kopuz.tell(1, &state);
        self.kopuz.tell(6, &players::written(|change| change.enumeration(1, 4)));
        block_on(change(&self.players["kopuz"].0, *track));
    }

    /// What the player on show was told last.
    #[track_caller]
    fn told(&self) -> String {
        self.players["kopuz"].1.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    fn open(&self, scene: Scene) -> Stage {
        let folder = self.folder();
        let icons = ["Cider", "Web", "Videos"].map(|name| (name, folder.join(name).with_extension("svg")));
        let apps = icons.each_ref().map(|(name, icon)| (*name, icon.to_str().unwrap()));
        let bus = format!("DBUS_SESSION_BUS_ADDRESS={}", self.bus.address);
        let runtime = format!("XDG_RUNTIME_DIR={}", folder.display());
        let mut environment = vec![&*bus, &*runtime];
        environment.extend(scene.environment);
        let machine = if scene.machine.is_empty() { &["players=still"][..] } else { scene.machine };
        let stage = Scene { apps: &apps, environment: &environment, machine, ..scene }.open();
        stage.rest(|report| rows(report).iter().any(|row| row.rect.is_some()));
        stage
    }
}

fn song(folder: &Path) -> Track {
    Track {
        identity: "Cider",
        desktop_entry: "org.example.Cider",
        album: "Harbour Lights",
        art: format!("file://{}", folder.join("cover.png").display()).leak(),
        at: 90_000_000,
        ..PLAYING
    }
}

/// The cover of the pictures, as `dev/gnome-shots.d/session.py` draws it.
fn draw_cover(file: &Path) {
    let picture = image::RgbImage::from_fn(1000, 1000, |x, y| {
        let within = |left, top, right, bottom| (left..=right).contains(&x) && (top..=bottom).contains(&y);
        let is_sun = (f64::from(x) - 640.).hypot(f64::from(y) - 400.) <= 250.;
        image::Rgb(if within(560, 700, 720, 720) || within(520, 770, 760, 790) || within(590, 840, 690, 860) {
            [0xf7, 0xc0, 0x8a]
        } else if y >= 650 {
            [0x0d, 0x20, 0x36]
        } else if is_sun {
            [0xf2, 0x68, 0x3c]
        } else {
            [0x16, 0x32, 0x4f]
        })
    });
    picture.save(file).unwrap();
}

/// The surfaces of the item: the title, the cover and the bars.
fn items(report: &Report) -> Vec<&Surface> {
    let items = report.surfaces.iter().filter(|surface| surface.role == u32::from(Role::BarItem));
    items.filter(|surface| surface.name.starts_with("now-playing")).collect()
}

fn rows(report: &Report) -> Vec<&Surface> {
    items(report).into_iter().filter(|surface| surface.name == "now-playing").collect()
}

fn panel(report: &Report) -> Option<&Surface> {
    report.surfaces.iter().find(|surface| surface.role == u32::from(Role::Popup) && surface.name == "now-playing")
}

fn whole(rect: Option<[f64; 4]>) -> Rect {
    rect.unwrap().map(|side| side.round() as i64)
}

/// Where the item is, all of its room.
fn row(stage: &Stage) -> Rect {
    whole(rows(&stage.desk.report())[0].rect)
}

fn is_open(stage: &Stage) -> bool {
    panel(&stage.desk.report()).is_some_and(|panel| panel.open)
}

/// Where the panel is.
fn sheet(stage: &Stage) -> Rect {
    whole(panel(&stage.desk.report()).unwrap().rect)
}

/// Clicks on the item and waits for what comes of it.
fn click_item(stage: &Stage) {
    let [x, _, width, _] = row(stage);
    stage.desk.control(&Command::Pointer { x: (x + width - 11) as f64, y: 16. });
    stage.click(LEFT);
    stage.settle();
}

/// The same, and the pointer goes away.
fn open_panel(stage: &Stage) {
    click_item(stage);
    assert!(is_open(stage));
    stage.point(300., 700.);
    stage.settle();
}

/// Clicks on a place in the panel.
fn click(stage: &Stage, x: i64, y: i64) {
    let [left, top, ..] = sheet(stage);
    stage.desk.control(&Command::Pointer { x: (left + x) as f64, y: (top + y) as f64 });
    stage.click(LEFT);
    stage.settle();
}

fn part(image: &Image, [x, y, width, height]: Rect, scale: i64) -> Image {
    let [x, y, width, height] = [x, y, width, height].map(|side| (side * scale) as u32);
    image.part((x, y, width, height))
}

/// The extension's rectangles of a scene by their ids, and where its item and its panel begin.
fn theirs(scene: &str) -> Vec<(String, Rect)> {
    let file = root().join("docs/design/now-playing/geometry.json");
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let nodes = all[scene].as_array().unwrap().iter();
    let rect = |node: &serde_json::Value| ["x", "y", "w", "h"].map(|key| node[key].as_f64().unwrap() as i64);
    nodes.map(|node| (node["id"].as_str().unwrap().to_owned(), rect(node))).collect()
}

/// One of the extension's pictures.
fn shot(name: &str) -> Image {
    golden::read(&root().join(format!("docs/design/now-playing/shots/{name}.png"))).unwrap()
}

/// What is drawn in a part of a picture, whose colour round it is that of its corner.
fn drawn_in(image: &Image, rect: Rect, scale: i64) -> Rect {
    let part = part(image, rect, scale);
    let behind = part.at(0, 0);
    let is_drawn = |x, y| part.at(x, y).iter().zip(behind).any(|(one, other)| one.abs_diff(other) > 10);
    let places = (0..part.height).flat_map(|y| (0..part.width).map(move |x| (x, y)));
    around(places.filter(|(x, y)| is_drawn(*x, *y)))
}

/// Writes both beside each other to `artifacts/now-playing`, for a person to judge, and returns ours.
fn beside(name: &str, ours: Image, theirs: Image) -> Image {
    let path = root().join(format!("artifacts/now-playing/{name}.png"));
    golden::write(&path, &Image::row(&[theirs, ours.clone()])).unwrap();
    ours
}

/// Compares what is drawn in every rectangle of the panel with the extension's picture, where both have the same.
fn compare(name: &str, scene: &str, scale: i64, stage: &Stage) {
    let all = theirs(scene);
    let content = |id: &str| all.iter().find(|(known, _)| known.starts_with(id)).unwrap().1;
    let (mut theirs_at, ours_at) = (content(".popup-menu-content"), sheet(stage));
    assert_eq!(ours_at[2..], theirs_at[2..], "the panel of {name}");
    assert_eq!(ours_at[1], theirs_at[1], "the panel of {name}");
    // The rectangles are of scale 1. At scale 2 the panel of a stream is one further.
    theirs_at[0] += i64::from(name == "live-dark-2");
    let left = content(".popup-menu-content")[0];
    let (ours, shot) = (stage.desk.capture(1), shot(name));
    let kept = beside(name, part(&ours, ours_at, scale), part(&shot, theirs_at, scale));
    let leaves = [".np-cover", ".np-title", ".np-artist", ".np-album", ".np-button", ".np-seek", ".np-source-name"];
    // The players of the list came in another order where the extension's picture is light.
    let is_light = name.contains("light");
    let is_told =
        |id: &str, high| !(id.contains(".np-choice") && high != 35 || is_light && id.contains(".np-source-name"));
    let all = all.iter().filter(|(id, [.., high])| leaves.iter().any(|leaf| id.contains(leaf)) && is_told(id, *high));
    for (id, [x, y, width, height]) in all {
        let inside = [x - left, y - theirs_at[1], *width, *height];
        let from = |[left, top, ..]: Rect| [left + inside[0], top + inside[1], inside[2], inside[3]];
        let found = [(&ours, from(ours_at)), (&shot, from(theirs_at))].map(|(image, at)| drawn_in(image, at, scale));
        let edges = |[x, y, width, height]: Rect| [x, y, x + width, y + height];
        let off = edges(found[0]).into_iter().zip(edges(found[1])).map(|(a, b)| (a - b).abs());
        // GNOME Shell takes the letters of the large design of the font sooner at scale 2, which are up to 4% narrower.
        let has_letters = !["icon-button", "-cover", "-seek"].iter().any(|leaf| id.contains(leaf));
        let letters = if has_letters { width * scale / 25 } else { 0 };
        let is_near = off.zip([0, 0, letters, 0]).all(|(off, more)| off <= scale + more);
        assert!(is_near, "{id} of {name} at {inside:?}: {:?}, the extension's {:?}", found[0], found[1]);
    }
    golden!("2H", name, kept);
}

/// What there is of the extension's pictures of the song in both schemes and at both scales.
#[test]
fn the_panel_is_the_extensions() {
    for (name, settings, scale) in
        [("panel-dark-1", DARK, 1), ("panel-dark-2", DARK, 2), ("panel-light-1", LIGHT, 1), ("panel-light-2", LIGHT, 2)]
    {
        let scene = Scene { outputs: &[SCREEN[scale - 1]], settings, ..Scene::default() };
        let (band, stage) = Band::new().open_with_others(scene);
        open_panel(&stage);
        compare(name, "panel", scale as i64, &stage);
        if name == "panel-dark-2" {
            for (player, title) in [("web", "Coastal Radio"), ("kopuz", PLAYING.title)] {
                let track = Track { title, status: "Paused", ..song(band.folder()) };
                block_on(change(&band.players[player].0, track));
                stage.settle();
            }
            compare("paused-dark-2", "paused", 2, &stage);
        }
    }
}

#[test]
fn the_list_of_the_players_is_the_extensions() {
    for (name, settings, scale) in [("sources-dark-2", DARK, 2), ("sources-light-1", LIGHT, 1)] {
        let scene = Scene { outputs: &[SCREEN[scale - 1]], settings, ..Scene::default() };
        let (_band, stage) = Band::new().open_with_others(scene);
        open_panel(&stage);
        click(&stage, 183, 181);
        stage.point(300., 700.);
        stage.settle();
        compare(name, "sources", scale as i64, &stage);
        // The first player of the list. It is on show from then on, and the list is folded.
        let title = |stage: &Stage| part(&stage.desk.capture(1), row(stage), scale as i64);
        let before = title(&stage);
        click(&stage, 183, 253 + 35 + 26);
        assert!(is_open(&stage) && sheet(&stage)[3] == 268 && title(&stage) != before);
    }
}

#[test]
fn every_state_of_the_panel_is_the_extensions() {
    let band = Band::new();
    let song = song(band.folder());
    // Else the long title goes round in the bar.
    let settings = format!("{DARK}\nmotion.reduced = true");
    let stage = band.open(Scene { outputs: &[SCREEN[1]], settings: &settings, ..Scene::default() });
    open_panel(&stage);
    let states = [
        ("no-cover-dark-2", "no-cover", Track { art: "", ..song }),
        (
            "live-dark-2",
            "live",
            Track { title: "Coastal Radio, live", artist: "Harbour FM", album: "", length: 0, ..song },
        ),
        ("long-title-dark-2", "long-title", Track { title: LONG, ..song }),
    ];
    for (name, scene, track) in states {
        band.change(&track);
        stage.settle();
        compare(name, scene, 2, &stage);
    }
    band.change(&Track { art: "", ..song });
    let stage = band.open(Scene { outputs: &[SCREEN[1]], settings: LIGHT, ..Scene::default() });
    open_panel(&stage);
    compare("no-cover-light-2", "no-cover", 2, &stage);
}

#[test]
fn a_cider_that_refuses_is_asked_from_the_panel() {
    let mut band = Band::new();
    let (own, _) = band.players.remove("kopuz").unwrap();
    block_on(own.close()).unwrap();
    // Where the extension's picture was taken.
    band.play("cider", &Track { at: 87_000_000, ..song(band.folder()) });
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| (cider.key, cider.thinks) = (Some("a key"), true));
    let port = format!("cider={}", cider.1);
    let machine = ["players=still", &port];
    let stage = band.open(Scene { outputs: &[SCREEN[1]], settings: DARK, machine: &machine, ..Scene::default() });
    open_panel(&stage);
    stage.desk.until("it can be asked", |_| sheet(&stage)[3] == 313);
    stage.settle();
    compare("connect-dark-2", "connect", 2, &stage);
    let button = (183, 276);
    click(&stage, button.0, button.1);
    assert!(!is_open(&stage), "it would take the first click on Cider's question");
    stage.starts("Cider");
    open_panel(&stage);
    golden!("2H", "connecting", part(&stage.desk.capture(1), sheet(&stage), 2));
    click(&stage, button.0, button.1);
    assert!(is_open(&stage));
    cider.change(|cider| cider.thinks = false);
    stage.desk.until("Cider has given a key", |_| sheet(&stage)[3] == 268);
    assert_eq!(cider.asked(ASK), 1);
}

#[test]
fn settings_take_the_key_of_a_cider_that_is_too_old_to_ask() {
    let bin = tempfile::tempdir().unwrap();
    let script = bin.path().join("dwerg-settings");
    fs::write(&script, "#!/bin/sh\nprintf '%s' \"$1\" > \"$XDG_DATA_HOME/argument\"\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("PATH={}:/usr/bin:/bin", bin.path().display());
    let mut band = Band::new();
    let (own, _) = band.players.remove("kopuz").unwrap();
    block_on(own.close()).unwrap();
    band.play("cider", &song(band.folder()));
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| (cider.key, cider.asks) = (Some("a key"), false));
    let port = format!("cider={}", cider.1);
    let machine = ["players=still", &port];
    let environment = [&*path];
    let scene = Scene {
        outputs: &[SCREEN[1]],
        settings: DARK,
        machine: &machine,
        environment: &environment,
        ..Scene::default()
    };
    let stage = band.open(scene);
    open_panel(&stage);
    stage.desk.until("it can be asked", |_| sheet(&stage)[3] == 313);
    stage.settle();
    click(&stage, 183, 276);
    let argument = stage.folder().join("argument");
    stage.desk.until("Settings are at the key", |_| fs::read_to_string(&argument).is_ok_and(|key| key == "cider"));
}

#[test]
fn the_panel_goes_along_with_the_language_and_the_size_of_text() {
    let settings = format!("{DARK}\nfonts.scale = 1.5");
    let scene = Scene { outputs: &["1600x1000"], settings: &settings, language: "ar_EG.UTF-8", ..Scene::default() };
    let (_band, stage) = Band::new().open_with_others(scene);
    let [x, _, width, _] = row(&stage);
    stage.desk.control(&Command::Pointer { x: (x + width / 2) as f64, y: 20. });
    stage.click(LEFT);
    stage.settle();
    let at = sheet(&stage);
    stage.point((at[0] + at[2] / 2) as f64, (at[1] + 272) as f64);
    stage.click(LEFT);
    stage.settle();
    let whole = stage.desk.capture(1);
    golden!("2H", "large-rtl-item", part(&whole, row(&stage), 1));
    golden!("2H", "large-rtl", part(&whole, sheet(&stage), 1));
}

#[test]
fn what_is_pointed_at_shows_it() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[0]], ..Scene::default() });
    open_panel(&stage);
    let [left, top, ..] = sheet(&stage);
    let pictures = [(77, 77), (327, 77), (241, 223), (183, 223)].map(|(x, y)| {
        stage.point((left + x) as f64, (top + y) as f64);
        std::thread::sleep(Duration::from_millis(300));
        stage.settle();
        part(&stage.desk.capture(1), sheet(&stage), 1)
    });
    golden!("2H", "hover", Image::row(&pictures));
}

/// The item in both schemes, with the extension's cover and title where the extension has them.
#[test]
fn the_item_in_the_bar_is_the_extensions() {
    for (name, settings, scale) in [("dark", DARK, 1), ("dark", DARK, 2), ("light", LIGHT, 1), ("light", LIGHT, 2)] {
        let band = Band::new();
        let stage = band.open(Scene { outputs: &[SCREEN[scale - 1]], settings, ..Scene::default() });
        let scale = scale as i64;
        let all = theirs("panel");
        let at = |id: &str| all.iter().find(|(known, _)| known.starts_with(id)).unwrap().1;
        let [left, top, width, height] = row(&stage);
        let [x, _, wide, high] = at(".np-bar");
        assert_eq!((top, height), (0, high));
        let item = [left + width - wide, 0, wide, high];
        let (ours, theirs) = (stage.desk.capture(1), shot(&format!("panel-{name}-{scale}")));
        beside(&format!("item-{name}-{scale}"), part(&ours, item, scale), part(&theirs, at(".np-bar"), scale));
        for id in [".np-thumb", ".np-track"] {
            let [from, y, wide, high] = at(id);
            let found = [(&ours, item[0]), (&theirs, x)]
                .map(|(image, left)| drawn_in(image, [left + from - x - 1, y - 1, wide + 2, high + 2], scale));
            let off = found[0].into_iter().zip(found[1]).map(|(a, b)| (a - b).abs()).max();
            assert!(off <= Some(scale), "{id} at {name} {scale}: {found:?}");
        }
        let mut pictures = vec![stage.bar(1, 32 * scale as u32)];
        stage.overview(1);
        stage.settle();
        pictures.push(stage.bar(1, 32 * scale as u32));
        stage.overview(0);
        stage.settle();
        click_item(&stage);
        pictures.push(stage.bar(1, 32 * scale as u32));
        golden!("2H", &format!("item-{name}-{scale}"), Image::row(&pictures));
    }
}

/// The file says so while a title goes round, and it comes back with it.
#[test]
fn without_its_title_the_item_is_the_cover_and_the_bars() {
    let band = Band::new();
    let long = Track { title: LONG, ..song(band.folder()) };
    band.change(&Track { status: "Paused", ..long });
    let stage = band.open(Scene { outputs: &[SCREEN[0]], settings: DARK, ..Scene::default() });
    let first = title(&stage);
    band.change(&long);
    begins(&stage, &first);
    stage.follow(&format!("{DARK}\nnow-playing.show-title = false"));
    stage.settle();
    let all = theirs("bar-without-title");
    let at = |id: &str| all.iter().find(|(known, _)| known.starts_with(id)).unwrap().1;
    let [left, _, width, height] = row(&stage);
    let [x, _, wide, _] = at(".np-bar");
    let bar = stage.desk.capture(1);
    for id in [".np-thumb", ".np-wave"] {
        let [from, y, across, high] = at(id);
        let at = [left + width - wide + from - x, y, across, high];
        let found = drawn_in(&bar, [at[0] - 1, at[1] - 1, at[2] + 2, at[3] + 2], 1);
        assert!(found[0] >= 1 && found[0] + found[2] <= across + 1 && found[2] > 1, "{id}: {found:?} in {at:?}");
    }
    let before = part(&bar, [left, 0, width - wide, height], 1);
    assert!(before.bounds([255; 4]).is_none(), "something of the title is left");
    golden!("2H", "item-without-title", stage.bar(1, 32));
    click_item(&stage);
    assert!(is_open(&stage), "its button is where it is");
    click_item(&stage);
    stage.desk.control(&Command::Pointer { x: 300., y: 700. });
    std::fs::write(stage.folder().join("settings.toml"), DARK).unwrap();
    stage.desk.until("the title is back at its start", |_| title(&stage) == first);
    begins(&stage, &first);
}

/// The notch is from 270 to 370 here, and 5 beside it stay free. A long title needs more than is left after it.
#[test]
fn the_item_is_never_behind_the_notch() {
    let band = Band::new();
    let short = Track { title: "Dusk", ..song(band.folder()) };
    band.change(&short);
    let outputs = &["640x480*1+notch=100x32"];
    let plain = format!("{DARK}\nnow-playing.wrap-notch = false");
    let stage = band.open(Scene { outputs, settings: &plain, ..Scene::default() });
    let ink = |from: u32, to: u32| {
        let bar = stage.bar(1, 37);
        (0..37).flat_map(|y| (from..to).map(move |x| (x, y))).filter(|(x, y)| bar.at(*x, *y) != [0, 0, 0, 255]).count()
    };
    let (before, clear) = (ink(375, 520), ink(265, 375));
    assert!(before > 100 && clear == 0, "{before} {clear}");
    band.change(&Track { title: LONG, ..short });
    stage.rest(|_| ink(375, 520) != before);
    assert_eq!(ink(265, 375), 0, "it goes behind the notch");
    band.change(&short);
    stage.rest(|_| ink(375, 520) == before);
}

/// What plays takes some of the bar beside the notch, so fewer icons of apps have room there.
#[test]
fn icons_of_apps_keep_off_the_song_around_the_notch() {
    let band = Band::new();
    let settings =
        format!("{DARK}\nbar = {{ tray-max = 20, center = [\"now-playing\"], right = [\"tray\", \"status\"] }}");
    let machine = &["players=still", "bars=0.6,0.9,0.4,0.2,0.1,0.5", "tray=goes"];
    let outputs = &["640x480*1+notch=100x32"];
    let stage = band.open(Scene { outputs, settings: &settings, machine, ..Scene::default() });
    let song = || stage.bar(1, 32).part((200, 0, 215, 32));
    let before = song();
    let _apps: Vec<_> = (0..10)
        .map(|app| {
            let drawn = stage.drawn();
            let app = App::join(&band.bus.address, &format!("App {app}"), RED, true);
            stage.desk.until("the bar has the icon", |_| stage.drawn() != drawn);
            stage.settle();
            app
        })
        .collect();
    let bar = stage.bar(1, 32);
    let there = discs(&bar, 1, RED).len();
    assert!((1..10).contains(&there), "{there} icons");
    let is_red = |x: &u32| (0..3).all(|part| bar.at(*x, 16)[part].abs_diff(RED[part + 1]) < 12);
    let red = (0..640).filter(is_red).count();
    assert_eq!(red % there, 0, "an icon is cut off");
    assert!(song() == before, "an icon is on the song");
    golden!("shell", "tray-song", bar);
}

/// The panel of a 14-inch laptop with a notch.
const NOTCHED: &str = "3024x1964*2+notch=368x63";
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// The clock is divided beside the song. The dot comes after the time, and the banner and the list are under the notch.
#[test]
fn news_and_the_list_have_their_places_beside_the_song_around_the_notch() {
    let band = Band::new();
    let mail = notices::Bus::start();
    let environment = [&*format!("STAGE_SESSION_BUS={}", mail.address), "STAGE_BANNER=60000"];
    let scene = Scene { outputs: &[NOTCHED], settings: DARK, machine: &STILL, ..Scene::default() };
    let stage = band.open(Scene { environment: &environment, ..scene });
    let app = mail.app();
    let before = stage.bar(1, 74);
    notices::send(&app, "Mail", "Ana Prieto", "See you there!", &[], notices::Hints::new());
    let find = |role: Role, name: &str| {
        let report = stage.desk.report();
        let is_it = |surface: &&Surface| surface.role == u32::from(role) && surface.name == name;
        report.surfaces.iter().find(is_it).cloned().unwrap()
    };
    stage.desk.until("the banner opens", |_| find(Role::Banner, "banner").open);
    stage.settle();
    let middle = |surface: Surface| {
        let [x, _, width, _] = whole(surface.rect);
        x + width / 2
    };
    assert_eq!(middle(find(Role::Banner, "banner")), 756);
    let news = stage.bar(1, 74);
    let [x, _, width, height] = changed(&before, &news);
    assert_eq!((width, height), (16, 16), "only the dot is new");
    assert!(x > 897 * 2, "it is after the song");
    stage.desk.control(&Command::Toggle { name: "calendar".into() });
    stage.desk.until("the calendar opens", |_| find(Role::Popup, "calendar").open);
    stage.settle();
    assert_eq!(middle(find(Role::Popup, "calendar")), 756);
    golden!("2F", "clock-notch-song", Image::row(&[before, news, stage.bar(1, 74)]).part((900, 0, 7800, 74)));
}

/// By its key it opens for the display in use, which has no bar here.
#[test]
fn the_item_is_lit_while_the_panel_is_open_also_when_that_is_asked_for_on_another_display() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[0]; 2], settings: DARK, machine: &STILL, ..Scene::default() });
    stage.point(1512. + 300., 700.);
    let before = stage.bar(1, 32);
    stage.desk.control(&Command::Toggle { name: "now-playing".into() });
    stage.desk.until("the panel opens", |_| is_open(&stage));
    stage.settle();
    assert!(stage.bar(1, 32) != before);
    stage.key(ESCAPE);
    stage.settle();
    assert!(stage.bar(1, 32) == before);
}

/// The bar of the shell itself, with its button lit and pointed at, in larger text and around a notch.
#[test]
fn a_recording_has_the_bar_without_the_item() {
    let large = format!("{DARK}\naccessibility.large-text = true");
    for (output, settings, scale) in [(SCREEN[0], DARK, 1), (SCREEN[0], &*large, 1), (NOTCHED, LIGHT, 2)] {
        let band = Band::new();
        let stage = band.open(Scene { outputs: &[output], settings, machine: &STILL, ..Scene::default() });
        let desk = &stage.desk;
        desk.control(&Command::Settings { toml: settings.into() });
        stage.settle();
        let film = || opaque(crate::private::recorder(desk).next(desk));
        let (bare, local) = (film(), opaque(desk.capture(1)));

        let report = desk.report();
        let places = ["now-playing-cover", "now-playing-spectrum"]
            .map(|name| whole(items(&report).into_iter().find(|surface| surface.name == name).unwrap().rect));
        let larger = if settings == large { 1.25 } else { 1. };
        let around = (9. * larger + 3.) as i64;
        let from = places.iter().map(|[x, ..]| x - around).min().unwrap() * scale;
        let to = places.iter().map(|[x, _, wide, _]| x + wide + around).max().unwrap() * scale;
        let high = i64::from(local.height);
        for (x, y) in (0..i64::from(local.width)).flat_map(|x| (0..high).map(move |y| (x, y))) {
            let [column, row] = [x, y].map(|at| at as u32);
            if y < 30 * scale && (from + scale..to - scale).contains(&x) {
                assert_eq!(bare.at(column, row), bare.at(from as u32 + 1, row), "{settings}: {x}, {y}");
            } else if y > 40 * scale || x < from - scale || x > to + scale {
                assert_eq!(bare.at(column, row), local.at(column, row), "{settings}: {x}, {y}");
            }
        }

        let [x, y, wide, _] = places[1];
        stage.point((x + wide / 2) as f64, y as f64);
        stage.settle();
        assert!(opaque(desk.capture(1)) != local, "{settings}: pointed at");
        assert!(film() == bare, "{settings}: pointed at in a recording");
        stage.click(LEFT);
        stage.settle();
        stage.point(300., 700.);
        stage.settle();
        assert!(is_open(&stage));
        assert!(opaque(desk.capture(1)) != local && film() == bare, "{settings}: open");
    }
}

/// Where something of the item is in the extension's picture of a scene.
fn theirs_at(scene: &str, id: &str) -> Rect {
    theirs(scene).iter().find(|(known, _)| known.starts_with(id)).unwrap().1
}

fn hint(stage: &Stage) -> Image {
    // With the end of the bar, and round it as much as it slides through.
    part(&stage.desk.capture(1), [520, 37, 472, 46], 2)
}

fn near(ours: Rect, theirs: Rect, what: &str) {
    let is_near = ours.iter().zip(theirs).all(|(ours, theirs)| (ours - theirs).abs() <= 1);
    assert!(is_near, "{what} at {ours:?}, the extension's at {theirs:?}");
}

/// Where the pill under the notch is, about where the extension has it.
fn label(image: &Image, [x, _, wide, _]: Rect) -> Rect {
    let [left, top, across, high] = drawn_in(image, [x - 20, 39, wide + 40, 50], 2);
    [x - 20 + left / 2, 39 + top / 2, across / 2, high / 2]
}

const STILL: [&str; 2] = ["players=still", "bars=0.6,0.9,0.4,0.2,0.1,0.5"];

#[test]
fn around_the_notch_the_item_is_the_extensions() {
    let band = Band::new();
    let machine = &STILL;
    let stage = band.open(Scene { outputs: &[NOTCHED], settings: DARK, machine, ..Scene::default() });
    let find = |name: &str| {
        let report = stage.desk.report();
        whole(items(&report).into_iter().find(|surface| surface.name == name).unwrap().rect)
    };
    let bar = stage.bar(1, 74);
    golden!("2H", "notch-dark-2", bar.clone());
    beside("notch-dark-2", bar, shot("notch-dark-2").part((0, 0, 3024, 74)));
    near(find("now-playing-cover"), theirs_at("notch", ".np-thumb"), "the cover");
    near(find("now-playing-spectrum"), theirs_at("notch", ".np-wave"), "the bars");

    // Its button is all of it. The date and the time are beside that.
    let before = stage.desk.capture(1);
    stage.point(757., 18.);
    stage.settle();
    let now = stage.desk.capture(1);
    let is_other = |x: u32| now.at(x * 2, 36) != before.at(x * 2, 36);
    assert!(is_other(626) && is_other(757) && is_other(888) && !is_other(617) && !is_other(897));

    // The letters make it as wide as it is, and those of the extension are a little wider in the scale of its numbers.
    let theirs = theirs_at("notch-hint", ".dash-label");
    let mut ours = label(&now, theirs);
    assert!((ours[0] + ours[2] / 2 - 756).abs() <= 1, "{ours:?} is not in the middle");
    ours[2] = theirs[2];
    let hint = beside(
        "notch-hint-dark-2",
        part(&now, [520, 0, 472, 90], 2),
        part(&shot("notch-hint-dark-2"), [520, 0, 472, 90], 2),
    );
    near(ours, theirs, "the title under the notch");
    golden!("2H", "notch-hint-dark-2", hint);

    stage.click(LEFT);
    stage.settle();
    assert!(is_open(&stage));
    near(sheet(&stage), theirs_at("notch-panel", ".popup-menu-content"), "the panel");
    stage.point(300., 700.);
    stage.settle();
    let open = stage.desk.capture(1);
    beside(
        "notch-panel-dark-2",
        part(&open, [520, 0, 472, 320], 2),
        part(&shot("notch-panel-dark-2"), [520, 0, 472, 320], 2),
    );
    golden!("2H", "notch-panel-dark-2", part(&open, [520, 0, 472, 320], 2));

    // The panel does not go along to the other place of the item.
    let plain = format!("{DARK}\nnow-playing.wrap-notch = false");
    stage.follow(&plain);
    stage.settle();
    assert!(!is_open(&stage));
    let bar = stage.bar(1, 74);
    golden!("2H", "notch-not-wrapped", bar.clone());
    stage.follow(DARK);
    stage.settle();
    near(find("now-playing-cover"), theirs_at("notch", ".np-thumb"), "the cover again");
}

/// The bar of a display with a notch is black in every scheme, and what stands over it is light. Right to left it is mirrored.
#[test]
fn around_the_notch_it_is_light_on_black_and_mirrored_right_to_left() {
    let band = Band::new();
    let machine = &STILL;
    let right =
        format!("{LIGHT}\nbar = {{ center = [], right = [\"now-playing\", \"input\", \"status\", \"clock\"] }}");
    let scene = Scene { outputs: &[NOTCHED], settings: &right, machine, ..Scene::default() };
    let stage = band.open(scene);
    let bar = stage.bar(1, 74);
    assert_eq!(bar.at(2 * 500, 36), BLACK);
    golden!("2H", "notch-clock-right-light-2", bar);
    let band = Band::new();
    let language = "ar_EG.UTF-8";
    let stage = band.open(Scene { outputs: &[NOTCHED], settings: DARK, machine, language, ..Scene::default() });
    golden!("2H", "notch-rtl", stage.bar(1, 74));
}

#[test]
fn the_title_slides_out_from_under_the_notch_and_back() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[NOTCHED], settings: DARK, machine: &STILL, ..Scene::default() });
    let without = hint(&stage);
    let changes = |why: &str, from: &Image| stage.desk.until(why, |_| hint(&stage) != *from);
    stage.desk.control(&Command::Pointer { x: 757., y: 18. });
    changes("it comes", &without);
    let first = hint(&stage);
    stage.desk.advance(Duration::from_millis(100));
    let later = hint(&stage);
    assert!(later != first, "it slides");
    stage.desk.advance(Duration::from_millis(100));
    let out = hint(&stage);
    assert!(out != later, "it slides for longer than 100 ms");
    stage.desk.advance(Duration::from_millis(200));
    assert!(hint(&stage) == out, "it is out after 200 ms");
    stage.desk.control(&Command::Pointer { x: 300., y: 700. });
    changes("it goes", &out);
    stage.desk.advance(Duration::from_millis(150));
    assert!(hint(&stage) == without, "it is gone after 150 ms");
}

/// With reduced motion it is only there, however long it is.
#[test]
fn a_long_title_under_the_notch_goes_round_though_the_track_is_paused() {
    let band = Band::new();
    band.change(&Track { title: LONG, status: "Paused", ..song(band.folder()) });
    let reduced = format!("{DARK}\nmotion.reduced = true");
    let stage = band.open(Scene { outputs: &[NOTCHED], settings: &reduced, ..Scene::default() });
    let without = hint(&stage);
    stage.point(757., 18.);
    stage.settle();
    let out = hint(&stage);
    let theirs = theirs_at("notch-hint-long", ".dash-label");
    near(label(&stage.desk.capture(1), theirs), theirs, "a long title under the notch");
    golden!("2H", "notch-hint-long", out.clone());
    std::thread::sleep(Duration::from_millis(2300));
    stage.settle();
    assert!(hint(&stage) == out, "it goes round with reduced motion");

    std::fs::write(stage.folder().join("settings.toml"), DARK).unwrap();
    stage.desk.until("it goes round", |_| hint(&stage) != out);
    let drawn = || {
        let report = stage.desk.report();
        report.surfaces.iter().find(|surface| surface.name == "now-playing-hint").unwrap().commits
    };
    // The title waits at its start for 2 s of real time, so a busy machine can see it on its way again. One that does not go
    // back is there in no try.
    let is_at_its_start = |_| {
        stage.desk.control(&Command::Pointer { x: 300., y: 700. });
        // A busy machine needs seconds for one look, so more than a frame passes between two.
        stage.desk.until("it is gone", |_| {
            stage.desk.advance(Duration::from_millis(150));
            hint(&stage) == without
        });
        // Nothing is to be seen of it a little before it is in, and one that turns round on its way takes longer.
        stage.desk.advance(Duration::from_millis(150));
        let before = drawn();
        stage.desk.control(&Command::Pointer { x: 757., y: 18. });
        // To look at the picture until then would take most of the 2 s.
        stage.desk.until("it comes again", |_| drawn() != before);
        stage.desk.advance(Duration::from_millis(220));
        hint(&stage) == out
    };
    assert!((0..10).any(is_at_its_start), "it is not back at its start");
}

/// What is to be seen of the title.
fn title(stage: &Stage) -> Image {
    let [left, _, _, height] = row(stage);
    part(&stage.desk.capture(1), [left + 28, 0, 168, height], 1)
}

/// Waits until a title that is too long has begun its round. It rests in the time of the world and goes in that of the desk.
fn begins(stage: &Stage, first: &Image) {
    stage.desk.until("the title goes", |_| title(stage) != *first);
}

/// Waits longer than a title rests.
fn holds_still(stage: &Stage, first: &Image) {
    std::thread::sleep(Duration::from_millis(2300));
    stage.rest(|_| true);
    stage.desk.advance(Duration::from_millis(1000));
    assert!(title(stage) == *first, "it goes round");
}

#[test]
fn a_long_title_goes_round_while_something_plays() {
    let band = Band::new();
    let long = Track { title: LONG, ..song(band.folder()) };
    let paused = Track { status: "Paused", ..long };
    band.change(&paused);
    let stage = band.open(Scene { outputs: &[SCREEN[0]], ..Scene::default() });
    let first = title(&stage);
    golden!("2H", "long-title", first.clone());
    holds_still(&stage, &first);

    band.change(&long);
    begins(&stage, &first);
    stage.desk.advance(Duration::from_millis(3000));
    let away = title(&stage);
    beside("long-title-away", away.clone(), first.clone());
    let ink = |image: &Image, from: u32| {
        let behind = image.at(0, 0);
        let places = (0..image.height).flat_map(|y| (from..from + 12).map(move |x| (x, y)));
        places.map(|(x, y)| image.at(x, y)[0].abs_diff(behind[0])).max().unwrap()
    };
    assert!(ink(&away, 0) < 150 && ink(&away, 156) < 150 && ink(&away, 60) > 200, "both ends fade");

    // One that has begun goes on to its end after a pause, and then it stays.
    band.change(&paused);
    stage.desk.advance(Duration::from_millis(1000));
    std::thread::sleep(Duration::from_millis(500));
    let before = title(&stage);
    stage.desk.advance(Duration::from_millis(1000));
    assert!(title(&stage) != before, "the pause has stopped it");
    for _ in 0..40 {
        stage.desk.advance(Duration::from_millis(1000));
    }
    holds_still(&stage, &first);
}

#[test]
fn a_long_title_holds_still_with_reduced_motion_and_under_a_fullscreen_window() {
    let band = Band::new();
    let long = Track { title: LONG, ..song(band.folder()) };
    band.change(&long);
    let reduced = format!("{DARK}\nmotion.reduced = true");
    let stage = band.open(Scene { outputs: &[SCREEN[0]], settings: &reduced, ..Scene::default() });
    let first = title(&stage);
    holds_still(&stage, &first);

    let paused = Track { status: "Paused", ..long };
    band.change(&paused);
    let stage = band.open(Scene { outputs: &[SCREEN[0]], ..Scene::default() });
    band.change(&long);
    begins(&stage, &first);
    stage.windows[0].toplevel.set_fullscreen(None);
    stage.app.borrow_mut().sync();
    stage.settle();
    // It would go on to its end if it had not been stopped.
    band.change(&paused);
    stage.windows[0].toplevel.unset_fullscreen();
    stage.app.borrow_mut().sync();
    stage.settle();
    assert!(title(&stage) == first, "it went on where nobody saw it");
}

#[test]
fn every_button_tells_the_player() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[0]], ..Scene::default() });
    open_panel(&stage);
    click(&stage, 241, 223);
    assert_eq!(band.told(), "next");
    // The middle of the slider, which is the middle of the panel.
    click(&stage, 183, 155);
    assert_eq!(band.told(), "/track/1 113500000");
    // It is told once, where the button is let go.
    let [left, top, ..] = sheet(&stage);
    let to = |x: i64, y: i64| stage.point((left + x) as f64, (top + y) as f64);
    to(29, 155);
    stage.button(true);
    to(200, 155);
    to(900, 20);
    stage.button(false);
    assert_eq!(band.told(), "/track/1 227000000");
    for (x, y) in [(327, 77), (73, 223), (293, 223)] {
        click(&stage, x, y);
    }
    stage.desk.until("Kopuz has it", |_| {
        let kopuz = band.kopuz.0.lock().unwrap();
        !kopuz.favorites.contains(&format!("key of {}", PLAYING.title)) && !kopuz.shuffle && kopuz.repeat == 3
    });
    stage.point(300., 700.);
    let before = part(&stage.desk.capture(1), sheet(&stage), 1);
    click(&stage, 183, 223);
    stage.point(300., 700.);
    stage.settle();
    assert!(part(&stage.desk.capture(1), sheet(&stage), 1) != before, "the icon is that of a pause");
    assert!(is_open(&stage));
    click(&stage, 77, 77);
    assert!(!is_open(&stage));
    stage.starts("Cider");
}

/// Where the player was asked to go, in milliseconds.
#[track_caller]
fn asked(band: &Band) -> i64 {
    let told = band.told();
    (told.strip_prefix("/track/1 ").unwrap().parse::<i64>().unwrap() + 500) / 1000
}

#[test]
fn media_keys_reach_the_player_with_the_panel_closed() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[0]], ..Scene::default() });
    // Linux input codes for previous, play/pause, next, pause and stop.
    for (code, command) in [(165, "previous"), (164, "play-pause"), (163, "next"), (201, "pause"), (166, "stop")] {
        stage.key(code);
        assert_eq!(band.told(), command);
    }
    assert!(!is_open(&stage));
}

#[test]
fn keys_go_through_the_panel_as_in_the_extension() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[0]], focus: Some("focus-bar"), ..Scene::default() });
    // Past the workspaces and the clock.
    [TAB, TAB].into_iter().for_each(|code| stage.key(code));
    stage.key(DOWN);
    stage.settle();
    assert!(is_open(&stage));
    let picture = || part(&stage.desk.capture(1), sheet(&stage), 1);
    let mut pictures = vec![picture()];
    for code in [TAB, TAB] {
        stage.key(code);
        pictures.push(picture());
    }
    stage.key(RIGHT);
    assert_eq!(asked(&band), 112_700);
    stage.key(LEFT_KEY);
    assert_eq!(asked(&band), 89_300);
    stage.key(DOWN);
    stage.settle();
    pictures.push(picture());
    stage.key(RIGHT);
    stage.settle();
    pictures.push(picture());
    golden!("2H", "keys", Image::row(&pictures));
    stage.key(ENTER);
    assert_eq!(band.told(), "next");
    stage.key(ESCAPE);
    stage.settle();
    assert!(!is_open(&stage));
    stage.key(SPACE);
    stage.settle();
    assert!(is_open(&stage), "the bar does not have the keyboard again");
}

#[test]
fn all_of_it_goes_with_the_player() {
    let mut band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[0]], ..Scene::default() });
    let there = stage.bar(1, 32);
    open_panel(&stage);
    let (player, _) = band.players.remove("kopuz").unwrap();
    block_on(player.close()).unwrap();
    stage.settle();
    assert!(!is_open(&stage));
    let without = stage.bar(1, 32);
    let empty = Scene { outputs: &[SCREEN[0]], ..Scene::default() }.open();
    assert!(without == empty.bar(1, 32) && without != there);
    let song = song(band.folder());
    band.play("kopuz", &song);
    stage.settle();
    assert!(stage.bar(1, 32) == there);
}

/// Where each bar is in a picture of the item's end, 22 wide and as high as the bar of the shell.
fn bars(image: &Image, scale: i64) -> Vec<Rect> {
    let high = i64::from(image.height) / scale;
    (0..6).map(|bar| drawn_in(image, [bar * 4, 1, 2, high - 2], scale)).collect()
}

/// The end of the item.
fn end(stage: &Stage, scale: i64) -> Image {
    let [left, _, width, height] = row(stage);
    part(&stage.desk.capture(1), [left + width - 22, 0, 22, height], scale)
}

const BARS: [&str; 2] = ["players=still", "bars=0,0.25,0.5,0.75,1,0.5"];

#[test]
fn the_bars_are_as_high_as_what_is_heard() {
    let band = Band::new();
    for (name, settings, scale) in [("dark", DARK, 1), ("dark", DARK, 2), ("light", LIGHT, 1), ("light", LIGHT, 2)] {
        let stage = band.open(Scene { outputs: &[SCREEN[scale - 1]], settings, machine: &BARS, ..Scene::default() });
        let picture = end(&stage, scale as i64);
        if scale == 2 {
            let high: Vec<_> = bars(&picture, 2).iter().map(|[.., height]| *height).collect();
            assert_eq!(high, [4, 12, 20, 28, 36, 20], "2 for silence and 16 more for the loudest, at scale 2");
        }
        stage.overview(1);
        stage.settle();
        golden!("2H", &format!("bars-{name}-{scale}"), Image::row(&[picture, end(&stage, scale as i64)]));
    }

    // The last shell has hung up on the Kopuz of the first band.
    let band = Band::new();
    let stage = band.open(Scene { outputs: &[SCREEN[1]], machine: &BARS, ..Scene::default() });
    let up = end(&stage, 2);
    band.change(&Track { status: "Paused", ..song(band.folder()) });
    stage.settle();
    let dots = end(&stage, 2);
    assert!(bars(&dots, 2).iter().all(|[.., height]| *height == 4), "dots while it is paused");
    band.change(&song(band.folder()));
    stage.settle();
    assert!(end(&stage, 2) == up);
    let reduced = format!("{DARK}\nmotion.reduced = true");
    let stage = band.open(Scene { outputs: &[SCREEN[1]], settings: &reduced, machine: &BARS, ..Scene::default() });
    assert!(end(&stage, 2) == dots, "dots without motion");
}

/// A bar that comes to another display has the song of now, and not the one of when it was there last.
#[test]
fn a_bar_that_changes_displays_has_the_right_title_in_its_first_frame() {
    let band = Band::new();
    let dark = format!("{DARK}\nappearance.wallpaper = \"#203040\"\n");
    let outputs = &["1512x982"; 2];
    let stage = band.open(Scene { outputs, settings: &dark, windows: &[], machine: &BARS, ..Scene::default() });
    let primary = |display| {
        let toml = format!("{dark}[[display]]\nmodel = 'Headless {display}'\nprimary = true\n");
        stage.desk.control(&Command::Settings { toml });
    };
    let bars = || [1, 2].map(|display| stage.bar(display, 32));
    primary(1);
    stage.settle();
    // Behind it the workspaces of the two displays change places, so what is there without one moves.
    let is_there = |bar: &Image| bar.at(0, 0) == BLACK;
    let [here, _] = bars();
    primary(2);
    stage.settle();
    let [_, there] = bars();
    primary(1);
    stage.settle();

    let mut last = [here, there];
    // A shorter and a longer one, which begin at other places.
    for title in ["Tide", "Harbour Lights"] {
        // A display that is not seen gets ten frames a second, so the second of two comes too late for one of those.
        for title in ["Pier", title] {
            let before = bars();
            band.change(&Track { title, ..song(band.folder()) });
            stage.desk.until("the bar that is there has it", |_| bars() != before);
        }
        for (display, comes, goes) in [(2, 1, 0), (1, 0, 1)] {
            primary(display);
            let mut steps = (0..100).map(|_| {
                stage.desk.advance(Duration::from_millis(1));
                // The shell draws in real time.
                std::thread::sleep(Duration::from_millis(15));
                bars()
            });
            let first = steps.find(|bars| is_there(&bars[comes])).expect("it does not come");
            // Each display has its own time for a frame.
            stage.desk.frame();
            assert!(!is_there(&bars()[goes]), "{title} on {display}: the other bar is still there");
            stage.settle();
            let now = bars()[comes].clone();
            assert!(now != last[comes], "{title} on {display}: the old one stays");
            assert!(first[comes] == now, "{title} on {display}: it was not whole when it came");
            last[comes] = now;
        }
    }
}

/// Bars and covers move where the bar is, and hold still on a display without one, which has the picture of now as soon as
/// the bar comes to it.
#[test]
fn nothing_moves_on_a_display_without_a_bar() {
    let band = Band::new();
    let folder = band.folder().join("covers");
    keep_film(&folder);
    let covers = format!("covers={}", folder.display());
    let playing = Track { title: "Night Ferry", ..song(band.folder()) };
    let paused = Track { status: "Paused", ..playing };
    band.change(&paused);
    let machine = [BARS[0], BARS[1], &covers];
    let dark = format!("{DARK}\nappearance.wallpaper = \"#203040\"\n");
    let outputs = &[SCREEN[1]; 2];
    let stage = band.open(Scene { outputs, settings: &dark, windows: &[], machine: &machine, ..Scene::default() });
    let primary = |display| {
        let toml = format!("{dark}[[display]]\nmodel = 'Headless {display}'\nprimary = true\n");
        stage.desk.control(&Command::Settings { toml });
    };
    primary(1);
    stage.settle();
    let cover = small_cover(&stage);
    // The bar is black, and what is there without one is not.
    let shown = |display| {
        stage.desk.frame();
        let image = stage.desk.capture(display);
        (image.at(0, 0) == BLACK).then(|| number(&image, cover, 2)).flatten()
    };
    // The shell hears of it in its own time, and one picture may be on its way.
    let holds = |display| {
        let mut at = None;
        stage.desk.until("it is paused", |_| {
            at = shown(display);
            at.is_some()
                && (0..4).all(|_| {
                    std::thread::sleep(Duration::from_millis(150));
                    shown(display) == at
                })
        });
        at
    };
    let drawn = |name: &str| {
        let commits = stage.desk.report().commits;
        [1, 2].map(|display| commits.iter().filter(|(_, of, on)| of == name && *on == display).count())
    };

    // The other display has had the bar, and with it a picture of its own.
    primary(2);
    band.change(&playing);
    stage.desk.until("it moves on the second", |_| shown(2).is_some());
    band.change(&paused);
    let old = holds(2);
    primary(1);
    stage.desk.until("the bar is back on the first", |_| shown(1).is_some());
    stage.settle();

    stage.desk.control(&Command::Reset);
    band.change(&playing);
    let begin = std::time::Instant::now();
    while begin.elapsed() < Duration::from_secs(3) || shown(1) == old {
        stage.desk.frame();
        std::thread::sleep(Duration::from_millis(15));
    }
    band.change(&paused);
    let mut now = holds(1);
    while now == old {
        band.change(&playing);
        stage.desk.until("it goes on", |_| shown(1) != old);
        band.change(&paused);
        now = holds(1);
    }
    let [covers, bars] = ["now-playing-cover", EAR].map(drawn);
    println!("covers {covers:?}, bars {bars:?}");
    assert!(covers[0] > 10 && bars[0] > 1, "they move where the bar is: {covers:?} {bars:?}");
    budget!("2H", "hidden-display-commits", (covers[1] + bars[1]) as u32);

    primary(2);
    let mut steps = (0..100).map(|_| {
        stage.desk.advance(Duration::from_millis(1));
        // The shell draws in real time.
        std::thread::sleep(Duration::from_millis(15));
        shown(2)
    });
    let first = steps.find(Option::is_some).expect("it does not come");
    assert_eq!(first, now, "the first frame with the bar has {old:?} of before");
}

/// With the quiet before a measurement, longer than the 25 s that a call on the bus may take. The timer for that wakes a
/// thread once more though the answer has long come.
const ANSWERED: Duration = Duration::from_secs(16);

/// How long the main thread of a process has run.
fn processor(process: u32) -> Duration {
    let times = std::fs::read_to_string(format!("/proc/{process}/task/{process}/schedstat")).unwrap();
    Duration::from_nanos(times.split(' ').next().unwrap().parse().unwrap())
}

/// The shell that is shipped, with a player on its bus and PipeWire of the test's own.
#[test]
fn the_bars_move_with_the_sound_and_cost_nothing_while_they_are_still() {
    let bus = Bus::start();
    let track = Track { title: "Harbour Lights", ..PLAYING };
    let paused = Track { status: "Paused", ..track };
    let (player, _hears) = block_on(bus.play("music", paused));
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        std::env::set_var(listening::PORTS.0, listening::PORTS.1);
    }
    let costs::Real { desk, shell, folder: _folder } = costs::start(&[]);
    // With as many icons of apps as the bar has room for.
    let _icons: Vec<_> = (1..=5).map(|app| App::join(&bus.address, &format!("App {app}"), RED, true)).collect();
    desk.until("the bar has the icons", |_| discs(&crop(&desk.capture(1), 0, 32), 1, RED).len() == 5);
    let _server = listening::serve(desk.dir());
    let _app = listening::play(desk.dir(), "music", &["100", "400", "1200", "5000"]);
    let listens = || listening::node(desk.dir(), EAR).is_some();
    let dots = || {
        let report = desk.report();
        let bars = report.surfaces.iter().find(|surface| surface.name == EAR).unwrap();
        let [x, y, width, height] = whole(bars.rect);
        // As one that is drawn for the first time it is there a little later than the shell's bar.
        let drawn = drawn_in(&desk.capture(1), [x - 1, y - 1, width + 1, height + 2], 1);
        drawn[3] == 2
    };
    let is_there = |report: &Report| report.surfaces.iter().any(|s| s.name == EAR && s.picture.is_some());
    let begins = || {
        listening::until("it listens", listens);
        listening::link(desk.dir(), "music", &format!("{EAR}:input_MONO"));
        listening::until("the bars move", || !dots());
    };
    let ends = |why: &str| {
        listening::until(why, || !listens());
        listening::until(why, dots);
    };

    desk.until("the bars are drawn", is_there);
    std::thread::sleep(Duration::from_secs(1));
    assert!(!listens() && dots(), "it is paused");

    block_on(change(&player, track));
    begins();
    // What shows the player is drawn once for that, and the clock once a minute.
    std::thread::sleep(Duration::from_secs(1));
    costs::begin_a_minute();
    desk.control(&Command::Reset);
    let before = processor(shell);
    std::thread::sleep(Duration::from_secs(5));
    let busy = processor(shell) - before;
    let mut commits = BTreeMap::new();
    for (_, name, _) in desk.report().commits {
        *commits.entry(name).or_insert(0) += 1;
    }
    println!("{commits:?}");
    let bars = commits.remove(EAR).unwrap_or_default();
    assert!(bars > 25, "the bars were drawn {bars} times in 5 s");
    budget!("2H", "spectrum-commits", (bars as f64 / 5.).round() as u32);
    budget!("2H", "commits-beside-spectrum", commits.values().sum::<u32>());
    budget!("2H", "spectrum-processor", busy.as_secs_f64() * 1000. / 5.);

    let mut app = desk.connect();
    let window = app.window("org.example.Film", (400, 300), 0xff80_8080);
    window.toplevel.set_fullscreen(None);
    app.sync();
    listening::until("nobody sees them", || !listens());
    window.toplevel.unset_fullscreen();
    app.sync();
    begins();

    block_on(change(&player, paused));
    ends("a pause");
    std::thread::sleep(ANSWERED);
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("2H", "paused-wakeups", woken.values().sum::<u64>() as u32);
    assert!(dots());
}

/// The shell that is shipped, with a title that goes round in some seconds and the panel open until the lock comes.
#[test]
fn a_long_title_wakes_nobody_behind_the_lock_and_goes_on_after_it() {
    let bus = Bus::start();
    let title = "The Long Way Home from the Pier";
    let (_player, _hears) = block_on(bus.play("music", Track { title, ..PLAYING }));
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address) };
    let costs::Real { desk, shell, folder: _folder } = costs::start(&[]);
    let is_there = |report: &Report| rows(report).first().is_some_and(|row| row.picture.is_some());
    let [left, _, width, height] = whole(rows(&desk.until("the item is drawn", is_there))[0].rect);
    let look = || part(&desk.capture(1), [left + 28, 0, width - 58, height], 1);
    let goes = |why: &str| {
        let first = look();
        desk.until(why, |_| look() != first);
    };
    goes("the title goes round");
    desk.control(&Command::Pointer { x: (left + width - 11) as f64, y: 16. });
    for pressed in [true, false] {
        desk.control(&Command::Button { code: LEFT, pressed });
    }
    desk.until("the panel is open", |report| panel(report).is_some_and(|panel| panel.open));

    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Lock(true));
    let report = desk.report();
    assert!(report.locked.0 && !panel(&report).unwrap().open);
    std::thread::sleep(ANSWERED);
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("2H", "locked-wakeups", woken.values().sum::<u64>() as u32);
    desk.control(&Command::Lock(false));
    goes("it goes on");
}

/// The first frame after the lock shows the bar on its way in, so what has changed meanwhile has to be in it already.
#[test]
fn the_bar_comes_from_behind_a_long_lock_with_the_time_and_the_song_of_then() {
    let band = Band::new();
    let settings = "appearance.style = \"dark\"\nclock.seconds = true";
    let stage = band.open(Scene { settings, clock: "", ..Scene::default() });
    // Without the bars of the sound, which rest behind the lock and rise again after it.
    let look = || {
        let [left, top, width, height] = row(&stage);
        part(&stage.desk.capture(1), [left, top, width - 30, height], 1)
    };
    let old = look();
    let drawn = |role: Role| {
        let surfaces = stage.desk.report().surfaces;
        surfaces.iter().filter(|surface| surface.role == u32::from(role)).map(|surface| surface.commits).sum::<u64>()
    };
    stage.desk.control(&Command::LockProgram(vec!["true".into()]));
    stage.desk.control(&Command::Lock(true));
    // GPUI has a window that was hidden for 10 s wait until it is seen, unless it is told otherwise.
    std::thread::sleep(Duration::from_secs(12));
    let (bar, item) = (drawn(Role::Panel), drawn(Role::BarItem));
    band.change(&Track { title: "Night Ferry", ..song(band.folder()) });
    stage.settle();
    std::thread::sleep(Duration::from_secs(1));
    stage.settle();
    assert!(drawn(Role::Panel) > bar, "the clock stood still");
    assert!(drawn(Role::BarItem) > item, "the title stayed");
    stage.desk.control(&Command::Lock(false));
    stage.desk.frame();
    let first = look();
    assert!(first != old);
    stage.settle();
    let then = look();
    beside("after-the-lock", first.clone(), then.clone());
    assert!(first == then, "the item changed after the lock");
}

/// An album's cover that moves, of which each picture is a little lighter grey than the one before, with red above.
const FILM: &[u8] = include_bytes!("../../crates/dwerg-services/tests/steps.mp4");
/// The name of its file, for "Harbour Lights" by Marisol Vega.
const FILM_NAME: &str = "693ac0baa988c449bca520a9898c179b2b6eaf66.mp4";

/// Puts it where the shell finds it.
fn keep_film(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join(FILM_NAME), FILM).unwrap();
}

/// Which picture of the film is shown in a square, or none when that has something else.
fn number(image: &Image, [x, y, side, _]: Rect, scale: i64) -> Option<i64> {
    let middle = |from: i64| ((from + side / 2) * scale) as u32;
    let [red, green, blue, _] = image.at(middle(x), middle(y)).map(i64::from);
    ((red - green).abs() < 8 && (green - blue).abs() < 8 && green > 15).then_some((green - 20 + 4) / 8)
}

/// How many pixels it takes from the red to the grey below it.
fn softness(image: &Image, [x, y, side, _]: Rect, scale: i64) -> usize {
    let column = ((x + side / 2) * scale) as u32;
    let greens = (y * scale + 2..(y + side / 2) * scale).map(|y| i64::from(image.at(column, y as u32)[1]));
    let greens: Vec<_> = greens.collect();
    let grey = greens[greens.len() - 1];
    greens.iter().filter(|green| **green > grey / 8 && **green < grey - grey / 8).count()
}

/// Where the cover is in the bar.
fn small_cover(stage: &Stage) -> Rect {
    let at = row(stage);
    let [left, ..] = drawn_in(&stage.desk.capture(1), at, 2);
    [at[0] + (left + 1) / 2, 6, 20, 20]
}

/// And in the panel.
fn large_cover(stage: &Stage) -> Rect {
    let [left, top, ..] = sheet(stage);
    [left + 21, top + 21, 112, 112]
}

/// How often the cover in the bar was drawn.
fn cover_commits(desk: &Desk) -> u64 {
    let surfaces = desk.report().surfaces;
    surfaces.iter().find(|surface| surface.name == "now-playing-cover").unwrap().commits
}

/// Opens the panel or closes it while something moves, so that nothing comes to rest.
fn toggle_panel(stage: &Stage, bar: Rect) {
    stage.desk.control(&Command::Pointer { x: bar[0] as f64 + 10., y: 16. });
    for pressed in [true, false] {
        stage.desk.control(&Command::Button { code: LEFT, pressed });
    }
    for _ in 0..12 {
        stage.desk.advance(Duration::from_millis(100));
    }
}

/// With the bars at rest it wakes up by itself, and with bars that move it goes along with those.
#[test]
fn a_cover_moves_while_its_album_plays() {
    for bars in ["players=still", "players=live"] {
        let band = Band::new();
        let folder = band.folder().join("covers");
        keep_film(&folder);
        let covers = format!("covers={}", folder.display());
        let playing = Track { title: "Night Ferry", ..song(band.folder()) };
        let paused = Track { status: "Paused", ..playing };
        band.change(&paused);
        let machine = [bars, &covers];
        let stage = band.open(Scene { outputs: &[SCREEN[1]], settings: DARK, machine: &machine, ..Scene::default() });
        let bar = small_cover(&stage);
        let shown = || {
            stage.desk.frame();
            number(&stage.desk.capture(1), bar, 2)
        };
        let moves = |why: &str| {
            let first = shown();
            stage.desk.until(why, |_| shown().is_some_and(|now| Some(now) != first));
        };
        // The shell hears of it in its own time, and one picture may be on its way.
        let holds = |why: &str| {
            let mut at = None;
            stage.desk.until(why, |_| {
                at = shown();
                (0..4).all(|_| {
                    std::thread::sleep(Duration::from_millis(150));
                    shown() == at
                })
            });
            at
        };
        std::thread::sleep(Duration::from_millis(1700));
        assert_eq!(holds("it is paused"), None, "the still one is there until it moves");

        band.change(&playing);
        moves("it moves");
        let mut seen = Vec::new();
        stage.desk.until("it begins again after its end", |_| {
            let now = shown().unwrap();
            if seen.last() != Some(&now) {
                seen.push(now);
            }
            seen.len() > 4 && seen.windows(2).any(|two| two[1] < two[0])
        });

        // Opened while it is paused, the panel has one from the large video.
        band.change(&paused);
        let at = holds("it is paused");
        toggle_panel(&stage, bar);
        let large = large_cover(&stage);
        let sharp = |image: &Image| softness(image, large, 2) <= 4;
        stage.desk.until("the panel has the large one", |_| sharp(&stage.desk.capture(1)));
        let image = stage.desk.capture(1);
        assert_eq!((number(&image, large, 2), number(&image, bar, 2)), (at, at), "the same picture in both");
        band.change(&playing);
        moves("it goes on with the panel open");
        stage.desk.until("both show the same", |_| {
            let image = stage.desk.capture(1);
            let now = number(&image, large, 2);
            now.is_some() && now == number(&image, bar, 2)
        });
        toggle_panel(&stage, bar);
        assert!(!is_open(&stage));
        moves("it goes on in the bar");

        // The next track of the album does not interrupt it. One of another album does.
        band.change(&Track { title: "Moving Tide", ..playing });
        let begin = std::time::Instant::now();
        while begin.elapsed() < Duration::from_secs(2) {
            assert!(shown().is_some(), "it is the same album");
        }
        band.change(&Track { album: "Salt Road", ..playing });
        stage.desk.until("the still cover is back", |_| shown().is_none());
        let begin = std::time::Instant::now();
        band.change(&playing);
        stage.desk.until("it moves again", |_| shown().is_some());
        assert!(begin.elapsed() >= Duration::from_millis(1500), "a track that is skipped asks for nothing");

        std::fs::write(stage.folder().join("settings.toml"), format!("{DARK}\nmotion.reduced = true")).unwrap();
        assert!(holds("motion is reduced").is_some());
        std::fs::write(stage.folder().join("settings.toml"), DARK).unwrap();
        moves("it goes on with motion");
        stage.windows[0].toplevel.set_fullscreen(None);
        stage.app.borrow_mut().sync();
        let drawn = || cover_commits(&stage.desk);
        stage.desk.until("nobody sees it under a fullscreen window", |_| {
            let before = drawn();
            std::thread::sleep(Duration::from_millis(600));
            stage.desk.frame();
            drawn() == before
        });
        stage.windows[0].toplevel.unset_fullscreen();
        stage.app.borrow_mut().sync();
        moves("it goes on when it is seen again");
    }
}

/// The lookup is what finds a film that is kept as well, so one that is not shown was not looked for.
#[test]
fn a_cover_moves_only_while_that_is_turned_on() {
    let band = Band::new();
    let folder = band.folder().join("covers");
    keep_film(&folder);
    let covers = format!("covers={}", folder.display());
    band.change(&Track { title: "Night Ferry", ..song(band.folder()) });
    let off = format!("{DARK}\nnow-playing.moving-covers = false");
    let machine = ["players=still", &covers];
    let stage = band.open(Scene { outputs: &[SCREEN[1]], settings: &off, machine: &machine, ..Scene::default() });
    let bar = small_cover(&stage);
    let shown = || {
        stage.desk.frame();
        number(&stage.desk.capture(1), bar, 2)
    };
    let turn = |to: &str| std::fs::write(stage.folder().join("settings.toml"), to).unwrap();
    let stays_still = || {
        let begin = std::time::Instant::now();
        while begin.elapsed() < Duration::from_millis(2500) {
            assert_eq!(shown(), None, "it is off");
        }
    };
    stays_still();

    // It is turned off again while the lookup still waits.
    turn(DARK);
    std::thread::sleep(Duration::from_millis(700));
    turn(&off);
    stays_still();

    for _ in 0..2 {
        turn(DARK);
        stage.desk.until("it moves for the track that plays", |_| shown().is_some());
        turn(&off);
        stage.desk.until("the still cover is back", |_| shown().is_none());
        stays_still();
    }
}

/// The shell that is shipped, whose covers are in the user's folder for what can be made again.
#[test]
fn a_moving_cover_costs_nothing_while_it_holds_still() {
    let bus = Bus::start();
    keep_film(&bus.folder.path().join("dwerg/covers"));
    let track = Track { title: "Night Ferry", album: "Harbour Lights", ..PLAYING };
    let paused = Track { status: "Paused", ..track };
    let (player, _hears) = block_on(bus.play("music", track));
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        std::env::set_var("XDG_CACHE_HOME", bus.folder.path());
    }
    let costs::Real { desk, shell, folder: _folder } = costs::start(&[]);
    desk.until("the item is drawn", |report| rows(report).first().is_some_and(|row| row.picture.is_some()));
    let commits = || cover_commits(&desk);
    let first = commits();
    desk.until("the cover moves", |_| commits() > first + 10);
    costs::begin_a_minute();
    let before = commits();
    std::thread::sleep(Duration::from_secs(5));
    let drawn = commits() - before;
    assert!(drawn > 20, "the cover was drawn {drawn} times in 5 s");
    budget!("2H", "moving-cover-commits", (drawn as f64 / 5.).round() as u32);

    block_on(change(&player, paused));
    std::thread::sleep(ANSWERED);
    let woken = probe::wakeups_within_a_minute(&[shell]);
    println!("{woken:?}");
    budget!("2H", "moving-cover-paused-wakeups", woken.values().sum::<u64>() as u32);
}

/// What the machine says of its power, in the names of the two services.
struct Upower(bool);

#[interface(name = "org.freedesktop.UPower")]
impl Upower {
    #[zbus(property)]
    fn on_battery(&self) -> bool {
        self.0
    }
}

struct Profiles(&'static str);

#[interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Profiles {
    #[zbus(property)]
    fn active_profile(&self) -> String {
        self.0.into()
    }
}

#[test]
fn a_cover_holds_still_on_battery_with_the_power_saver_on() {
    let bus = Bus::start();
    keep_film(&bus.folder.path().join("dwerg/covers"));
    let track = Track { title: "Night Ferry", album: "Harbour Lights", ..PLAYING };
    let (_player, _hears) = block_on(bus.play("music", track));
    let of_battery = "/org/freedesktop/UPower";
    let of_profiles = "/org/freedesktop/UPower/PowerProfiles";
    let machine = zbus::connection::Builder::address(&*bus.address).unwrap();
    let machine =
        machine.serve_at(of_battery, Upower(true)).unwrap().serve_at(of_profiles, Profiles("balanced")).unwrap();
    let machine = machine.name("org.freedesktop.UPower").unwrap().name("org.freedesktop.UPower.PowerProfiles").unwrap();
    let machine = block_on(machine.build()).unwrap();
    let battery = |is_used| {
        let upower = block_on(machine.object_server().interface::<_, Upower>(of_battery)).unwrap();
        block_on(upower.get_mut()).0 = is_used;
    };
    let profile = |name| {
        block_on(async {
            let profiles = machine.object_server().interface::<_, Profiles>(of_profiles).await.unwrap();
            profiles.get_mut().await.0 = name;
            profiles.get().await.active_profile_changed(profiles.signal_emitter()).await.unwrap();
        });
    };
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address);
        std::env::set_var("XDG_CACHE_HOME", bus.folder.path());
    }
    let costs::Real { desk, folder: _folder, .. } = costs::start(&[]);
    desk.until("the item is drawn", |report| rows(report).first().is_some_and(|row| row.picture.is_some()));
    let in_a_second = || {
        let before = cover_commits(&desk);
        std::thread::sleep(Duration::from_secs(1));
        cover_commits(&desk) - before
    };
    let moves = |why: &str| desk.until(why, |_| in_a_second() > 5);
    let rests = |why: &str| desk.until(why, |_| in_a_second() == 0);
    moves("it moves on battery");
    profile("power-saver");
    rests("it holds still with the power saver on");
    battery(false);
    moves("it moves again when the machine is plugged in");
    battery(true);
    rests("it holds still when it is unplugged");
    profile("balanced");
    moves("it moves again without the power saver");
}

/// Nothing else happens after the bar has made room for it, so nothing else brings it out.
#[test]
fn the_item_comes_whenever_the_player_is_heard_of() {
    let bus = Bus::start();
    let (_player, _hears) = block_on(bus.play("music", Track { length: 0, ..PLAYING }));
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address) };
    for _ in 0..8 {
        let costs::Real { desk, .. } = costs::start(&[]);
        // Every surface begins with a pixel.
        let is_there = |item: &&&Surface| item.picture.is_some_and(|(width, _)| width > 1);
        desk.until("the item is drawn", |report| items(report).iter().filter(is_there).count() == 3);
    }
}

#[test]
fn fractional_song_pictures_keep_their_size() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &["1920x1200*1.5+notch=276x48"], ..Scene::default() });
    let [x, _, width, _] = row(&stage);
    stage.point((x + width - 11) as f64, 16.);
    stage.sized(&[
        (Role::BarItem, "now-playing"),
        (Role::BarItem, "now-playing-cover"),
        (Role::BarItem, "now-playing-spectrum"),
        (Role::BarItem, "now-playing-hint"),
    ]);
    open_panel(&stage);
    stage.sized(&[(Role::Popup, "now-playing")]);
}

#[test]
fn fractional_panel_ends_at_the_last_pixel_of_its_border() {
    let band = Band::new();
    let stage = band.open(Scene { outputs: &["1600x1000*1.25"], ..Scene::default() });
    open_panel(&stage);
    let [_, _, width, _] = panel(&stage.desk.report()).unwrap().rect.unwrap();
    // At 1.25 the panel's 366 points snap down to 457 pixels.
    assert!((width * 1.25 - 457.).abs() < 0.01, "{width}");
    stage.sized(&[(Role::Popup, "now-playing")]);
}
