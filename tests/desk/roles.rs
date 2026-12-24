//! The stub compositor with a scripted shell: every role is placed and drawn.

use std::time::Duration;

use dwerg_protocol::client::dwerg_surface_v1::{Event, Reason};
use dwerg_test::{Client, Desk, DeskOptions, Role, budget, golden, probe};
use wayland_client::WEnum;

const BLACK: [u8; 4] = [0, 0, 0, 255];
const BLUE: [u8; 4] = [0x35, 0x84, 0xe4, 255];

#[test]
fn a_panel_and_a_popup_are_drawn_where_their_role_belongs() {
    let desk = Desk::start(&["640x480@60", "1280x960@60*2+notch=200x64"]);
    let mut shell = desk.connect_as(Client::Shell);
    for output in 0..2 {
        let panel = shell.surface(Role::Panel, "", Some(output), (0, 32));
        assert_eq!(shell.size(&panel), Some((640, 32)));
        shell.fill(&panel, 0xff00_0000);
    }
    let popup = shell.surface(Role::Popup, "quick-settings", None, (300, 200));
    shell.fill(&popup, 0xff35_84e4);
    desk.frame();
    assert_eq!(desk.capture(1).at(10, 10), BLACK);
    assert_ne!(desk.capture(1).at(320, 100), BLUE, "a popup starts closed");

    popup.role.open();
    popup.surface.commit();
    shell.sync();
    desk.frame();
    let opened = |event: &Event| matches!(event, Event::Opened { reason: WEnum::Value(Reason::Request) });
    assert!(shell.events(&popup).any(opened));
    assert_eq!(desk.capture(1).at(320, 100), BLUE);
    golden!("core", "popup-1x", desk.capture(1));
    golden!("core", "panel-2x", desk.capture(2));
}

#[test]
fn a_popup_without_an_output_goes_with_the_one_in_use() {
    use dwerg_comp::control::Command;

    let desk = Desk::start(&["640x480", "1280x960*2"]);
    let mut shell = desk.connect_as(Client::Shell);
    let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, 0xff35_84e4);
    desk.control(&Command::Pointer { x: 900., y: 300. });
    desk.control(&Command::Toggle { name: "calendar".into() });
    desk.frame();
    assert_ne!(desk.capture(1).at(320, 100), BLUE);
    assert_eq!(desk.capture(2).at(640, 200), BLUE, "scaled from the picture that was there");
    assert_eq!(desk.report().surfaces[0].output, 2);
}

#[test]
fn windows_are_under_the_panel_and_the_model_has_them() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    let mut app = desk.connect();
    let window = app.window("org.example.App", (400, 300), 0xff35_84e4);
    desk.frame();
    app.sync();
    assert_eq!(desk.capture(1).at(320, 256), BLUE);
    assert_eq!(desk.report().windows, [(1, "org.example.App".to_owned(), "org.example.App".to_owned())]);
    assert_eq!(app.heard.frames, 1, "it may draw again");
    window.toplevel.destroy();
    app.sync();
}

#[test]
fn the_panel_stays_in_the_picture_after_the_shell_is_gone() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff35_84e4);
    desk.frame();
    let before = desk.capture(1);
    assert_eq!(before.at(10, 10), BLUE);
    drop(shell);
    desk.until("the shell is gone", |report| report.surfaces.is_empty());
    desk.frame();
    assert!(desk.capture(1) == before);

    let mut next = desk.connect_as(Client::Shell);
    let panel = next.surface(Role::Panel, "", Some(0), (0, 32));
    next.fill(&panel, 0xff00_0000);
    desk.frame();
    assert_eq!(desk.capture(1).at(10, 10), BLACK);
}

#[test]
fn a_still_desktop_draws_nothing_and_wakes_nobody() {
    let options = DeskOptions {
        outputs: vec!["640x480@120".into(), "640x480@60".into()],
        clock: dwerg_comp::ClockKind::Real,
        shell: Vec::new(),
    };
    let desk = Desk::with(options);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    std::thread::sleep(Duration::from_millis(500));
    let woken = probe::wakeups(&[desk.pid()], Duration::from_secs(5));
    println!("{woken:?}");
    budget!("core", "compositor-wakeups", woken.values().sum::<u64>() as u32);
    budget!("core", "compositor-memory", desk.memory());
}
