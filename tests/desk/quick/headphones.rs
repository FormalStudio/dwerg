//! Exercise the real Bluetooth menu and its expanded panel without a Bluetooth socket.

use super::*;

fn preview(desk: &Desk, name: &str) {
    if let Some(dir) = std::env::var_os("DWERG_HEADPHONE_SHOTS") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = desk.part(1, rect(&desk.stage)[3] + 24);
        image::RgbaImage::from_raw(image.width, image.height, image.pixels)
            .unwrap()
            .save(dir.join(format!("{name}.png")))
            .unwrap();
    }
}

// A single dispatch followed by one settle. Desk::click waits through four independent settles.
fn choose(desk: &Desk, x: f64, y: f64) {
    let [left, top, ..] = rect(&desk.stage);
    let driver = &desk.stage.desk;
    driver.control(&Command::Pointer { x: left as f64 + x, y: top as f64 + y });
    for pressed in [true, false] {
        driver.control(&Command::Button { code: LEFT, pressed });
    }
    driver.control(&Command::Pointer { x: 300., y: 700. });
    desk.stage.settle();
}

fn panel(log: &std::path::Path, worn: bool, rtl: bool) -> Desk {
    let path = format!("STAGE_HEADPHONES={}", log.display());
    let mut environment = vec![path.as_str()];
    if !worn {
        environment.push("STAGE_BUDS_OUT=1");
    }
    let config = if rtl { "appearance.style = \"light\"\nmotion.reduced = true" } else { UNTURNED };
    let mut scene = Scene { settings: config, apps: SETTINGS, environment: &environment, ..Scene::default() };
    if rtl {
        scene.language = "ar_EG.UTF-8";
    }
    let desk = Desk::open(scene, Fake::start());
    desk.show();
    if rtl {
        choose(&desk, 226., TILES + 24.);
    } else {
        choose(&desk, 176., TILES + 24.);
    }
    desk
}

const DEVICE: f64 = TILES + 48. + 12. + 13. + 54.;
const SWITCH: f64 = 19. + 38. + 12. + 124. + 12. + 36. + 18. + 28.;

#[test]
fn the_buds_open_in_place_and_only_disconnect_on_request() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let desk = panel(&log, true, false);
    preview(&desk, "list");
    let list = rect(&desk.stage)[3];
    choose(&desk, 90., DEVICE + 52. + 26.);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "Transparency");
    choose(&desk, 140., DEVICE + 26.);
    assert_eq!(rect(&desk.stage)[3], 413);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "Transparency");
    preview(&desk, "panel");
    let before = desk.part(1, 430);
    choose(&desk, 320., SWITCH);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "Cancelling");
    assert!(desk.part(1, 430) != before);
    desk.stage.key(ESCAPE);
    desk.stage.settle();
    assert_eq!(rect(&desk.stage)[3], list);
    choose(&desk, 140., DEVICE + 26.);
    choose(&desk, 200., 375.);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "disconnect");
    assert!(quick(&desk.stage.desk.report()).open);
}

#[test]
fn the_switch_is_unavailable_when_both_buds_are_out() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let desk = panel(&log, false, false);
    let list = rect(&desk.stage)[3];
    choose(&desk, 90., DEVICE + 52. + 26.);
    assert_eq!(rect(&desk.stage)[3], list);
    assert!(!log.exists());
    choose(&desk, 140., DEVICE + 26.);
    assert_eq!(rect(&desk.stage)[3], 442);
    preview(&desk, "out");
    choose(&desk, 320., SWITCH);
    assert!(!log.exists());
    choose(&desk, 38., 38.);
    assert!(rect(&desk.stage)[3] != 442);
}

#[test]
fn the_rightmost_mode_is_transparency_in_a_right_to_left_popup() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let desk = panel(&log, true, true);
    choose(&desk, 260., DEVICE + 26.);
    assert_eq!(rect(&desk.stage)[3], 413);
    preview(&desk, "rtl");
    choose(&desk, 320., SWITCH);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "Transparency");
}

#[test]
fn a_drag_changes_the_noise_mode_only_on_release() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let desk = panel(&log, true, false);
    choose(&desk, 140., DEVICE + 26.);
    let [x, y, ..] = rect(&desk.stage);
    desk.stage.point(x as f64 + 200., y as f64 + SWITCH);
    desk.stage.button(true);
    desk.stage.point(x as f64 + 320., y as f64 + SWITCH);
    desk.stage.settle();
    assert!(!log.exists());
    desk.stage.button(false);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "Cancelling");
}

#[test]
fn the_headset_has_its_own_button_beside_quick_settings() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let path = format!("STAGE_HEADPHONES={}", log.display());
    let scene = Scene {
        settings: "motion.reduced = true\nquick-settings.tiles = ['wi-fi']\nbar.left = ['tray', 'status']\nbar.center = []\nbar.right = []",
        apps: SETTINGS,
        environment: &[&path],
        ..Scene::default()
    };
    let desk = Desk::open(scene, Fake::start());
    let stage = &desk.stage;
    stage.point(22., 12.);
    stage.click(LEFT);
    stage.desk.until("the headset opens from its own button", |report| quick(report).open);
    stage.settle();
    assert_eq!(rect(stage)[3], 413);
    stage.point(96., 12.);
    stage.settle();
    assert!(quick(&stage.desk.report()).open);
    assert_ne!(rect(stage)[3], 413);
    stage.point(22., 12.);
    stage.settle();
    assert_eq!(rect(stage)[3], 413);
    assert!(!log.exists());
    stage.desk.control(&Command::Wheel { x: 0, y: 120 });
    stage.settle();
    let first = std::fs::read_to_string(&log).unwrap();
    assert_ne!(first, "Adaptive");
    stage.desk.control(&Command::Wheel { x: 0, y: -120 });
    stage.settle();
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "Adaptive");
    for _ in 0..2 {
        stage.desk.control(&Command::Wheel { x: 0, y: 120 });
    }
    stage.settle();
    let second = std::fs::read_to_string(&log).unwrap();
    assert_ne!(second, first);
    assert_ne!(second, "Adaptive");
    stage.key(ESCAPE);
    stage.settle();
    let closed = rect(stage)[3];
    for key in [TAB, RIGHT, RIGHT, RIGHT, ENTER] {
        stage.key(key);
    }
    stage.settle();
    assert!(quick(&stage.desk.report()).open && rect(stage)[3] > closed);
}
