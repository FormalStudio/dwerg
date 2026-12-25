//! The lid, and what is waited for before the machine sleeps.

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk};

use super::{RED, lock, tap};
use crate::windows::{app, client::App, ms, shell, window_at};

/// `KEY_POWER` of `linux/input-event-codes.h`.
const POWER: u32 = 116;

fn numbers(desk: &Desk) -> Vec<u32> {
    desk.report().outputs.into_iter().map(|output| output.number).collect()
}

/// Which outputs show this red anywhere.
fn red(desk: &Desk, output: u32) -> bool {
    desk.capture(output).bounds([0xe0, 0x1b, 0x24, 255]).is_some()
}

#[test]
fn a_closed_lid_takes_the_panel_away_while_there_is_a_monitor() {
    let desk = Desk::start(&["640x480+notch=60x20", "800x600"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    desk.advance(ms(1000));
    assert!(red(&desk, 1) && !red(&desk, 2));
    desk.control(&Command::Lid(true));
    desk.advance(ms(1000));
    assert_eq!(numbers(&desk), [2]);
    assert!(red(&desk, 2), "its window is where it can be seen");
    assert!(!desk.report().locked.0, "the session goes on there");
    desk.control(&Command::Lid(false));
    desk.advance(ms(1000));
    assert_eq!(numbers(&desk).len(), 2);
    assert!(red(&desk, 1) && !red(&desk, 2), "it has gone home");
}

#[test]
fn a_lid_does_what_the_settings_say() {
    for (outputs, key, value, locks) in [
        (&["640x480+notch=60x20"][..], "lid", "suspend", true),
        (&["640x480+notch=60x20"], "lid", "lock", true),
        (&["640x480+notch=60x20"], "lid", "nothing", false),
        (&["640x480+notch=60x20", "800x600"], "lid-docked", "lock", true),
        (&["640x480+notch=60x20", "800x600"], "lid-docked", "nothing", false),
    ] {
        let desk = Desk::start(outputs);
        desk.control(&Command::LockProgram(vec!["true".into()]));
        desk.control(&Command::Settings { toml: format!("[power]\n{key} = \"{value}\"") });
        desk.control(&Command::Lid(true));
        assert_eq!(desk.report().locked.0, locks, "{key} {value}");
    }
}

#[test]
fn a_monitor_that_goes_behind_a_closed_lid_leaves_the_panel_and_does_what_the_lid_does() {
    let desk = Desk::start(&["640x480+notch=60x20", "800x600"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Lid(true));
    desk.control(&Command::Disconnect { output: 2 });
    assert_eq!(numbers(&desk).len(), 1);
    desk.advance(ms(1000));
    assert!(!desk.report().locked.0, "it may only have lost its link for a moment");
    desk.advance(ms(3000));
    assert!(desk.report().locked.0, "it is suspended, as if the lid had closed now");
}

#[test]
fn a_monitor_that_goes_while_all_is_dark_locks_the_session() {
    let desk = Desk::start(&["640x480+notch=60x20", "800x600"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Settings { toml: "[power]\nscreen-off = 10\n[lock]\non-screen-off = false".into() });
    desk.control(&Command::Lid(true));
    desk.advance(ms(11_000));
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(1000));
    assert!(!desk.report().locked.0);
    desk.advance(ms(3000));
    assert!(desk.report().locked.0);
}

#[test]
fn the_power_button_does_what_the_settings_say() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut press = |value: &str| {
        desk.control(&Command::Settings { toml: format!("[power]\nbutton = \"{value}\"") });
        shell.sync();
        shell.forget();
        tap(&desk, POWER);
        shell.sync();
        let asks = shell.last(&model, "Wanted { name: \"quick-settings\"").is_some();
        (desk.report().locked.0, asks)
    };
    assert_eq!(press("nothing"), (false, false));
    assert_eq!(press("ask"), (false, true));
    assert_eq!(press("suspend"), (true, false));
    assert_eq!(press("ask"), (true, false), "nobody is asked at the lock");
    desk.control(&Command::Lock(false));
    // The press that wakes the machine comes after the wake.
    desk.control(&Command::Sleeps(true));
    desk.control(&Command::Sleeps(false));
    desk.control(&Command::Lock(false));
    assert_eq!(press("suspend"), (false, false));
    desk.advance(ms(1000));
    assert_eq!(press("suspend"), (true, false));
}

/// The session would be on the displays when the machine wakes.
#[test]
fn nobody_gets_in_from_when_the_machine_goes_to_sleep_until_it_wakes() {
    let desk = Desk::start(&["640x480"]);
    let unlock = || {
        let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
        screen.shell.as_ref().unwrap().get_lock(&screen.handle, ()).unlock();
        screen.is_dead();
        desk.report().locked.0
    };
    lock(&desk);
    desk.control(&Command::Sleeps(true));
    assert_eq!(desk.report().locked, (true, false), "it waits for the first frame");
    assert!(unlock());
    desk.advance(ms(100));
    assert_eq!(desk.report().locked, (true, true));
    assert!(unlock());
    desk.control(&Command::Sleeps(false));
    assert!(!unlock());
}

#[test]
fn hands_come_back_when_nobody_says_that_the_machine_is_awake() {
    let desk = Desk::start(&["640x480"]);
    lock(&desk);
    desk.advance(ms(100));
    for says in [true, false] {
        desk.control(&Command::Sleeps(true));
        desk.advance(ms(9000));
        assert!(desk.report().asleep, "it waits for the wake");
        if says {
            desk.control(&Command::Sleeps(false));
        } else {
            desk.advance(ms(1500));
        }
        assert!(!desk.report().asleep);
        assert!(desk.report().locked.0);
    }
}
