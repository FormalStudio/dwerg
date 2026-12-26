//! The ways to use the displays as the real shell shows them.

use dwerg_comp::control::Command;
use dwerg_test::golden;

use super::SUPER;
use crate::stage::{LEFT, Scene, Stage};

const P: u32 = 25;
const PANEL: &str = "960x640+notch=120x20";

fn held(scene: Scene<'_>) -> Stage {
    let stage = Scene { outputs: &["960x640", "640x480"], ..scene }.open();
    hold(&stage);
    stage
}

fn hold(stage: &Stage) {
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.key(P);
    stage.settle();
}

#[test]
fn the_ways_in_light() {
    let stage = held(Scene { settings: "appearance.style = \"light\"", ..Scene::default() });
    golden!("2C", "displays-light", stage.desk.capture(1));
}

#[test]
fn the_ways_in_dark() {
    golden!("2C", "displays-dark", held(Scene::default()).desk.capture(1));
}

#[test]
fn the_ways_with_large_text() {
    let settings = "appearance.style = \"dark\"\nfonts.scale = 1.5";
    golden!("2C", "displays-large", held(Scene { settings, ..Scene::default() }).desk.capture(1));
}

#[test]
fn the_ways_from_the_right() {
    let stage = held(Scene { language: "ar_EG.UTF-8", ..Scene::default() });
    golden!("2C", "displays-rtl", stage.desk.capture(1));
}

#[test]
fn the_ways_of_a_laptop() {
    let stage = Scene { outputs: &[PANEL, "640x480"], ..Scene::default() }.open();
    hold(&stage);
    golden!("2C", "displays-laptop", stage.desk.capture(1));
}

#[test]
fn the_ways_on_a_display_that_is_too_small_for_them() {
    let settings = "appearance.style = \"dark\"\nfonts.scale = 1.5";
    let stage = Scene { outputs: &["640x480", "640x480"], settings, ..Scene::default() }.open();
    hold(&stage);
    golden!("2C", "displays-small", stage.desk.capture(1));
}

#[test]
fn a_click_on_a_way_chooses_it() {
    let stage = held(Scene::default());
    let surface = || stage.desk.report().surfaces.into_iter().find(|s| s.name == "displays").unwrap();
    let [x, y, _, height] = surface().rect.unwrap();
    // The first one, while the third is selected.
    stage.point(x + 60., y + height / 2.);
    stage.click(LEFT);
    assert!(!surface().open);
    stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    stage.settle();
    let report = stage.desk.report();
    assert_eq!(report.outputs.iter().map(|output| output.number).collect::<Vec<_>>(), [1]);
    assert!(report.offers.iter().all(|offer| offer.mode.is_some()), "both show the same");
}

#[test]
fn fractional_display_choices_keep_their_size() {
    for first in ["1920x1200*1.5", "960x720*1.5"] {
        let stage = Scene { outputs: &[first, "960x640"], ..Scene::default() }.open();
        hold(&stage);
        stage.sized(&[(dwerg_test::Role::Switcher, "displays")]);
    }
}

#[test]
fn the_last_size_wins_even_before_the_first_answer() {
    let picture = |environment: &[&str]| {
        let stage = held(Scene { environment, ..Scene::default() });
        let report = stage.desk.report();
        let row = report.surfaces.iter().find(|s| s.name == "displays").unwrap();
        assert!(row.open);
        (row.picture.unwrap(), row.size_requests)
    };
    let (usual, _) = picture(&[]);
    let (back, requests) = picture(&["STAGE_RESIZE_TWICE=1"]);
    assert_eq!(usual, back);
    assert_eq!(requests, 3);
}
