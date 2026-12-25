//! A closed lid takes the panel away, and a display that is held or on its way counts as there.

use dwerg_comp::control::Command;
use dwerg_test::Desk;

use super::{RED, comes::come, ms};
use crate::windows::{
    app,
    client::{App, Window},
    shell, window_at,
};

const PANEL: &str = "640x480+notch=60x20";

fn numbers(desk: &Desk) -> Vec<u32> {
    desk.report().outputs.into_iter().map(|output| output.number).collect()
}

fn red(desk: &Desk, output: u32) -> bool {
    desk.capture(output).bounds([0xe0, 0x1b, 0x24, 255]).is_some()
}

/// A panel behind its lid, and a monitor with a red window.
fn docked() -> (Desk, App, Window) {
    let desk = Desk::start(&[PANEL, "800x600"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Lid(true));
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    desk.advance(ms(1000));
    assert!(numbers(&desk) == [2] && red(&desk, 2));
    app.sync();
    app.forget();
    (desk, app, window)
}

#[test]
fn a_monitor_that_only_drops_its_link_brings_no_panel_back_behind_a_lid() {
    let (desk, mut app, window) = docked();
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1400));
    assert_eq!(numbers(&desk), [2]);
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(100));
    assert!(numbers(&desk) == [2] && red(&desk, 2));
    app.sync();
    let surface = app.told(&window.surface);
    assert!(!surface.iter().any(|event| event.contains("Leave")), "{surface:?}");
    assert_eq!(app.told(&window.toplevel), [""; 0], "nothing has moved");

    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1600));
    assert!(numbers(&desk) == [1] && red(&desk, 1), "it does not come back");
}

/// Nobody could get in again if the lid was not closed after all.
#[test]
fn a_lock_during_the_wait_is_shown_on_the_panel() {
    let (desk, _app, _window) = docked();
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(100));
    desk.control(&Command::Lock(true));
    desk.advance(ms(100));
    assert!(numbers(&desk).contains(&1));
    assert_eq!(desk.report().locked, (true, true));
    assert!(!red(&desk, 1));
    desk.control(&Command::Return { output: 2 });
    desk.control(&Command::Lock(false));
    desk.advance(ms(1000));
    assert!(numbers(&desk) == [2] && red(&desk, 2));
}

#[test]
fn a_lid_that_closes_waits_for_no_panel() {
    let desk = Desk::start(&[PANEL, "800x600"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    desk.control(&Command::Lose { output: 1 });
    desk.advance(ms(100));
    assert_eq!(numbers(&desk), [1, 2]);
    desk.control(&Command::Lid(true));
    desk.advance(ms(100));
    assert!(numbers(&desk) == [2] && red(&desk, 2));
}

#[test]
fn a_panel_that_is_lit_behind_its_lid_comes_when_that_opens() {
    let desk = Desk::start(&["800x600"]);
    let _shell = shell(&desk);
    desk.control(&Command::Lid(true));
    come(&desk, PANEL);
    desk.advance(ms(600));
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(100));
    assert_eq!(numbers(&desk), [1]);
    desk.control(&Command::Lid(false));
    desk.advance(ms(100));
    assert_eq!(numbers(&desk).len(), 2);
    assert!(desk.report().outputs.iter().all(|output| output.on));
}

#[test]
fn a_monitor_on_its_way_keeps_a_closed_machine_awake() {
    let (desk, _app, _window) = docked();
    let has = || (desk.report().locked.0, desk.report().lid_is_loginds);
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(2900));
    come(&desk, "1280x800");
    desk.advance(ms(5000));
    assert_eq!(has(), (false, false));
    desk.control(&Command::StayAway { output: 3 });
    desk.advance(ms(2900));
    assert_eq!(has(), (false, false));
    desk.advance(ms(200));
    assert_eq!(has(), (true, true), "it did not come");
    come(&desk, "1280x800");
    assert_eq!(has(), (true, false), "another one does");
}

#[test]
fn a_monitor_that_sleeps_with_the_others_brings_no_panel_back() {
    for locked in [false, true] {
        let (desk, _app, _window) = docked();
        // It would lock the session by itself after 3 s.
        desk.control(&Command::Settings { toml: "[power]\nlid = \"nothing\"".into() });
        desk.control(&Command::PowerNew(false));
        desk.control(&Command::Power { output: 2, on: false });
        desk.control(&Command::Lose { output: 2 });
        desk.advance(ms(10_000));
        assert_eq!(numbers(&desk), [2]);
        if locked {
            desk.control(&Command::Lock(true));
        }
        desk.control(&Command::PowerNew(true));
        desk.control(&Command::Power { output: 2, on: true });
        desk.advance(ms(1000));
        let panel = desk.report().outputs.into_iter().find(|output| output.number == 1);
        assert_eq!(panel.map(|panel| panel.on), locked.then_some(true), "nobody could get in without it");
        desk.control(&Command::Return { output: 2 });
        desk.control(&Command::Lock(false));
        desk.advance(ms(1000));
        assert!(numbers(&desk) == [2] && red(&desk, 2), "{locked}");
    }
}
