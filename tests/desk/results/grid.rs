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
fn the_grid_has_its_icons_in_its_first_frame() {
    for output in ["1280x960", "1920x1440*1.5", "2560x1920*2"] {
        for from in [0, 1] {
            let apps = &crate::dash::APPS;
            let stage = Scene { outputs: &[output], apps, windows: &[], ..Scene::default() }.open();
            // On no app, whose highlight would come after the frame it is under the pointer in.
            stage.point(640., 700.);
            stage.overview(from);
            stage.after_a_refresh();
            stage.desk.control(&Command::Hold { overview: Some(2.), workspace: None });
            stage.desk.advance(Duration::from_nanos(stage.desk.report().outputs[0].period));
            let first = stage.desk.capture(1);
            stage.rest(|_| true);
            assert!(first == stage.desk.capture(1), "something came later on {output} from view {from}");
        }
    }
}

#[test]
fn two_taps_of_super_and_the_last_page() {
    let stage = many("");
    stage.press(125);
    stage.desk.advance(Duration::from_millis(100));
    stage.press(125);
    stage.settle();
    stage.key(ENTER);
    stage.desk.control(&Command::Key { code: 29, pressed: true });
    stage.key(ENTER);
    stage.desk.control(&Command::Key { code: 29, pressed: false });
    assert!(!stage.started("Notebook 000"));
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
                    Touch::Down { finger: 1, x: 1590., y: 615. },
                    Touch::Move { finger: 1, x: 1490., y: 615. },
                    Touch::Move { finger: 1, x: 300., y: 615. },
                    Touch::Up { finger: 1 },
                ] {
                    stage.desk.control(&Command::Touch(touch));
                    stage.desk.advance(Duration::from_millis(30));
                }
            }
        }
        stage.settle();
        assert!(stage.desk.capture(1) != first, "{gesture}");
        assert!(!stage.started("Notebook 015"), "{gesture} started the tile");
        stage.key(RIGHT);
        stage.key(ENTER);
        assert!(
            stage.started("Notebook 024"),
            "{gesture}: {:?}",
            fs::read_dir(stage.folder()).unwrap().map(|file| file.unwrap().file_name()).collect::<Vec<_>>()
        );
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
    change_apps(&stage, dwerg_test::Role::GridPage, || {
        fs::write(&file, "[Desktop Entry]\nType=Application\nName=رسام\nIcon=missing-image\nExec=true\n").unwrap()
    });
    assert!(empty != stage.desk.capture(1));
    change_apps(&stage, dwerg_test::Role::GridPage, || fs::remove_file(file).unwrap());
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
    stage.point(1020., 301.);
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

#[test]
fn the_wheel_turns_the_page_over_the_dots_and_the_arrow() {
    let stage = many("motion.reduced = true");
    stage.overview(2);
    for (x, y) in [(960., 931.), (1896., 616.)] {
        stage.point(x, y);
        stage.desk.control(&Command::Wheel { x: 0, y: 120 });
        stage.rest(|_| true);
    }
    stage.key(109); // Page Down first gives the visible page a selection.
    stage.key(ENTER);
    stage.starts("Notebook 048");
}

#[test]
fn a_finger_taps_a_tile() {
    let stage = many("");
    stage.overview(2);
    for touch in [Touch::Down { finger: 1, x: 1590., y: 615. }, Touch::Up { finger: 1 }] {
        stage.desk.control(&Command::Touch(touch));
    }
    stage.starts("Notebook 015");
}

#[test]
fn a_full_row_with_more_under_it() {
    let names: Vec<_> = (0..20).map(|i| format!("Music Collection {i:02}")).collect();
    let apps: Vec<_> = names.iter().map(|name| (name.as_str(), "audio-x-generic")).collect();
    let stage = Scene { settings: "fonts.scale = 1.5", apps: &apps, ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "collection");
    for _ in 0..4 {
        stage.press(DOWN);
    }
    stage.settle();
    golden!("3C", "search-more", crop(&stage.desk.capture(1), 0, 454));
}

#[test]
fn four_hundred_apps_open_on_the_first_frame_and_turn_at_panel_speed() {
    use dwerg_test::Role;
    let names: Vec<_> = (0..400).map(|i| format!("Notebook {i:03}")).collect();
    let apps: Vec<_> = names.iter().map(|name| (name.as_str(), "x-office-document")).collect();
    let stage = Scene { apps: &apps, outputs: &["1920x1080@120"], windows: &[], ..Scene::default() }.open();
    stage.overview(1);
    let desk = &stage.desk;
    stage.after_a_refresh();
    desk.control(&Command::Reset);
    desk.control(&Command::Overview { view: 2 });
    let period = desk.report().outputs[0].period;
    desk.advance(Duration::from_nanos(period));
    let report = desk.report();
    let grid = u32::from(Role::GridPage);
    let first = report.frames.iter().position(|f| f.commits.iter().any(|(role, _)| *role == Some(grid)));
    assert!(report.surfaces.iter().any(|s| s.role == grid && s.picture.is_some()), "no page in the first frame");
    budget!("3C", "grid-open-frames", first.expect("the first page") as u32 + 1);
    stage.settle();
    stage.key(TAB);
    let pid = desk.report().shell.unwrap();
    // In the software renderer only the main thread builds the page. GPU work runs on other threads.
    let cpu = || {
        fs::read_to_string(format!("/proc/{pid}/schedstat"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let commits = || desk.report().surfaces.iter().find(|s| s.role == grid).unwrap().commits;
    let before = commits();
    let start = cpu();
    stage.press(109);
    for _ in 0..34 {
        desk.advance(Duration::from_nanos(period));
    }
    let cost = cpu() - start;
    let drawn = commits() - before;
    assert!(drawn >= 2, "the page did not move");
    let ms = cost as f64 / 1e6 / drawn as f64;
    println!("{drawn} grid commits at {ms:.3} ms each");
    budget!("3C", "grid-turn-ms", ms);
}
