//! The lid, and what is waited for before the machine sleeps.

use std::{
    fs,
    time::{Duration, Instant},
};

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk};
use rustix::fs::{CWD, FileType, Mode, mknodat};

use super::{RED, lock, tap};
use crate::{
    overview::wallpaper::hang,
    windows::{app, client::App, ms, shell, window_at},
};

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
    for (value, logind) in [("suspend", true), ("lock", false)] {
        let desk = Desk::start(&["640x480+notch=60x20", "800x600"]);
        desk.control(&Command::LockProgram(vec!["true".into()]));
        desk.control(&Command::Settings { toml: format!("[power]\nlid = \"{value}\"") });
        let has = || (desk.report().locked.0, desk.report().lid_is_loginds);
        desk.control(&Command::Lid(true));
        desk.control(&Command::Disconnect { output: 2 });
        assert_eq!(numbers(&desk).len(), 1);
        desk.advance(ms(2000));
        assert_eq!(has(), (false, false), "it may only have lost its link for a moment");
        desk.advance(ms(2000));
        assert_eq!(has(), (true, logind), "as if the lid had closed now");
    }
}

#[test]
fn a_monitor_that_comes_back_behind_a_closed_lid_was_never_gone() {
    let desk = Desk::start(&["640x480+notch=60x20", "800x600"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Lid(true));
    for output in 2..5 {
        desk.control(&Command::Disconnect { output });
        desk.advance(ms(2000));
        desk.control(&Command::Connect { output: "800x600".into() });
        desk.advance(ms(500));
    }
    desk.advance(ms(5000));
    assert_eq!((desk.report().locked.0, desk.report().lid_is_loginds), (false, false));
}

/// It has the machine sleep, by its own rules, and for as long as the lid is closed.
#[test]
fn logind_has_the_lid_while_that_is_alone_and_is_to_suspend() {
    let desk = Desk::start(&["640x480+notch=60x20"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    let set = |value: &str| desk.control(&Command::Settings { toml: format!("[power]\nlid = \"{value}\"") });
    let has = || (desk.report().locked.0, desk.report().lid_is_loginds);
    assert_eq!(has(), (false, false), "it may be closed, and nobody has heard of it yet");
    // From the start, in a dock that takes its time.
    desk.control(&Command::LidBegan(true));
    desk.advance(ms(29_000));
    assert_eq!(has(), (false, false));
    desk.advance(ms(2000));
    assert_eq!(has(), (true, true), "and the session is locked before");
    desk.control(&Command::Lock(false));
    desk.control(&Command::Connect { output: "800x600".into() });
    assert_eq!(has(), (false, false));
    desk.control(&Command::Lid(false));
    desk.control(&Command::Disconnect { output: 2 });
    assert_eq!(has(), (false, true));
    for value in ["lock", "nothing"] {
        set(value);
        assert_eq!(has(), (false, false), "{value}");
        set("suspend");
        assert_eq!(has(), (false, true));
    }
    set("nothing");
    desk.control(&Command::Lid(true));
    assert_eq!(has(), (false, false));
    set("suspend");
    assert_eq!(has(), (true, true));
}

/// logind knows no lid that suspends first and hibernates later.
#[test]
fn a_lid_that_hibernates_is_the_compositors_for_as_long_as_it_is_closed() {
    for toml in ["[power]\nlid = \"hibernate\"", "[power]\nhibernate-after = 7200"] {
        let desk = Desk::start(&["640x480+notch=60x20"]);
        desk.control(&Command::LockProgram(vec!["true".into()]));
        desk.control(&Command::Settings { toml: toml.into() });
        let slept = || desk.report().fell_asleep;
        desk.advance(ms(1000));
        desk.control(&Command::Lid(true));
        let first = slept();
        assert!(first > 0 && desk.report().locked.0 && !desk.report().lid_is_loginds, "{toml}");
        desk.advance(ms(29_000));
        assert_eq!(slept(), first);
        desk.advance(ms(2000));
        let second = slept();
        assert!(second > first, "it woke with nobody there, or did not sleep");
        desk.control(&Command::Lid(false));
        desk.advance(ms(60_000));
        assert_eq!(slept(), second);
        desk.control(&Command::Connect { output: "800x600".into() });
        desk.control(&Command::Lid(true));
        desk.advance(ms(60_000));
        assert_eq!(slept(), second, "there is a monitor");
    }
}

/// Whether it runs on battery is asked once the displays are dark. A pipe in the place of a file of the battery's holds the
/// answer up.
#[test]
fn a_late_answer_of_the_battery_does_nothing_once_the_lid_was_opened() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Lid {
        Stays,
        Opens,
        OpensAndCloses,
    }
    for lid in [Lid::Stays, Lid::Opens, Lid::OpensAndCloses] {
        let machine = tempfile::tempdir().unwrap();
        let battery = machine.path().join("BAT0");
        fs::create_dir(&battery).unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        let pipe = battery.join("scope");
        mknodat(CWD, &pipe, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        let desk = Desk::with_power(&["640x480+notch=60x20"], machine.path());
        desk.control(&Command::LockProgram(vec!["true".into()]));
        let toml = "[power]\nlid = \"hibernate\"\nscreen-off = 10\nsuspend-plugged = 0\nsuspend-battery = 0";
        desk.control(&Command::Settings { toml: toml.into() });
        desk.advance(ms(1000));
        desk.control(&Command::Lid(true));
        desk.advance(ms(31_000));
        let slept = || desk.report().fell_asleep;
        // This waits until the worker has it open too.
        let held = fs::File::options().write(true).open(&pipe).unwrap();
        if lid != Lid::Stays {
            desk.control(&Command::Lid(false));
            desk.advance(ms(1000));
        }
        if lid == Lid::OpensAndCloses {
            desk.control(&Command::Lid(true));
            desk.advance(ms(1000));
        }
        let before = slept();
        fs::remove_file(&pipe).unwrap();
        drop(held);
        if lid == Lid::Stays {
            desk.until("the machine sleeps on battery", |report| report.fell_asleep > before);
        } else {
            // The worker does one thing after the other, so its answer is here before this picture.
            hang(&desk, "red.png", (640, 480), |_, _| [255, 0, 0, 255]);
            let begin = Instant::now();
            while desk.report().wallpapers == 0 {
                assert!(begin.elapsed() < Duration::from_secs(60), "it does not come");
                desk.advance(ms(0));
            }
            assert_eq!(slept(), before, "{lid:?}");
        }
    }
}

#[test]
fn a_lid_that_is_opened_and_closed_in_the_first_seconds_was_closed_now() {
    let desk = Desk::start(&["640x480+notch=60x20"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::LidBegan(true));
    desk.advance(ms(5000));
    assert!(!desk.report().lid_is_loginds);
    desk.control(&Command::Lid(false));
    assert!(desk.report().lid_is_loginds && !desk.report().locked.0);
    desk.control(&Command::Lid(true));
    assert!(desk.report().lid_is_loginds && desk.report().locked.0);
}

#[test]
fn a_monitor_that_goes_while_all_is_dark_locks_the_session() {
    let desk = Desk::start(&["640x480+notch=60x20", "800x600"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Settings { toml: "[power]\nscreen-off = 60\n[lock]\non-screen-off = false".into() });
    desk.control(&Command::Lid(true));
    desk.advance(ms(61_000));
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(1000));
    assert!(!desk.report().locked.0);
    desk.advance(ms(3000));
    assert!(desk.report().locked.0);
    // It would be over 1 s after the key.
    desk.advance(ms(118_000));
    assert!(!desk.report().lid_is_loginds, "it is plugged in, and may sleep on a desk");
    tap(&desk, 30);
    desk.advance(ms(28_000));
    assert!(!desk.report().lid_is_loginds, "the monitor has time to come back");
    desk.advance(ms(3000));
    assert!(desk.report().lid_is_loginds, "the monitor has not come back for whoever is there");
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
        let asks = shell.last(&model, "Wanted { name: \"power-off\"").is_some();
        (desk.report().locked.0, asks)
    };
    assert_eq!(press("nothing"), (false, false));
    assert_eq!(press("ask"), (false, true));
    desk.control(&Command::Overview { view: 1 });
    assert_eq!(press("ask"), (false, true), "in the overview too");
    desk.control(&Command::Overview { view: 0 });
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

/// The reader can be in the power button, so a finger comes with a press of it, before the session opens or after that.
#[test]
fn the_power_button_wakes_dark_displays_and_has_the_machine_sleep_only_after_that() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Settings { toml: "[power]\nscreen-off = 10\nbutton = \"suspend\"".into() });
    let is = || (desk.report().outputs[0].on, desk.report().locked.0);
    let slept = || desk.report().fell_asleep;
    desk.advance(ms(11_000));
    assert_eq!(is(), (false, true));
    tap(&desk, POWER);
    assert_eq!((is(), slept()), ((true, true), 0), "it only lights them");
    desk.advance(ms(1000));
    tap(&desk, POWER);
    let first = slept();
    assert!(first > 0);
    desk.advance(ms(11_000));
    assert_eq!(is(), (false, true));
    let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
    screen.shell.as_ref().unwrap().get_lock(&screen.handle, ()).unlock();
    screen.is_dead();
    assert_eq!(is(), (true, false), "a finger touches no key");
    // Until then no key at all is heard after an unlock.
    desk.advance(ms(600));
    tap(&desk, POWER);
    desk.advance(ms(9000));
    assert_eq!((is(), slept()), ((true, false), first), "and nobody has to come back for them to stay on");
    tap(&desk, POWER);
    assert!(desk.report().locked.0 && slept() > first);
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
fn a_sleep_ends_when_nobody_says_that_the_machine_still_goes_to_sleep() {
    let desk = Desk::start(&["640x480"]);
    lock(&desk);
    desk.advance(ms(100));
    for says in [true, false] {
        desk.control(&Command::Sleeps(true));
        for _ in 0..5 {
            desk.advance(ms(14_000));
            assert!(desk.report().asleep, "it was asked for 4 s ago");
            // That it still does is the answer.
            desk.control(&Command::Sleeps(true));
        }
        if says {
            desk.control(&Command::Sleeps(false));
        } else {
            desk.advance(ms(15_500));
        }
        assert!(!desk.report().asleep);
        assert!(desk.report().locked.0);
    }
}
