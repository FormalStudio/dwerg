//! The apps without a window, in a row of their own.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Child, Command as Program},
};

use async_io::block_on;

use super::{monitor::Monitor, *};

const APPS: &[(&str, &str)] = &[("Call", "folder"), ("Notes", "text-x-generic"), ("Radio", "")];
const CALL: &[(&str, &str)] =
    &[("app_id", "org.example.Call"), ("instance", "1"), ("message", "In a call with\nthree people")];
const NOTES: &[(&str, &str)] = &[("app_id", "org.example.Notes"), ("instance", "2")];
const RADIO: &[(&str, &str)] = &[("app_id", "org.example.Radio"), ("instance", "3"), ("message", "Plays")];
/// It has no desktop file, like a tool that is run in a terminal.
const TOOL: &[(&str, &str)] = &[("app_id", "org.example.Tool"), ("instance", "4")];

/// The row under four rows of tiles, and its middle.
const ROW: f64 = TILES + 4. * 60.;
const MIDDLE: f64 = ROW + 20.;
/// The first app in its menu.
const FIRST: f64 = ROW + 40. + 12. + 13. + 54. + 37. + 24.;
const HIGH: i64 = 396;

fn open(scene: Scene, apps: &[&[(&str, &str)]]) -> (Desk, Monitor) {
    let desk = Desk::open(Scene { apps: APPS, windows: &["Editor"], machine: &["background=goes"], ..scene }, laptop());
    let monitor = block_on(Monitor::start(&desk.machine.address, apps));
    desk.show();
    (desk, monitor)
}

/// Waits until the popup is as high as it is with so much more, which has to be whole pixels.
fn grows(desk: &Desk, more: i64) {
    desk.stage.desk.until("the popup is as high as that", |_| (rect(&desk.stage)[3] - HIGH - more).abs() <= 1);
    desk.stage.settle();
}

/// A process that stands for a sandbox of Flatpak's.
struct Sandbox(Child);

impl Sandbox {
    fn start(desk: &Desk, instance: &str) -> Self {
        let sandbox = Self(Program::new("sleep").arg("600").spawn().unwrap());
        let folder = desk.stage.desk.dir().join(".flatpak").join(instance);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("pid"), sandbox.0.id().to_string()).unwrap();
        sandbox
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// A `flatpak` that only writes down what it is asked for.
fn flatpak(desk: &Desk) -> PathBuf {
    let folder = desk.stage.desk.dir().join("bin");
    fs::create_dir_all(&folder).unwrap();
    let (program, asked) = (folder.join("flatpak"), folder.join("asked"));
    fs::write(&program, format!("#!/bin/sh\necho \"$@\" >> '{}'\n", asked.display())).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    asked
}

#[test]
fn the_apps_without_a_window_have_a_row_and_a_menu() {
    for (scheme, settings) in [("dark", DARK), ("light", LIGHT)] {
        for scale in [1, 2] {
            let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
            let scene = Scene { outputs: &[&output], settings, ..Scene::default() };
            let (desk, _monitor) = open(scene, &[RADIO, TOOL, CALL, NOTES]);
            grows(&desk, 52);
            let mut pictures = vec![desk.part(scale, 760)];
            desk.click(100., MIDDLE);
            assert_eq!(rect(&desk.stage)[3], HIGH + 52 + 12 + 80 + 37 + 3 * 48);
            pictures.push(desk.part(scale, 760));
            golden!("3B", &format!("background-{scheme}-{scale}"), Image::row(&pictures));
        }
    }
}

#[test]
fn from_the_right_and_at_one_and_a_half_the_row_looks_right() {
    let mut pictures = Vec::new();
    for (output, language) in [("2880x1620*1.5", "en_US.UTF-8"), ("2880x1620*1.5", "ar_EG.UTF-8")] {
        let (desk, _monitor) = open(Scene { outputs: &[output], language, ..Scene::default() }, &[CALL, NOTES]);
        grows(&desk, 52);
        desk.click(200., MIDDLE);
        let [x, y, width, _] = rect(&desk.stage).map(|side| side as f64);
        let [x, y, width, high] = [(x - 12.).max(0.), y - 12., width + 18., 700.].map(|side| (side * 1.5) as u32);
        pictures.push(desk.stage.desk.capture(1).part((x, y, width, high)));
    }
    golden!("3B", "background-one-and-a-half", Image::row(&pictures));
}

#[test]
fn an_app_that_is_ended_goes_and_one_that_stays_is_there_again() {
    let settings = format!("{DARK}\nmotion.reduced = true");
    let (desk, monitor) = open(Scene { settings: &settings, ..Scene::default() }, &[CALL]);
    grows(&desk, 52);
    let asked = flatpak(&desk);
    let runs = Sandbox::start(&desk, "1");
    desk.click(200., MIDDLE);
    let menu = 52 + 12 + 80 + 37 + 48;
    grows(&desk, menu);
    let quits = || desk.part(1, 700).part((330, 560, 60, 60));
    let before = quits();
    // It is on its way for five seconds, whatever the time of the desk.
    let [left, top, ..] = rect(&desk.stage).map(|side| side as f64);
    desk.stage.point(left + 343., top + FIRST);
    desk.stage.settle();
    let below = quits();
    desk.stage.click(LEFT);
    desk.stage.point(300., 700.);
    grows(&desk, menu + 37);
    assert!(!asked.exists(), "a normal quit must never force the app to quit");
    desk.click(150., FIRST + 42.);
    desk.stage.desk.until("Flatpak is asked", |_| fs::read_to_string(&asked).is_ok_and(|it| it == "kill 1\n"));
    desk.stage.desk.until("it is on its way", |_| ![&before, &below].contains(&&quits()));
    desk.stage.desk.until("it is there again", |_| quits() == before);

    drop(runs);
    desk.click(343., FIRST);
    // The portal has not told of it yet, and the row goes with its menu.
    grows(&desk, 0);
    block_on(monitor.tell(&[]));
    block_on(monitor.tell(&[RADIO]));
    grows(&desk, 52);
    desk.click(200., MIDDLE);
    desk.click(100., FIRST);
    desk.stage.desk.until("the popup is closed", |report| !quick(report).open);
    desk.stage.desk.until("the app is opened", |_| desk.stage.folder().join("Radio").exists());
}

#[test]
fn a_new_window_removes_force_quit_before_the_portal_catches_up() {
    let (desk, _monitor) = open(Scene { settings: UNTURNED, ..Scene::default() }, &[CALL]);
    let asked = flatpak(&desk);
    let _runs = Sandbox::start(&desk, "1");
    grows(&desk, 52);
    desk.click(200., MIDDLE);
    desk.click(343., FIRST);
    grows(&desk, 52 + 12 + 80 + 37 + 48 + 37);
    let window = &desk.stage.windows[0];
    window.toplevel.set_app_id("org.example.Call".into());
    window.surface.commit();
    desk.stage.app.borrow_mut().sync();
    grows(&desk, 0);
    assert!(!asked.exists());
}

#[test]
fn the_keyboard_goes_on_from_the_row_of_an_app_that_went() {
    let settings = format!("{DARK}\nmotion.reduced = true");
    let (desk, monitor) = open(Scene { settings: &settings, ..Scene::default() }, &[CALL, RADIO]);
    grows(&desk, 52);
    let menu = |apps: i64| grows(&desk, 52 + 12 + 80 + 37 + 48 * apps);
    desk.click(200., MIDDLE);
    menu(2);
    // It leaves the keyboard on what opened the menu.
    desk.stage.key(ESCAPE);
    grows(&desk, 52);
    desk.stage.key(ENTER);
    menu(2);
    for key in [DOWN, RIGHT] {
        desk.stage.key(key);
    }
    block_on(monitor.tell(&[RADIO]));
    menu(1);
    desk.stage.key(DOWN);
    desk.stage.key(ENTER);
    desk.stage.desk.until("the other one is opened", |_| desk.stage.folder().join("Radio").exists());
}
