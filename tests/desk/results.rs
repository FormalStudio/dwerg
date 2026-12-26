//! Starting an app from the overview.
use crate::stage::*;

#[test]
fn type_and_enter_starts_an_unpinned_app() {
    let stage = Scene { windows: &[], apps: &[("Notes", "accessories-text-editor")], ..Scene::default() }.open();
    stage.overview(1);
    stage.press(49); // N
    stage.press(24); // O
    stage.key(ENTER);
    stage.starts("Notes");
}

use dwerg_comp::control::{Command, Touch};
use dwerg_test::golden;

fn query(stage: &Stage, text: &str) {
    stage.desk.control(&Command::Compose { done: Some(text.into()), open: None });
    stage.rest(|_| true);
}

#[test]
fn the_selection_moves_and_the_next_search_remembers_the_choice() {
    let stage = Scene { apps: &[("Café", "folder"), ("Camera", "camera-photo")], ..Scene::default() }.open();
    stage.overview(1);
    let picker = stage.desk.capture(1);
    query(&stage, "ca");
    let found = stage.desk.capture(1);
    assert!(crop(&picker, 960, 120) == crop(&found, 960, 120));
    stage.key(TAB);
    assert!(stage.desk.capture(1) != found);
    stage.key(UP);
    assert!(stage.desk.capture(1) == found);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.starts("Camera");
    stage.overview(1);
    query(&stage, "ca");
    assert!(stage.desk.capture(1) != found);
    stage.key(ESCAPE);
    assert!(stage.desk.capture(1) == picker);
    query(&stage, "cafe");
    stage.key(ENTER);
    stage.starts("Café");
}

#[test]
fn an_open_window_is_raised_unless_another_was_asked_for() {
    let stage = Scene { apps: &[("Notes", "text-plain")], windows: &["Notes", "Files"], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "note");
    stage.key(ENTER);
    assert!(stage.desk.report().windows.last().is_some_and(|(_, id, _)| id == "org.example.Notes"));
    assert!(!stage.started("Notes"));
    stage.overview(1);
    query(&stage, "note");
    stage.desk.control(&Command::Key { code: 29, pressed: true });
    stage.press(ENTER);
    stage.desk.control(&Command::Key { code: 29, pressed: false });
    stage.starts("Notes");
}

#[test]
fn pointer_menu_and_another_window() {
    let stage = Scene { apps: &[("Paint", "image-x-generic")], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "pai");
    stage.point(960., 170.);
    stage.click(RIGHT_BUTTON);
    assert!(has_popup(&stage.desk.report()));
    stage.key(ESCAPE);
    stage.click(MIDDLE);
    stage.starts("Paint");
}

#[test]
fn a_finger_opens_the_result() {
    let stage = Scene { apps: &[("Paint", "image-x-generic")], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "pai");
    for touch in [Touch::Down { finger: 1, x: 960., y: 170. }, Touch::Up { finger: 1 }] {
        stage.desk.control(&Command::Touch(touch));
    }
    stage.starts("Paint");
}

#[test]
fn names_in_the_results() {
    let apps = [
        ("Camera", "camera-photo"),
        ("Calculator", "accessories-calculator"),
        ("Calendar", "x-office-calendar"),
        ("Scanner", "scanner"),
        ("Podcast Player for the Desktop", "audio-x-generic"),
        ("مكتبة", "missing-icon"),
    ];
    for (scheme, scale, name) in [
        ("dark", 1, "search-dark-1"),
        ("dark", 2, "search-dark-2"),
        ("light", 1, "search-light-1"),
        ("light", 2, "search-light-2"),
    ] {
        let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
        let stage = Scene {
            outputs: &[&output],
            settings: &format!("appearance.style = \"{scheme}\""),
            apps: &apps,
            ..Scene::default()
        }
        .open();
        stage.overview(1);
        query(&stage, "ca");
        golden!("3C", name, crop(&stage.desk.capture(1), 0, 344 * scale));
    }
}
