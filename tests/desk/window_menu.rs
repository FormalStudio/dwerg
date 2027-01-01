//! The menu of a window, by the real shell.

use dwerg_comp::control::{Command, Level, Report};
use dwerg_test::golden;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;

use crate::stage::*;

const SPACE: u32 = 57;
const SUPER: u32 = 125;
const PREVIOUS: u32 = 104;
const NEXT: u32 = 109;
/// `KEY_2`. Only a number leads to a workspace without a window.
const TWO: u32 = 3;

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
    let stage = Scene { outputs: &["960x800"], ..Scene::default() }.open();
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

#[test]
fn it_goes_with_its_window() {
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    let own = state(&stage);
    open_by_key(&stage);
    stage.key(DOWN);
    stage.windows[0].toplevel.set_maximized();
    stage.app.borrow_mut().sync();
    stage.settle();
    assert_eq!(state(&stage)[2], 960.);
    stage.key(ENTER);
    stage.settle();
    assert_eq!(state(&stage), own, "the row says and does the other thing by now");

    // There and back while it is open.
    open_by_key(&stage);
    stage.key(DOWN);
    for go in [XdgToplevel::set_maximized, XdgToplevel::unset_maximized] {
        go(&stage.windows[0].toplevel);
        stage.app.borrow_mut().sync();
        stage.settle();
    }
    stage.key(ENTER);
    stage.settle();
    assert_eq!(state(&stage)[2], 960.);
    stage.windows[0].toplevel.unset_maximized();
    stage.app.borrow_mut().sync();
    stage.settle();

    open_by_key(&stage);
    let _other = stage.app.borrow_mut().window("org.example.Other", (200, 100), 0xff40_4040);
    stage.app.borrow_mut().sync();
    stage.rest(|report| !is_open(report));
    stage.settle();
    assert!(!is_open(&stage.desk.report()), "another one is in use");
}

#[test]
fn it_closes_with_its_window() {
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    open_by_key(&stage);
    stage.windows[0].toplevel.destroy();
    stage.app.borrow_mut().sync();
    stage.settle();
    assert!(!is_open(&stage.desk.report()));
}

#[test]
fn two_presses_right_after_each_other_leave_one_menu() {
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    let press = |code, pressed| Command::Key { code, pressed };
    let twice = [(ALT, true), (SPACE, true), (SPACE, false), (SPACE, true), (SPACE, false), (ALT, false)];
    stage.desk.control(&Command::Together(twice.map(|(code, pressed)| press(code, pressed)).into()));
    stage.rest(is_open);
    stage.settle();
    let menus = stage.desk.report().surfaces.iter().filter(|surface| surface.name == "window-menu").count();
    assert!(menus == 1 && is_open(&stage.desk.report()));
}

/// Whether the window of the scene is seen at its middle.
fn is_seen(stage: &Stage) -> bool {
    let [left, top, width, height] = state(stage);
    let picture = stage.desk.capture(1);
    let at = ((top + height / 2.) as usize * picture.width as usize + (left + width / 2.) as usize) * 4;
    picture.pixels[at..at + 3] == [0x80; 3]
}

/// Opens the menu and takes one of its rows.
fn choose(stage: &Stage, row: usize) {
    open_by_key(stage);
    (0..row).for_each(|_| stage.key(DOWN));
    stage.key(ENTER);
    stage.settle();
}

fn go(stage: &Stage, code: u32) {
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.press(code);
    stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    stage.settle();
}

#[test]
fn each_row_is_what_it_says() {
    // Always on Top: another window that opens there comes to lie behind it.
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    choose(&stage, 4);
    let [left, top, ..] = state(&stage);
    let wish = |place| Command::Wish {
        app: "org.example.Other".into(),
        place: Some(place),
        level: Level::Normal,
        listed: true,
        focus: true,
    };
    stage.desk.control(&wish((left, top)));
    let _other = stage.app.borrow_mut().window("org.example.Other", (400, 300), 0xff20_2020);
    stage.app.borrow_mut().sync();
    stage.settle();
    assert!(is_seen(&stage));
    go(&stage, TWO);
    assert!(!is_seen(&stage), "it is on one workspace");

    // Always on Visible Workspace.
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    choose(&stage, 5);
    go(&stage, TWO);
    assert!(is_seen(&stage));

    // Move to Workspace Right.
    let stage = Scene { outputs: &["960x640"], ..Scene::default() }.open();
    choose(&stage, 7);
    assert!(!is_seen(&stage));
    go(&stage, NEXT);
    assert!(is_seen(&stage));

    // Always Open Here, on the one workspace that is left with a window, and no longer.
    let before = stage.settings();
    choose(&stage, 6);
    let rule = "[[windows.rule]]\napp = \"org.example.Notes\"\noutput = \"HEADLESS-1\"\nworkspace = 1";
    stage.desk.until("the rule is written", |_| stage.settings().contains(rule));
    // Once the shell looks different it has read the rule as well.
    stage.follow(&stage.settings().replace("dark", "light"));
    open_by_key(&stage);
    golden!("shell", "window-menu-home", stage.desk.capture(1));
    stage.key(ESCAPE);
    stage.settle();
    choose(&stage, 6);
    stage.desk.until("the rule is gone", |_| stage.settings().trim_end() == before.replace("dark", "light").trim_end());
}

#[test]
fn a_new_window_opens_where_the_menu_has_its_app() {
    let separate = "workspaces.count = 3\nworkspaces.displays = \"separate\"\n\
                    workspaces.pin = [{ workspace = 3, output = \"HEADLESS-2\" }]\n";
    // The last one says what the only workspace of the other display is called.
    for (count, there) in [("", 1), ("workspaces.count = 3\n", 1), (separate, 3)] {
        let settings = format!("{count}appearance.style = \"dark\"");
        // The first workspace stays for the other window.
        let windows = &["Files", "Notes"];
        let stage = Scene { outputs: &["960x640", "960x640"], settings: &settings, windows, ..Scene::default() }.open();
        // Here only the shell follows the file.
        let tell = || drop(stage.desk.control(&Command::Settings { toml: stage.settings() }));
        tell();
        stage.settle();
        // Has the app open where its window is, and opens another one of it.
        let opens = |home: &str, style: [&str; 2]| {
            choose(&stage, 6);
            stage.desk.until("the rule is written", |_| stage.settings().contains(home));
            stage.follow(&stage.settings().replace(style[0], style[1]));
            tell();
            go(&stage, PREVIOUS);
            let window = stage.app.borrow_mut().window("org.example.Notes", (400, 300), 0xff20_2020);
            stage.app.borrow_mut().sync();
            stage.settle();
            window
        };
        let is_seen =
            |stage: &Stage, display: u32| stage.desk.capture(display).bounds([0x20, 0x20, 0x20, 0xff]).is_some();

        choose(&stage, 7);
        go(&stage, NEXT);
        let _second = opens("output = \"HEADLESS-1\"\nworkspace = 2", ["dark", "light"]);
        assert!(is_seen(&stage, 1), "{count}: what the app in use opens brings its workspace into view");
        go(&stage, PREVIOUS);
        assert!(!is_seen(&stage, 1), "{count}");
        go(&stage, NEXT);
        assert!(is_seen(&stage, 1), "{count}");

        // Its last row but one goes to the other display.
        open_by_key(&stage);
        [UP, UP, ENTER].into_iter().for_each(|code| stage.key(code));
        stage.settle();
        let _third = opens(&format!("output = \"HEADLESS-2\"\nworkspace = {there}"), ["light", "dark"]);
        let places = stage.desk.report().places;
        assert!(places.last().unwrap().1[0] >= 960., "{count} {places:?}");
    }
}
