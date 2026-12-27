//! That every change is drawn in the end, and every client that waits for its callback gets it.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::{DwergDesktopV1, Event, WindowState};
use dwerg_test::{Client, Desk, Role, ScriptedClient};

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
    let desk = Desk::start(&["640x480@60+fails=2x3"]);
    let mut shell = desk.connect_as(Client::Shell);
    desk.frame();
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff35_84e4);
    desk.advance(ms(60));
    assert_ne!(desk.capture(1).at(10, 10), BLUE, "it was to fail");
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).at(10, 10), BLUE);
    shell.sync();
    assert_eq!(shell.heard.frames, 1);
}

#[test]
fn an_output_that_cannot_be_drawn_does_not_hold_up_the_other_one() {
    let desk = Desk::start(&["640x480@144+takes=0x8", "640x480@60+takes=0x8+fails=1x4"]);
    desk.advance(ms(100));
    let report = desk.report();
    assert!(!report.frames.iter().any(|frame| frame.output == 2), "it was to fail");
    assert!(report.frames.iter().any(|frame| frame.output == 1), "it waits for the other one");
}

#[test]
fn drawing_that_fails_for_a_while_is_two_lines_in_the_log() {
    let desk = Desk::start(&["640x480@60+fails=1x5"]);
    let lines = |what: &str| desk.log().lines().filter(|line| line.contains(what)).count();
    desk.advance(ms(200));
    assert_eq!((lines("a frame was not shown"), lines("frames are shown again")), (1, 0));
    desk.advance(ms(900));
    assert_eq!((lines("a frame was not shown"), lines("frames are shown again")), (1, 1));
}

#[test]
fn an_output_that_fails_for_long_waits_for_something_new() {
    let desk = Desk::start(&["640x480@60+fails=3x9"]);
    let mut shell = desk.connect_as(Client::Shell);
    desk.frame();
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff20_2020);
    desk.advance(ms(100));
    shell.sync();
    assert_eq!(shell.heard.frames, 1);
    shell.fill(&panel, 0xff80_8080);
    let given_up = || desk.log().contains("it shows an old picture");
    desk.advance(ms(5000));
    shell.sync();
    assert_eq!((given_up(), shell.heard.frames), (false, 1));
    desk.advance(ms(5000));
    shell.sync();
    assert_eq!((given_up(), shell.heard.frames), (true, 2), "the client would wait for good");
    shell.fill(&panel, 0xff35_84e4);
    desk.advance(ms(100));
    assert_eq!(desk.capture(1).at(10, 10), BLUE);
}

/// A window on the first of two outputs that wants a callback, of which the first is unplugged before it could give one.
fn unplugged_with_a_callback_owed() -> (Desk, ScriptedClient) {
    let desk = Desk::start(&["640x480", "640x480"]);
    desk.control(&Command::Pointer { x: 320., y: 240. });
    let mut app = desk.connect();
    let window = app.window("org.example.App", (100, 100), 0xff35_84e4);
    desk.advance(ms(100));
    app.sync();
    assert_eq!(app.heard.frames, 1);
    window.surface.frame(&app.handle, ());
    window.surface.commit();
    app.sync();
    desk.control(&Command::Disconnect { output: 1 });
    (desk, app)
}

#[test]
fn a_callback_outlives_the_output_of_its_window() {
    let (desk, mut app) = unplugged_with_a_callback_owed();
    desk.advance(ms(2000));
    app.sync();
    assert_eq!(app.heard.frames, 2);
}

/// The last output goes while the callback of a window that nobody sees is owed.
#[test]
fn a_callback_outlives_all_outputs() {
    let (desk, mut app) = unplugged_with_a_callback_owed();
    let mut shell = desk.connect_as(Client::Shell);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    model.set_window_state(1, WindowState::Minimized, 1);
    shell.sync();
    desk.advance(ms(100));
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(2000));
    app.sync();
    assert_eq!(app.heard.frames, 2);
}

#[test]
fn a_client_on_a_display_that_is_off_draws_no_more_often_than_a_hidden_one() {
    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    let window = app.window("org.example.App", (100, 100), 0xff35_84e4);
    desk.advance(ms(100));
    app.sync();
    let mut ask = |wait| {
        let before = app.heard.frames;
        window.surface.frame(&app.handle, ());
        window.surface.commit();
        app.sync();
        desk.advance(ms(wait));
        app.sync();
        app.heard.frames - before
    };
    assert_eq!(ask(100), 1);
    desk.control(&Command::Power { output: 1, on: false });
    assert_eq!(ask(900), 0);
    desk.advance(ms(200));
    assert_eq!(ask(2000), 2, "the client would wait until the display is on again");
    desk.control(&Command::Power { output: 1, on: true });
    assert_eq!(ask(100), 1);
}

#[test]
fn a_display_that_is_off_is_given_no_frame_and_the_newest_picture_when_it_is_on() {
    let desk = Desk::start(&["640x480", "640x480"]);
    desk.control(&Command::Pointer { x: 320., y: 240. });
    let mut app = desk.connect();
    let window = app.window("org.example.App", (100, 100), 0xff35_84e4);
    desk.advance(ms(200));
    desk.control(&Command::Power { output: 1, on: false });
    desk.control(&Command::Reset);
    app.commit(&window.surface, (100, 100), 0xff00_ff00);
    desk.advance(ms(100));
    let report = desk.report();
    assert_eq!(report.outputs.len(), 2, "its windows would move");
    assert!(report.frames.iter().all(|frame| frame.output != 1));
    assert_eq!(report.outputs[0].pictures, 0, "the clients get their buffers back");
    assert_eq!(desk.capture(1).at(320, 240), BLUE);
    desk.control(&Command::Power { output: 1, on: true });
    desk.advance(ms(100));
    assert_eq!(desk.capture(1).at(320, 240), GREEN);
}

/// Nothing has to change for that.
#[test]
fn a_display_that_is_on_again_is_given_a_frame_by_itself() {
    let desk = Desk::start(&["640x480"]);
    desk.advance(ms(100));
    desk.control(&Command::Power { output: 1, on: false });
    desk.advance(ms(100));
    desk.control(&Command::Reset);
    desk.control(&Command::Power { output: 1, on: true });
    desk.advance(ms(100));
    assert!(!desk.report().frames.is_empty());
}

#[test]
fn a_display_that_comes_while_new_ones_stay_dark_is_given_no_frame() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::PowerNew(false));
    desk.control(&Command::Reset);
    desk.control(&Command::Connect { output: "640x480".into() });
    desk.advance(ms(100));
    let report = desk.report();
    assert_eq!(report.outputs.len(), 2);
    assert!(report.frames.iter().all(|frame| frame.output != 2));
    desk.control(&Command::Power { output: 2, on: true });
    desk.advance(ms(100));
    assert!(desk.report().frames.iter().any(|frame| frame.output == 2));
}

#[test]
fn a_window_is_drawn_again_when_the_last_output_comes_back() {
    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    app.window("org.example.App", (100, 100), 0xff35_84e4);
    desk.advance(ms(200));
    assert_eq!(desk.capture(1).at(320, 240), BLUE);
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(100));
    desk.control(&Command::Connect { output: "640x480".into() });
    desk.advance(ms(100));
    assert_eq!(desk.capture(2).at(320, 240), BLUE);
}

#[test]
fn a_window_that_draws_or_opens_while_there_is_no_output_is_seen_on_the_next() {
    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    let window = app.window("org.example.App", (400, 400), 0xff35_84e4);
    desk.control(&Command::Disconnect { output: 1 });
    app.commit(&window.surface, (400, 400), 0xff00_ff00);
    app.window("org.example.New", (100, 100), 0xff35_84e4);
    desk.control(&Command::Connect { output: "640x480".into() });
    desk.advance(ms(100));
    let image = desk.capture(2);
    assert_eq!((image.at(150, 240), image.at(320, 240)), (GREEN, BLUE));
}

/// The workspaces of the first output, in their order.
fn workspaces(shell: &ScriptedClient) -> Vec<u32> {
    let mut row = std::collections::BTreeMap::new();
    for event in &shell.heard.desktop {
        match event {
            Event::Workspace { workspace, output: 1, index, .. } => drop(row.insert(*workspace, *index)),
            Event::WorkspaceRemoved { workspace } => drop(row.remove(workspace)),
            _ => {}
        }
    }
    let mut row: Vec<_> = row.into_iter().collect();
    row.sort_by_key(|(_, index)| *index);
    row.into_iter().map(|(workspace, _)| workspace).collect()
}

fn click(desk: &Desk, x: f64, y: f64) {
    const LEFT: u32 = 0x110;
    desk.control(&Command::Pointer { x, y });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    desk.advance(ms(100));
}

/// A desk with a green panel, one blue window that is as large as the output, and the model.
fn with_a_large_window() -> (Desk, ScriptedClient, ScriptedClient, DwergDesktopV1) {
    let desk = Desk::start(&["640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_ff00);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = desk.connect();
    app.window("org.example.App", (640, 480), 0xff35_84e4);
    shell.sync();
    desk.advance(ms(200));
    (desk, shell, app, model)
}

const GREEN: [u8; 4] = [0, 255, 0, 255];

#[test]
fn a_game_on_another_workspace_is_neither_seen_nor_clicked() {
    let (desk, mut shell, _app, model) = with_a_large_window();
    model.set_window_state(1, WindowState::Fullscreen, 1);
    shell.sync();
    desk.advance(ms(300));
    let game = desk.capture(1);
    assert_eq!((game.at(320, 10), game.at(320, 240)), (BLUE, BLUE));

    let row = workspaces(&shell);
    model.activate_workspace(row[1]);
    shell.sync();
    desk.advance(ms(100));
    let empty = desk.capture(1);
    assert_eq!(empty.at(320, 10), GREEN, "the panel is back");
    assert_ne!(empty.at(320, 240), BLUE);
    click(&desk, 320., 240.);
    assert_ne!(desk.capture(1).at(320, 240), BLUE, "the click went to a window nobody sees");

    model.activate_workspace(row[0]);
    shell.sync();
    desk.advance(ms(100));
    assert_eq!(desk.capture(1).at(320, 10), BLUE);
}

#[test]
fn a_minimized_window_is_neither_seen_nor_clicked() {
    let (desk, mut shell, _app, model) = with_a_large_window();
    model.set_window_state(1, WindowState::Minimized, 1);
    shell.sync();
    desk.advance(ms(500));
    assert_ne!(desk.capture(1).at(320, 240), BLUE);
    click(&desk, 320., 240.);
    assert_ne!(desk.capture(1).at(320, 240), BLUE, "the click brought it back");
    model.activate_window(1);
    shell.sync();
    desk.advance(ms(500));
    assert_eq!(desk.capture(1).at(320, 240), BLUE);
}

/// A tray app can hide its window before the compositor draws its last buffer. EGL can still be
/// waiting for that buffer's frame callback when the user asks the app to show the window again.
#[test]
fn hiding_a_window_before_the_next_frame_does_not_strand_its_callback() {
    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    let window = app.window("org.example.Tray", (100, 100), 0xff35_84e4);
    desk.advance(ms(100));
    app.sync();
    let before = app.heard.frames;
    window.surface.frame(&app.handle, ());
    window.surface.commit();
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    app.sync();
    assert!(desk.report().windows.is_empty());
    desk.advance(ms(2000));
    app.sync();
    assert_eq!(app.heard.frames, before + 1);
}
