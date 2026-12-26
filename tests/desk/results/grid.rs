//! The page below the workspace strip.
use super::*;

const ONLY_SCENE: &[&str] = &["XDG_DATA_DIRS=/nonexistent"];

fn many(settings: &str) -> Stage {
    let names: Vec<_> = (0..400).map(|i| format!("Notebook {i:03}")).collect();
    let apps: Vec<_> = names.iter().map(|name| (name.as_str(), "x-office-document")).collect();
    Scene { apps: &apps, environment: ONLY_SCENE, settings, windows: &[], ..Scene::default() }.open()
}

#[test]
fn the_dash_opens_the_grid_and_it_searches_too() {
    let stage = many("dock.pinned = []");
    stage.overview(1);
    stage.point(960., 1020.);
    stage.click(LEFT);
    let grid = stage.desk.capture(1);
    query(&stage, "book 007");
    assert!(grid != stage.desk.capture(1));
    stage.key(ESCAPE);
    assert!(grid == stage.desk.capture(1));
    stage.key(TAB);
    stage.key(RIGHT);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.starts("Notebook 009");
}

#[test]
fn two_taps_of_super_and_the_last_page() {
    let stage = many("");
    stage.press(125);
    stage.desk.advance(Duration::from_millis(100));
    stage.press(125);
    stage.settle();
    stage.key(107); // End
    stage.settle();
    stage.key(ENTER);
    stage.starts("Notebook 399");
}

#[test]
fn wheel_pad_and_finger_turn_a_page() {
    for gesture in ["wheel", "pad", "finger"] {
        let stage = many(if gesture == "wheel" { "motion.reduced = true" } else { "" });
        stage.overview(2);
        stage.point(900., 610.);
        let first = stage.desk.capture(1);
        match gesture {
            "wheel" => {
                stage.desk.control(&Command::Wheel { x: 0, y: 120 });
            }
            "pad" => {
                stage.desk.control(&Command::Fingers { x: 300., y: 0. });
                stage.desk.control(&Command::Fingers { x: 0., y: 0. });
            }
            _ => {
                for touch in [
                    Touch::Down { finger: 1, x: 1650., y: 700. },
                    Touch::Move { finger: 1, x: 1550., y: 700. },
                    Touch::Move { finger: 1, x: 300., y: 700. },
                    Touch::Up { finger: 1 },
                ] {
                    stage.desk.control(&Command::Touch(touch));
                    stage.desk.advance(Duration::from_millis(30));
                }
            }
        }
        stage.settle();
        assert!(stage.desk.capture(1) != first, "{gesture}");
        stage.key(ENTER);
        assert!(stage.started("Notebook 024"), "{gesture}");
    }
}

#[test]
fn empty_then_an_app_then_empty_again() {
    let stage = Scene {
        environment: ONLY_SCENE,
        windows: &[],
        outputs: &["960x640"],
        settings: "fonts.scale = 1.5",
        ..Scene::default()
    }
    .open();
    stage.overview(2);
    let empty = stage.desk.capture(1);
    stage.key(ENTER);
    assert!(empty == stage.desk.capture(1));
    let file = stage.folder().join("applications/Paint.desktop");
    fs::write(&file, "[Desktop Entry]\nType=Application\nName=رسام\nIcon=missing-image\nExec=true\n").unwrap();
    stage.rest(|_| true);
    assert!(empty != stage.desk.capture(1));
    fs::remove_file(file).unwrap();
    stage.rest(|_| true);
    assert!(empty == stage.desk.capture(1));
}

#[test]
fn a_page_of_apps() {
    let mut apps = crate::dash::APPS.to_vec();
    apps.extend([
        ("Calculator", "accessories-calculator"),
        ("Camera", "camera-photo"),
        ("Calendar", "x-office-calendar"),
        ("مكتبة", "missing-image"),
        ("Podcast Player for the Desktop", "audio-x-generic"),
    ]);
    for (scheme, scale, name) in [
        ("dark", 1, "grid-dark-1"),
        ("dark", 2, "grid-dark-2"),
        ("light", 1, "grid-light-1"),
        ("light", 2, "grid-light-2"),
    ] {
        let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
        let stage = Scene {
            outputs: &[&output],
            settings: &format!("appearance.style = \"{scheme}\""),
            apps: &apps,
            ..Scene::default()
        }
        .open();
        stage.overview(2);
        golden!("3C", name, crop(&stage.desk.capture(1), 286 * scale, 661 * scale));
    }
}

#[test]
fn more_matches_are_reached_from_the_count_under_the_row() {
    let stage = many("");
    stage.overview(1);
    query(&stage, "book");
    stage.point(1020., 337.);
    stage.click(LEFT);
    stage.key(ENTER);
    stage.starts("Notebook 006");
}

#[test]
fn the_grid_does_not_take_a_click_through_the_results() {
    let stage = many("");
    stage.overview(2);
    query(&stage, "no such notebook");
    stage.point(325., 435.);
    stage.click(LEFT);
    assert!(!stage.started("Notebook 000"));
    stage.overview(2);
    stage.click(LEFT);
    stage.starts("Notebook 000");
}
