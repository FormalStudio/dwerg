//! The layouts as the real shell shows them.

use super::*;
use crate::stage::{DOWN, ENTER, Scene, Stage, UP};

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
fn the_layouts_from_the_right() {
    let stage = Scene { outputs: &["960x640"], language: "ar_EG.UTF-8", ..Scene::default() }.open();
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.key(T);
    stage.settle();
    golden!("2S", "layouts-rtl", stage.desk.capture(1));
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

/// The compositor follows the file that the shell writes.
#[test]
fn a_choice_is_written_into_the_users_file_and_a_hand_there_has_the_last_word() {
    const OWN: &str = "# Mine\n[workspaces]\ncount = 3 # three\n";
    let stage = Scene { outputs: &["960x640"], settings: OWN, ..Scene::default() }.open();
    let file = stage.folder().join("settings.toml");
    std::os::unix::fs::symlink(&file, stage.desk.dir().join("settings.toml")).unwrap();
    let layout = || stage.desk.report().layouts.first().map(|(_, layout)| layout.clone()).unwrap();
    let is = |name: &str| stage.desk.until("the workspace has the layout", |_| layout() == name);
    let said = |name: &str| stage.desk.until("the file says it", |_| stage.settings().contains(&format!("{name:?}")));
    stage.desk.until("there are three workspaces", |report| report.layouts.len() == 3);
    let choose = |times: usize| {
        stage.desk.control(&Command::Key { code: SUPER, pressed: true });
        (0..times).for_each(|_| stage.press(T));
        stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    };
    let table = |name: &str| format!("{OWN}\n[[workspaces.layout]]\nlayout = \"{name}\"\nworkspace = 1\n");
    choose(1);
    said("dwindle");
    assert_eq!((layout().as_str(), stage.settings()), ("dwindle", table("dwindle")));
    // One after the other, faster than a file is written.
    choose(1);
    choose(1);
    said("free");
    assert_eq!((layout().as_str(), stage.settings()), ("free", table("free")));

    // The fourth workspace is there once the compositor has read as far as the last choice.
    let by_hand = |name: &str| std::fs::write(&file, table(name).replace("count = 3", "count = 4")).unwrap();
    by_hand("free");
    stage.desk.until("there are four workspaces", |report| report.layouts.len() == 4);
    by_hand("scrolling");
    is("scrolling");
    let text = stage.settings();
    // Nobody can write this one, and the choice counts all the same.
    let mut locked = std::fs::metadata(&file).unwrap().permissions();
    locked.set_readonly(true);
    std::fs::set_permissions(&file, locked).unwrap();
    choose(1);
    is("free");
    stage.settle();
    assert_eq!((layout().as_str(), stage.settings()), ("free", text));
}

#[test]
fn the_menu_of_the_desktop_has_the_layouts_and_that_of_the_display() {
    const RIGHT: u32 = 0x111;
    let scene = Scene { outputs: &["960x640"], windows: &["Notes"], ..Scene::default() };
    let stage = scene.open();
    let is_open = || stage.desk.report().surfaces.iter().any(|s| s.name == "desktop-menu" && s.open);
    let layout = || stage.desk.report().layouts[0].1.clone();
    let open = |x: f64, y: f64| {
        stage.point(x, y);
        stage.click(RIGHT);
        stage.settle();
    };
    // On a window the button is the app's, and the left one on the desktop is nobody's.
    let [x, y, width, height] = place(&stage.desk, 1);
    open(x + width / 2., y + height / 2.);
    assert!(!is_open());
    stage.point(20., 620.);
    stage.click(LEFT);
    stage.settle();
    assert!(!is_open());

    open(40., 60.);
    assert!(is_open());
    golden!("2S", "desktop-menu", stage.desk.capture(1));
    // From "Free", past "Split".
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.settle();
    assert_eq!((is_open(), layout().as_str()), (false, "scrolling"));

    stage.overview(1);
    open(20., 300.);
    assert!(!is_open());
    stage.overview(0);
    // The window has all of the desktop now, up to the bar.
    stage.desk.control(&Command::Settings { toml: "tiling.outer-gap = 40".into() });
    stage.settle();
    open(10., 620.);
    golden!("2S", "desktop-menu-own", stage.desk.capture(1));
    stage.key(UP);
    stage.key(ENTER);
    stage.settle();
    assert_eq!((is_open(), layout().as_str()), (false, "free"));
}

/// In the overview it is that of the workspace under the pointer, also when another one is in front.
#[test]
fn a_workspace_in_the_overview_has_the_menu_of_the_desktop() {
    const RIGHT: u32 = 0x111;
    let scene = Scene { outputs: &["960x640"], windows: &["Notes"], ..Scene::default() };
    let stage = scene.open();
    let is_open = || stage.desk.report().surfaces.iter().any(|s| s.name == "desktop-menu" && s.open);
    let layouts = || stage.desk.report().layouts.into_iter().map(|(_, layout)| layout).collect::<Vec<_>>();
    assert_eq!(layouts(), ["free", "free"]);
    stage.overview(1);
    // The second one looks in at the right.
    stage.point(950., 300.);
    stage.click(RIGHT);
    stage.settle();
    assert!(is_open());
    golden!("2S", "desktop-menu-overview", stage.desk.capture(1));
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.settle();
    assert!(!is_open());
    assert_eq!(layouts(), ["free", "scrolling"]);
    // It is still the overview, with the first in front.
    stage.point(200., 300.);
    stage.click(RIGHT);
    stage.settle();
    assert!(is_open());
    stage.key(DOWN);
    stage.key(ENTER);
    stage.settle();
    assert_eq!(layouts(), ["dwindle", "scrolling"]);
}

#[test]
fn the_menu_of_the_desktop_in_light() {
    let scene = Scene { outputs: &["960x640"], settings: "appearance.style = \"light\"", ..Scene::default() };
    let stage = scene.open();
    stage.point(40., 60.);
    stage.click(0x111);
    stage.settle();
    golden!("2S", "desktop-menu-light", stage.desk.capture(1));
    // It goes with the settings while it is open.
    let own = "workspaces.count = 2\nworkspaces.layout = [{ workspace = 1, layout = 'scrolling' }]";
    stage.desk.control(&Command::Settings { toml: own.into() });
    stage.settle();
    golden!("2S", "desktop-menu-changed", stage.desk.capture(1));
}
