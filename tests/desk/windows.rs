//! Windows, their popups and subsurfaces, and who gets the input.

pub mod client;

use std::{os::unix::net::UnixStream, time::Duration};

use client::App;
use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, Role};
use wayland_client::Connection;

const BLUE: u32 = 0xff35_84e4;

/// An ordinary app.
fn app(desk: &Desk) -> App {
    App::new(Connection::from_socket(UnixStream::connect(desk.socket()).unwrap()).unwrap())
}

/// The shell.
pub fn shell(desk: &Desk) -> App {
    App::new(desk.connect_as(Client::Shell).connection.clone())
}

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

#[test]
fn a_surface_hidden_before_its_frame_still_gets_its_callback() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (100, 100));
    shell.fill(&popup, (100, 100), BLUE);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    desk.frame();

    let callback = popup.surface.frame(&shell.handle, ());
    shell.fill(&popup, (100, 100), BLUE);
    popup.role.close();
    shell.sync();
    desk.frame();
    desk.advance(ms(60));
    shell.sync();
    assert!(shell.told(&callback).is_empty(), "not more often than ten times a second");
    desk.advance(ms(60));
    shell.sync();
    assert_eq!(shell.told(&callback).len(), 1);
}

#[test]
fn a_hidden_surface_that_commits_all_the_time_gets_one_callback_for_each_wait() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (100, 100));
    let mut answers = Vec::new();
    let mut callbacks = Vec::new();
    for _ in 0..30 {
        callbacks.push(popup.surface.frame(&shell.handle, ()));
        shell.fill(&popup, (100, 100), BLUE);
        desk.advance(ms(10));
        shell.sync();
        answers.push(callbacks.iter().filter(|callback| !shell.told(*callback).is_empty()).count());
    }
    answers.dedup();
    assert_eq!(answers, [0, 10, 20, 30], "all that wait are answered at once, every 100 ms");
}

#[test]
fn a_callback_that_is_due_while_there_is_no_output_waits_for_the_next_one() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((100, 100), BLUE);
    desk.frame();
    let callback = window.surface.frame(&app.handle, ());
    window.surface.commit();
    app.sync();
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(2000));
    app.sync();
    assert!(app.told(&callback).is_empty());
    desk.control(&Command::Connect { output: "640x480".into() });
    desk.advance(ms(2000));
    app.sync();
    assert_eq!(app.told(&callback).len(), 1);
}
