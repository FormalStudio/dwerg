//! The layouts as the real shell shows them.

use super::*;
use crate::stage::Scene;

const SUPER: u32 = 125;
const T: u32 = 20;

#[test]
fn how_the_layouts_look_and_what_a_click_on_one_does() {
    for (style, picture) in [("light", "layouts-light"), ("dark", "layouts-dark")] {
        let settings = format!("appearance.style = \"{style}\"");
        let stage = Scene { outputs: &["960x640"], settings: &settings, ..Scene::default() }.open();
        stage.desk.control(&Command::Key { code: SUPER, pressed: true });
        stage.key(T);
        stage.point(300., 100.);
        golden!("2S", picture, stage.desk.capture(1));
        stage.point(590., 320.);
        stage.click(LEFT);
        stage.desk.control(&Command::Key { code: SUPER, pressed: false });
        stage.settle();
        let report = stage.desk.report();
        assert!(!report.surfaces.iter().any(|surface| surface.name == "window-layout" && surface.open), "{style}");
        // A second time it is there already, and shows the one after the last.
        stage.desk.control(&Command::Key { code: SUPER, pressed: true });
        stage.key(T);
        if style == "light" {
            golden!("2S", "layouts-again", stage.desk.capture(1));
        }
    }
}
