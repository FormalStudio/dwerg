//! The layouts as the real shell shows them.

use super::*;
use crate::stage::{Scene, Stage};

const SUPER: u32 = 125;
const T: u32 = 20;

fn held(style: &str) -> Stage {
    let settings = format!("appearance.style = \"{style}\"");
    let stage = Scene { outputs: &["960x640"], settings: &settings, ..Scene::default() }.open();
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.key(T);
    stage.settle();
    stage
}

#[test]
fn the_layouts_in_light() {
    golden!("2S", "layouts-light", held("light").desk.capture(1));
}

#[test]
fn the_layouts_in_dark() {
    golden!("2S", "layouts-dark", held("dark").desk.capture(1));
}

#[test]
fn a_click_on_a_layout_chooses_it_and_the_next_time_it_goes_on_from_there() {
    let stage = held("light");
    let is_open = || stage.desk.report().surfaces.iter().any(|s| s.name == "window-layout" && s.open);
    assert!(is_open());
    // The last one, over which the window is then as wide as the screen.
    stage.point(590., 320.);
    stage.click(LEFT);
    assert!(!is_open());
    stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    stage.settle();
    assert_eq!(place(&stage.desk, 1), [0., 32., 960., 608.]);
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.key(T);
    stage.settle();
    golden!("2S", "layouts-again", stage.desk.capture(1));
}
