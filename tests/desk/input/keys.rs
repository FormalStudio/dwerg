//! Key bindings.

use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_settings::{
    Action,
    keys::{Scope, Shortcut},
};
use dwerg_test::Role;
use wayland_client::Proxy as _;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use super::*;
use crate::windows::{GREEN, RED, app, client::App, shell, window_at};

/// The key of a symbol on an American keyboard.
fn code(name: &str) -> u32 {
    const ROWS: [(u32, &str); 4] = [(2, "1234567890"), (16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];
    const NAMED: &[(&str, u32)] = &[
        ("Escape", ESCAPE),
        ("minus", 12),
        ("equal", 13),
        ("Tab", TAB),
        ("AboveTab", 41),
        ("period", 52),
        ("space", SPACE),
        ("KP_7", 71),
        ("KP_8", 72),
        ("KP_9", 73),
        ("KP_4", 75),
        ("KP_5", 76),
        ("KP_6", 77),
        ("KP_1", 79),
        ("KP_2", 80),
        ("KP_3", 81),
        ("Print", 99),
        ("Home", 102),
        ("Up", 103),
        ("Page_Up", 104),
        ("Left", 105),
        ("Right", 106),
        ("End", 107),
        ("Down", 108),
        ("Page_Down", 109),
        ("Delete", 111),
        ("XF86AudioMute", 113),
        ("XF86AudioLowerVolume", 114),
        ("XF86AudioRaiseVolume", 115),
        ("XF86AudioNext", 163),
        ("XF86AudioPlay", 164),
        ("XF86AudioPrev", 165),
        ("XF86AudioStop", 166),
        ("XF86AudioPause", 201),
        ("XF86MonBrightnessDown", 224),
        ("XF86MonBrightnessUp", 225),
        ("XF86Display", 227),
        ("XF86KbdLightOnOff", 228),
        ("XF86KbdBrightnessDown", 229),
        ("XF86KbdBrightnessUp", 230),
        ("XF86AudioMicMute", 248),
        ("XF86Keyboard", 374),
    ];
    let row = |(first, row): &(u32, &str)| row.find(name).map(|at| first + at as u32);
    let function = || name.strip_prefix('F')?.parse::<u32>().ok().map(|number| 58 + number);
    let named = || NAMED.iter().find(|(known, _)| *known == name).map(|(_, code)| *code);
    ROWS.iter().find_map(row).or_else(function).or_else(named).unwrap_or_else(|| panic!("which key is {name}?"))
}

fn keys(shortcut: &Shortcut) -> Vec<u32> {
    let held = shortcut.modifiers;
    let modifiers = [(held.super_, SUPER), (held.ctrl, CTRL), (held.alt, ALT), (held.shift, SHIFT)];
    let held = modifiers.into_iter().filter(|(held, _)| *held).map(|(_, code)| code);
    held.chain([code(&shortcut.key)]).collect()
}

fn typed(app: &mut App) -> usize {
    app.sync();
    let count = app.told(&app.keyboard).into_iter().filter(|event| event.starts_with("Key ")).count();
    app.forget();
    count
}

#[test]
fn every_row_of_the_table_sends_its_action_and_the_app_hears_no_key_of_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    let modifiers = |keys: &[u32]| keys.iter().filter(|key| [CTRL, ALT, SHIFT].contains(key)).count();
    typed(&mut app);
    let mut rows = 0;
    for action in Action::all().filter(|action| action.scope() != Scope::Tiled) {
        for shortcut in action.default_shortcuts() {
            // The window may have been hidden, and has the keys again after this.
            window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
            close_overview(&desk);
            typed(&mut app);
            done(&desk);
            let keys = keys(&shortcut);
            press(&desk, &keys);
            assert_eq!(done(&desk), [action.name()], "{shortcut}");
            let heard = typed(&mut app);
            assert!(heard <= 2 * modifiers(&keys), "{shortcut}: {heard}");
            rows += 1;
        }
    }
    assert!(rows > 100, "{rows}");
}

#[test]
fn a_key_that_is_bound_to_nothing_is_the_apps_also_with_super() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    typed(&mut app);
    press(&desk, &[X]);
    assert_eq!(typed(&mut app), 2);
    press(&desk, &[SUPER, X]);
    assert_eq!((typed(&mut app), done(&desk)), (2, Vec::new()));
}

#[test]
fn a_dialog_leaves_the_keys_of_sound_and_light_only_and_a_popup_those_of_other_popups() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "quick-settings", None, (100, 100));
    shell.fill(&popup, (100, 100), RED);
    let volume = code("XF86AudioRaiseVolume");
    press(&desk, &[SUPER, S]);
    press(&desk, &[SUPER, code("h")]);
    press(&desk, &[SUPER, code("v")]);
    assert_eq!(done(&desk), ["quick-settings", "calendar"], "Super+H is for windows");
    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), RED);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    press(&desk, &[SUPER, A]);
    press(&desk, &[SUPER]);
    press(&desk, &[volume]);
    assert_eq!(done(&desk), ["volume-up"]);
}

#[test]
fn super_alone_does_what_the_settings_say_for_each_of_the_two() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keys]\nsuper = { left = \"apps\", right = \"none\" }");
    press(&desk, &[SUPER]);
    press(&desk, &[RIGHT_SUPER]);
    assert_eq!(done(&desk), ["apps"]);
    // A keyboard that is pulled out never says that its key was let go.
    key(&desk, SUPER, true);
    press(&desk, &[SUPER]);
    assert_eq!(done(&desk), ["apps"]);
    // Both at once are no tap of either.
    press(&desk, &[RIGHT_SUPER, SUPER]);
    // Neither is one with a wheel or with a key that does nothing.
    key(&desk, SUPER, true);
    desk.wheel(0., 1.);
    key(&desk, SUPER, false);
    press(&desk, &[SUPER, X]);
    assert_eq!(done(&desk), Vec::<String>::new());
}

#[test]
fn a_key_that_is_held_steps_on_at_the_rate_of_the_settings() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nrepeat-delay = 300\nrepeat-rate = 20");
    let volume = code("XF86AudioRaiseVolume");
    key(&desk, volume, true);
    desk.advance(ms(299));
    assert_eq!(done(&desk).len(), 1);
    desk.advance(ms(201));
    assert_eq!(done(&desk).len(), 5, "at 300, 350, 400, 450 and 500 ms");
    key(&desk, volume, false);
    desk.advance(ms(1000));
    assert!(done(&desk).is_empty());
    // Others are done once, and with repeating off all of them are.
    key(&desk, code("XF86AudioMute"), true);
    desk.advance(ms(1000));
    key(&desk, code("XF86AudioMute"), false);
    settings(&desk, "[keyboard]\nrepeat = false");
    key(&desk, volume, true);
    desk.advance(ms(2000));
    key(&desk, volume, false);
    assert_eq!(done(&desk), ["volume-mute", "volume-up"]);
}

#[test]
fn the_shell_hears_of_its_actions_by_name() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let model: DwergDesktopV1 = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    shell.forget();
    press(&desk, &[SHIFT, code("XF86AudioLowerVolume")]);
    press(&desk, &[SUPER, code("period")]);
    shell.sync();
    let told = shell.told(&model);
    assert_eq!(told, ["Action { name: \"volume-down-precise\" }", "Wanted { name: \"emoji\", output: 1 }"]);
}

#[test]
fn a_window_goes_to_another_workspace_and_is_followed_there() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let model: DwergDesktopV1 = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    window_at(&desk, &mut app, "stays", (0., 0.), (100, 100), RED);
    window_at(&desk, &mut app, "goes", (100., 100.), (100, 100), GREEN);
    desk.advance(ms(1000));
    shell.sync();
    shell.forget();
    press(&desk, &[SUPER, SHIFT, code("Page_Down")]);
    desk.advance(ms(1000));
    assert_eq!(desk.capture(1).at(150, 150), crate::windows::rgba(GREEN));
    assert_ne!(desk.capture(1).at(50, 50), crate::windows::rgba(RED));
    press(&desk, &[SUPER, code("Page_Up")]);
    desk.advance(ms(1000));
    assert_eq!(desk.capture(1).at(50, 50), crate::windows::rgba(RED));
    shell.sync();
    let active = shell.told(&model).into_iter().filter(|event| event.contains("active: 1")).count();
    assert_eq!(active, 2, "{:?}", shell.told(&model));
}

/// The command says where it was started for, and with which right to the focus.
#[test]
fn a_command_of_the_users_runs_with_the_right_to_the_focus() {
    let desk = Desk::start(&["640x480"]);
    let said = desk.dir().join("said");
    let command = format!("echo $WAYLAND_DISPLAY $XDG_ACTIVATION_TOKEN > {0}.part; mv {0}.part {0}", said.display());
    settings(&desk, &format!("[[keys.command]]\nname = \"Say\"\nshortcut = \"Super+x\"\ncommand = \"{command}\""));
    let mut app = app(&desk);
    let first = window_at(&desk, &mut app, "first", (0., 0.), (100, 100), RED);
    window_at(&desk, &mut app, "second", (100., 100.), (100, 100), GREEN);
    press(&desk, &[SUPER, X]);
    assert_eq!(done(&desk), ["command Say"]);
    desk.until("the command has run", |_| said.exists());
    let said = std::fs::read_to_string(said).unwrap();
    let (display, token) = said.trim().split_once(' ').unwrap();
    assert_eq!(desk.dir().join(display), desk.socket());
    app.bind::<XdgActivationV1>().activate(token.into(), &first.surface);
    app.sync();
    assert_eq!(desk.report().windows.last().unwrap().1, "first");
    let entered = app.last(&app.keyboard, "Enter").unwrap();
    assert!(entered.contains(&format!("{:?}", first.surface.id())), "{entered}");
    // Nothing is left of it when it has ended.
    let children = std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", desk.pid())).unwrap();
    assert_eq!(children.trim(), "");
}
