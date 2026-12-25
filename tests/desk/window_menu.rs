//! The menu of a window, by the real shell.

use dwerg_comp::control::{Command, Report};
use dwerg_test::golden;

use crate::stage::*;

const SPACE: u32 = 57;
const SUPER: u32 = 125;

fn is_open(report: &Report) -> bool {
    report.surfaces.iter().any(|surface| surface.name == "window-menu" && surface.open)
}

fn open_by_key(stage: &Stage) {
    stage.desk.control(&Command::Key { code: ALT, pressed: true });
    stage.press(SPACE);
    stage.desk.control(&Command::Key { code: ALT, pressed: false });
    stage.rest(is_open);
    stage.settle();
}

fn state(stage: &Stage) -> [f64; 4] {
    stage.desk.report().places[0].1
}

#[test]
fn it_opens_at_the_window_and_does_what_its_rows_say() {
    let scene = Scene { outputs: &["960x640", "960x640"], windows: &["Notes"], ..Scene::default() };
    let stage = scene.open();
    let own = state(&stage);
    open_by_key(&stage);
    golden!("shell", "window-menu", stage.desk.capture(1));
    stage.key(ESCAPE);
    stage.settle();
    assert!(stage.desk.report().surfaces.iter().all(|surface| surface.name != "window-menu"), "it is made anew");

    open_by_key(&stage);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.settle();
    assert_eq!(state(&stage)[2], 960., "it is maximized");
    open_by_key(&stage);
    golden!("shell", "window-menu-maximized", stage.desk.capture(1));
    stage.key(DOWN);
    stage.key(ENTER);
    stage.settle();
    assert_eq!(state(&stage), own);

    // Its last row but one goes to the other display.
    open_by_key(&stage);
    stage.key(UP);
    stage.key(UP);
    stage.key(ENTER);
    stage.settle();
    assert!(state(&stage)[0] >= 960.);
}

#[test]
fn it_opens_under_the_pointer_and_a_press_outside_closes_it() {
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    let before = stage.desk.capture(1);
    let [left, top, ..] = state(&stage);
    stage.point(left + 200., top + 50.);
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.click(RIGHT_BUTTON);
    stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    stage.rest(is_open);
    stage.settle();
    let [x, y, ..] = changed(&before, &stage.desk.capture(1));
    assert!((x - (left as i64 + 200)).abs() <= 8 && (y - (top as i64 + 50)).abs() <= 8, "{x} {y}");
    stage.point(20., 600.);
    stage.click(LEFT);
    stage.settle();
    assert!(stage.desk.capture(1) == before);
}
