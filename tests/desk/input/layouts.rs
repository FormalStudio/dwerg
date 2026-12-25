//! The layouts of the keyboard.

use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;

use super::*;
use crate::windows::{GREEN, RED, app, client::App, shell, window_at};

fn follower(desk: &Desk) -> (App, DwergDesktopV1) {
    let mut shell = shell(desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    (shell, model)
}

/// What the shell heard of layouts since the last time.
fn told(shell: &mut App, model: &DwergDesktopV1) -> Vec<String> {
    shell.sync();
    let told = shell.told(model).into_iter().filter(|event| event.contains("Layout"));
    let told = told.map(ToString::to_string).collect();
    shell.forget();
    told
}

fn active(index: u32) -> String {
    format!("ActiveLayout {{ index: {index} }}")
}

/// Which of the keymap's layouts the app types with.
fn group(app: &mut App) -> u32 {
    app.sync();
    let modifiers = app.last(&app.keyboard, "Modifiers").unwrap();
    modifiers.split("group: ").nth(1).unwrap().split([' ', '}']).next().unwrap().parse().unwrap()
}

#[test]
fn keys_and_the_shell_switch_between_the_layouts_and_apps_and_the_shell_hear_of_it() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nlayouts = [\"es\", \"us(intl)\", \"gr\"]");
    let (mut shell, model) = follower(&desk);
    let layout = |index: u32, short: &str, name: &str| {
        format!("Layout {{ index: {index}, short_name: \"{short}\", name: \"{name}\" }}")
    };
    let american = layout(1, "us", "English (US, intl., with dead keys)");
    let list = [layout(0, "es", "Spanish"), american, layout(2, "gr", "Greek"), active(0)];
    assert_eq!(told(&mut shell, &model), list);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    press(&desk, &[SUPER, SPACE]);
    assert_eq!((told(&mut shell, &model), group(&mut app)), (vec![active(1)], 1));
    press(&desk, &[SUPER, SPACE]);
    press(&desk, &[SUPER, SPACE]);
    press(&desk, &[SUPER, SHIFT, SPACE]);
    assert_eq!((told(&mut shell, &model), group(&mut app)), (vec![active(2), active(0), active(2)], 2));
    // While Greek is typed there is no A on any key.
    done(&desk);
    press(&desk, &[SUPER, A]);
    assert_eq!(done(&desk), ["apps"]);
    model.set_layout(1);
    model.set_layout(7);
    assert_eq!(told(&mut shell, &model), [active(1)]);
    settings(&desk, "[keyboard]\nlayouts = [\"us\"]");
    assert_eq!(told(&mut shell, &model), [layout(0, "us", "English (US)"), active(0)]);
}

#[test]
fn an_option_of_the_keymap_switches_as_well() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nlayouts = [\"es\", \"us\"]\noptions = [\"grp:alt_shift_toggle\"]");
    let (mut shell, model) = follower(&desk);
    told(&mut shell, &model);
    press(&desk, &[ALT, SHIFT]);
    assert_eq!(told(&mut shell, &model), [active(1)]);
}

#[test]
fn a_layout_that_does_not_exist_leaves_the_one_before() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nlayouts = [\"es\"]");
    let (mut shell, model) = follower(&desk);
    told(&mut shell, &model);
    settings(&desk, "[keyboard]\nlayouts = [\"klingon\"]");
    assert!(told(&mut shell, &model).is_empty());
    press(&desk, &[SUPER, A]);
    assert_eq!(done(&desk), ["apps"]);
}

#[test]
fn a_shortcut_is_where_its_letter_is_in_the_layout_in_use() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nlayouts = [\"us\", \"fr\"]");
    done(&desk);
    press(&desk, &[SUPER, A]);
    close_overview(&desk);
    press(&desk, &[SUPER, SPACE]);
    press(&desk, &[SUPER, Q]);
    assert_eq!(done(&desk), ["apps", "input-next", "apps"]);
}

#[test]
fn each_window_has_its_own_layout_when_the_settings_say_so() {
    let desk = Desk::start(&["640x480"]);
    let toml = |own: bool| format!("[keyboard]\nlayouts = [\"es\", \"us\"]\nlayout-per-window = {own}");
    settings(&desk, &toml(true));
    let mut app = app(&desk);
    window_at(&desk, &mut app, "first", (0., 0.), (100, 100), RED);
    press(&desk, &[SUPER, SPACE]);
    window_at(&desk, &mut app, "second", (200., 200.), (100, 100), GREEN);
    assert_eq!(group(&mut app), 0, "a new one begins with the first");
    let click = |x: f64, y: f64| {
        desk.control(&Command::Pointer { x, y });
        desk.control(&Command::Button { code: LEFT, pressed: true });
        desk.control(&Command::Button { code: LEFT, pressed: false });
    };
    click(50., 50.);
    assert_eq!(group(&mut app), 1);
    click(250., 250.);
    assert_eq!(group(&mut app), 0);
    settings(&desk, &toml(false));
    press(&desk, &[SUPER, SPACE]);
    click(50., 50.);
    click(250., 250.);
    assert_eq!(group(&mut app), 1);
}
