//! That every change is drawn in the end, and every client that waits for its callback gets it.

use std::time::Duration;

use dwerg_test::{Client, Desk, Role};

const BLUE: [u8; 4] = [0x35, 0x84, 0xe4, 255];

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

#[test]
fn a_popup_that_closes_before_its_commit_is_drawn_gets_its_callback() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, 0xff35_84e4);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    desk.advance(ms(500));
    shell.sync();
    let before = shell.heard.frames;
    shell.fill(&popup, 0xff00_ff00);
    popup.role.close();
    shell.sync();
    desk.advance(ms(5000));
    shell.sync();
    assert_eq!(shell.heard.frames, before + 1);
}

/// The GPU has room for one of the two frames that the outputs want at the start.
#[test]
fn an_output_that_had_to_wait_is_drawn_when_the_other_one_rests() {
    let desk = Desk::start(&["640x480@144+takes=0x8", "640x480@60+takes=0x8"]);
    desk.advance(ms(100));
    let report = desk.report();
    let drawn = |output| report.frames.iter().filter(|frame| frame.output == output).count();
    assert!(drawn(1) > 0 && drawn(2) > 0, "{} and {}", drawn(1), drawn(2));
}

#[test]
fn an_output_that_has_to_wait_all_the_time_is_drawn_now_and_then() {
    let desk = Desk::start(&["640x480@144+takes=0x8", "640x480@60+takes=0x8"]);
    let mut shell = desk.connect_as(Client::Shell);
    let bars = [0, 1].map(|output| shell.surface(Role::Panel, "", Some(output), (0, 32)));
    for step in 0..100 {
        bars.iter().for_each(|bar| shell.fill(bar, 0xff00_0000 | (step * 7919)));
        desk.advance(ms(5));
    }
    let report = desk.report();
    let drawn = |output| report.frames.iter().filter(|frame| frame.output == output).count();
    assert!(drawn(1) > 5 && drawn(2) > 5, "{} and {}", drawn(1), drawn(2));
}

#[test]
fn a_frame_that_could_not_be_drawn_is_tried_again() {
    let desk = Desk::start(&["640x480@60+fails=2"]);
    let mut shell = desk.connect_as(Client::Shell);
    desk.frame();
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff35_84e4);
    desk.advance(ms(100));
    assert_ne!(desk.capture(1).at(10, 10), BLUE, "it was to fail");
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).at(10, 10), BLUE);
    shell.sync();
    assert_eq!(shell.heard.frames, 1);
}
