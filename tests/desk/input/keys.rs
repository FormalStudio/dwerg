//! Key bindings.

use dwerg_comp::control::{Pinch, Swipe, Touch};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_settings::keys::Shortcut;
use dwerg_test::Role;
use wayland_client::Proxy as _;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use super::*;
use crate::windows::{GREEN, RED, app, shell, window_at};

/// The key of a symbol on an American keyboard.
fn code(name: &str) -> u32 {
    const ROWS: [(u32, &str); 4] = [(2, "1234567890"), (16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];
    const NAMED: &[(&str, u32)] = &[
        ("Escape", ESCAPE),
        ("minus", 12),
        ("equal", 13),
        ("Tab", TAB),
        ("AboveTab", 41),
        ("ñ", 39),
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
        ("XF86RotationLockToggle", 561),
    ];
    let row = |(first, row): &(u32, &str)| row.find(name).map(|at| first + at as u32);
    let function = || name.strip_prefix('F')?.parse::<u32>().ok().map(|number| 58 + number);
    let named = || NAMED.iter().find(|(known, _)| *known == name).map(|(_, code)| *code);
    ROWS.iter().find_map(row).or_else(function).or_else(named).unwrap_or_else(|| panic!("which key is {name}?"))
}

pub fn keys(shortcut: &Shortcut) -> Vec<u32> {
    let held = shortcut.modifiers;
    let modifiers = [(held.super_, SUPER), (held.ctrl, CTRL), (held.alt, ALT), (held.shift, SHIFT)];
    let held = modifiers.into_iter().filter(|(held, _)| *held).map(|(_, code)| code);
    held.chain([code(&shortcut.key)]).collect()
}

/// Also when the keys that are held went to the desktop: an app that does not hear of Super types an x.
#[test]
fn a_key_that_is_bound_to_nothing_is_the_apps_with_what_is_held() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    let mut hears = |keys: &[u32]| {
        app.sync();
        app.forget();
        press(&desk, keys);
        app.sync();
        let of = |event: &str, name: &str| {
            let after = event.split(&format!("{name}: ")).nth(1).unwrap();
            after.split([',', ' ', '}']).next().unwrap().to_owned()
        };
        let events = app.told(&app.keyboard).into_iter().map(|event| match event.split(' ').next().unwrap() {
            "Key" => format!("{} {}", of(event, "key"), if event.contains("Pressed") { "down" } else { "up" }),
            "Modifiers" => format!("held {}", of(event, "mods_depressed")),
            other => other.to_owned(),
        });
        events.collect::<Vec<_>>()
    };
    let (shift, super_) = (1, 64);
    assert_eq!(hears(&[X]), ["45 down", "45 up"]);
    assert_eq!(hears(&[SUPER, X]), [&*format!("held {super_}"), "45 down", "45 up", "held 0"]);
    let both = [
        &*format!("held {super_}"),
        "42 down",
        &*format!("held {}", super_ + shift),
        "45 down",
        "45 up",
        "42 up",
        &*format!("held {super_}"),
        "held 0",
    ];
    assert_eq!(hears(&[SUPER, SHIFT, X]), both);
    // Nor does Super stay with it after a shortcut.
    let after = hears(&[SUPER, SPACE]);
    assert_eq!(after.last().unwrap(), "held 0", "{after:?}");
    assert!(done(&desk) == ["input-next"]);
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
    settings(&desk, "[keys]\nsuper = \"apps\"\nsuper-right = \"none\"");
    press(&desk, &[SUPER]);
    press(&desk, &[RIGHT_SUPER]);
    assert_eq!(done(&desk), ["apps"]);
    // A keyboard that is pulled out never says that its key was let go.
    key(&desk, SUPER, true);
    press(&desk, &[SUPER]);
    assert_eq!(done(&desk), ["apps"]);
    // Both at once are no tap of either.
    press(&desk, &[RIGHT_SUPER, SUPER]);
    assert_eq!(done(&desk), Vec::<String>::new());
}

/// Whatever hands do between press and release, and what they hold already.
#[test]
fn super_with_anything_else_is_no_tap() {
    let desk = Desk::start(&["640x480"]);
    let finger = |touch| desk.control(&Command::Touch(touch));
    let held = |what: &str, act: &dyn Fn()| {
        key(&desk, SUPER, true);
        act();
        key(&desk, SUPER, false);
        // The wheel goes to the next workspace.
        assert!(!done(&desk).contains(&"overview".to_owned()), "{what}");
    };
    held("a key that does nothing", &|| press(&desk, &[X]));
    held("a wheel", &|| desk.wheel(0., 1.));
    held("two fingers", &|| drop(desk.control(&Command::Fingers { x: 0., y: 5. })));
    held("a button", &|| crate::windows::click(&desk, 100., 100.));
    held("a swipe", &|| {
        desk.swipe(Swipe::Begin { fingers: 5 });
        desk.swipe(Swipe::End { cancelled: true });
    });
    held("a pinch", &|| {
        desk.control(&Command::Pinch(Pinch::Begin { fingers: 2 }));
        desk.control(&Command::Pinch(Pinch::End { cancelled: true }));
    });
    held("fingers that rest", &|| drop(desk.control(&Command::Rest { fingers: 4, lifted: false })));
    held("their end", &|| drop(desk.control(&Command::Rest { fingers: 4, lifted: true })));
    held("a finger", &|| drop(finger(Touch::Down { finger: 0, x: 10., y: 10. })));
    held("a finger that moves", &|| drop(finger(Touch::Move { finger: 0, x: 20., y: 20. })));
    held("a finger that is lifted", &|| drop(finger(Touch::Up { finger: 0 })));
    let while_down = |what: &str, code: u32| {
        key(&desk, code, true);
        press(&desk, &[SUPER]);
        key(&desk, code, false);
        assert_eq!(done(&desk), Vec::<String>::new(), "{what}");
    };
    while_down("Ctrl", CTRL);
    while_down("the other Super", RIGHT_SUPER);
    held("the other Super, twice", &|| (0..2).for_each(|_| press(&desk, &[RIGHT_SUPER])));
    desk.control(&Command::Button { code: LEFT, pressed: true });
    press(&desk, &[SUPER]);
    desk.control(&Command::Button { code: LEFT, pressed: false });
    assert_eq!(done(&desk), Vec::<String>::new(), "a button that is down");
    // The mouse may move a little.
    key(&desk, SUPER, true);
    desk.control(&Command::PointerBy { x: 3., y: 2. });
    key(&desk, SUPER, false);
    assert_eq!(done(&desk), ["overview"]);
    close_overview(&desk);
    // So may one finger on the touchpad.
    let rests = |lifted| drop(desk.control(&Command::Rest { fingers: 1, lifted }));
    rests(false);
    key(&desk, SUPER, true);
    rests(true);
    rests(false);
    key(&desk, SUPER, false);
    rests(true);
    assert_eq!(done(&desk), ["overview"]);
}

#[test]
fn super_on_a_keyboard_that_is_pulled_out_is_no_tap() {
    let desk = Desk::start(&["640x480"]);
    key(&desk, SUPER, true);
    desk.control(&Command::KeyLost { code: SUPER });
    assert_eq!(done(&desk), Vec::<String>::new());
    press(&desk, &[SUPER]);
    assert_eq!(done(&desk), ["overview"]);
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
    assert_eq!(done(&desk), ["volume-mute"]);
    // One that goes on is stopped by a file that gives its key something else to do.
    key(&desk, volume, true);
    settings(&desk, "[keys]\nvolume-up = [\"Super+u\"]");
    done(&desk);
    desk.advance(ms(1000));
    key(&desk, volume, false);
    assert!(done(&desk).is_empty());
    settings(&desk, "[keyboard]\nrepeat = false");
    done(&desk);
    key(&desk, volume, true);
    desk.advance(ms(2000));
    key(&desk, volume, false);
    assert_eq!(done(&desk), ["volume-up"]);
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

fn command(text: &str) -> String {
    format!("[[keys.command]]\nname = \"Say\"\nshortcut = \"Super+x\"\ncommand = {text}")
}

/// Nothing is left of a program when it has ended.
fn children(desk: &Desk) -> String {
    std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", desk.pid())).unwrap().trim().to_owned()
}

/// The command says where it was started for, and with which right to the focus.
#[test]
fn a_command_of_the_users_runs_with_the_right_to_the_focus() {
    let desk = Desk::start(&["640x480"]);
    let said = desk.dir().join("said");
    let text = format!("echo $WAYLAND_DISPLAY $XDG_ACTIVATION_TOKEN > {0}.part; mv {0}.part {0}", said.display());
    settings(&desk, &command(&format!("\"sh -c '{text}'\"")));
    let mut app = app(&desk);
    let first = window_at(&desk, &mut app, "first", (0., 0.), (100, 100), RED);
    window_at(&desk, &mut app, "second", (100., 100.), (100, 100), GREEN);
    press(&desk, &[SUPER, X]);
    assert_eq!(done(&desk), ["command sh"]);
    desk.until("the command has run", |_| said.exists());
    let said = std::fs::read_to_string(said).unwrap();
    let (display, token) = said.trim().split_once(' ').unwrap();
    assert_eq!(desk.dir().join(display), desk.socket());
    app.bind::<XdgActivationV1>().activate(token.into(), &first.surface);
    app.sync();
    assert_eq!(desk.report().windows.last().unwrap().1, "first");
    let entered = app.last(&app.keyboard, "Enter").unwrap();
    assert!(entered.contains(&format!("{:?}", first.surface.id())), "{entered}");
    desk.until("it has ended", |_| children(&desk).is_empty());
}

#[test]
fn no_shell_reads_a_command() {
    let desk = Desk::start(&["640x480"]);
    let made = desk.dir().join("$HOME;x");
    settings(&desk, &command(&format!("\"touch '{}'\"", made.display())));
    press(&desk, &[SUPER, X]);
    desk.until("the program has run", |_| made.exists());
}

#[test]
fn a_command_that_fails_is_heard_of_and_a_program_that_is_not_there_once() {
    let desk = Desk::start(&["640x480"]);
    let count = |text: &str| desk.log().matches(text).count();
    settings(&desk, &command("\"sh -c 'exit 3'\""));
    press(&desk, &[SUPER, X]);
    desk.until("it failed", |_| count("the command of a key failed") == 1);
    settings(&desk, &command("\"no-such-program\""));
    for _ in 0..3 {
        press(&desk, &[SUPER, X]);
    }
    assert_eq!(done(&desk).len(), 4);
    assert_eq!(count("whose program is not there"), 1);
    assert_eq!(children(&desk), "");
}

/// A systemd that refuses, one that is not there after all, and one that hangs.
#[test]
fn a_command_without_a_scope_runs_all_the_same() {
    for systemd in [Some("#!/bin/sh\nexit 1\n"), None, Some("#!/bin/sh\nexec sleep 1000\n")] {
        let desk = Desk::start(&["640x480"]);
        let made = desk.dir().join("made");
        std::fs::create_dir_all(desk.dir().join("systemd/private")).unwrap();
        if let Some(text) = systemd {
            crate::overview::restart::systemd_run(&desk, text);
        }
        settings(&desk, &command(&format!("\"touch {}\"", made.display())));
        press(&desk, &[SUPER, X]);
        if systemd.is_some_and(|text| text.contains("sleep")) {
            desk.advance(ms(9900));
            assert!(!made.exists());
            desk.advance(ms(200));
        }
        desk.until("the program has run", |_| made.exists());
        desk.until("it has ended", |_| children(&desk).is_empty());
        assert_eq!(desk.log().matches("no scope of its own").count(), 1, "{systemd:?}");
    }
}

#[test]
fn a_command_in_its_scope_runs_once() {
    let desk = Desk::start(&["640x480"]);
    let runs = desk.dir().join("runs");
    let gives = "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n";
    crate::overview::restart::systemd_run(&desk, gives);
    settings(&desk, &command(&format!("\"sh -c 'echo run >> {}; exit 1'\"", runs.display())));
    press(&desk, &[SUPER, X]);
    desk.until("it failed", |_| desk.log().contains("the command of a key failed"));
    assert_eq!(std::fs::read_to_string(runs).unwrap(), "run\n");
    settings(&desk, &command("\"no-such-program\""));
    press(&desk, &[SUPER, X]);
    desk.until("that is said", |_| desk.log().contains("whose program is not there"));
    assert!(!desk.log().contains("no scope of its own"));
}

#[test]
fn screenshot_keys_follow_live_bindings_with_and_without_print() {
    let desk = Desk::start(&["640x480"]);
    for (codes, name) in [
        (&[99][..], "screenshot"),
        (&[42, 99], "screenshot-screen"),
        (&[56, 99], "screenshot-window"),
        (&[CTRL, 56, 42, 19], "record"),
        (&[SUPER, CTRL, 4], "screenshot-screen"),
        (&[SUPER, CTRL, 5], "screenshot"),
        (&[SUPER, CTRL, 6], "screenshot-window"),
    ] {
        press(&desk, codes);
        assert_eq!(done(&desk), [name]);
    }
    settings(&desk, "[keys]\nscreenshot = [\"F9\"]");
    press(&desk, &[99]);
    press(&desk, &[SUPER, CTRL, 5]);
    assert!(done(&desk).is_empty());
    press(&desk, &[67]);
    assert_eq!(done(&desk), ["screenshot"]);
}
