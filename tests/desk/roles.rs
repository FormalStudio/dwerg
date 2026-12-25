//! The stub compositor with a scripted shell: every role is placed and drawn.

mod drags;
mod menus;
mod opening;
mod parts;
mod typing;
mod updates;

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_surface_v1::{Attach, Driver, Event, Kind, Reason};
use dwerg_test::{Client, Desk, DeskOptions, Role, budget, golden, probe};
use wayland_client::WEnum;

use crate::windows::{
    app,
    client::{App, Part},
    ms, shell,
};

/// `BTN_LEFT` of `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;
const BLACK: [u8; 4] = [0, 0, 0, 255];
const BLUE: [u8; 4] = [0x35, 0x84, 0xe4, 255];

/// Lets every motion that runs now come to rest.
fn rest(desk: &Desk) {
    desk.advance(ms(1000));
}

fn toggle(desk: &Desk, name: &str) {
    desk.control(&Command::Toggle { name: name.into() });
}

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn reduce_motion(desk: &Desk) {
    desk.control(&Command::Settings { toml: "[motion]\nreduced = true".into() });
}

/// A frame is drawn before it is seen, and the last one of a motion already has what moved at rest.
#[test]
fn a_pointer_is_told_where_it_is_when_what_grew_under_it_is_at_rest() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "quick-settings", None, (300, 200));
    shell.fill(&popup, (300, 200), 0xff35_84e4);
    point(&desk, 210., 105.);
    // Each time it begins at another moment between two frames.
    for part in 0..17 {
        desk.advance(ms(part));
        shell.forget();
        popup.role.open();
        shell.sync();
        rest(&desk);
        shell.sync();
        let motion = shell.last(&shell.pointer, "Motion").expect("it grows");
        assert!(motion.contains("surface_x: 40.0, surface_y: 97.0"), "{part}: {motion}");
        popup.role.close();
        shell.sync();
        rest(&desk);
    }
}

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
    rest(&desk);
    let opened = |event: &Event| matches!(event, Event::Opened { reason: WEnum::Value(Reason::Request) });
    assert!(shell.events(&popup).any(opened));
    assert_eq!(desk.capture(1).at(320, 100), BLUE);
    golden!("core", "popup-1x", desk.capture(1));
    golden!("core", "panel-2x", desk.capture(2));
}

/// GNOME's: 2 down, a blur of 4, which is a deviation of 2, and black at 20%. The golden images have it over a dark
/// background only, where it can hardly be seen.
#[test]
fn the_shadow_of_a_popup_is_as_dark_as_it_should_be_over_white() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    app.window((640, 480), 0xffff_ffff);
    let popup = shell.part(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, (300, 200), 0xff35_84e4);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    rest(&desk);
    let picture = desk.capture(1);
    let under = (200..480).find(|y| picture.at(320, *y) != BLUE).unwrap();
    // How much of a normal distribution is above -0.75, -0.25, 0.25 and 0.75 deviations.
    for (y, share) in (under..).zip([0.773, 0.599, 0.401, 0.227]) {
        let (dark, wanted) = (255. - f64::from(picture.at(320, y)[0]), 255. * 0.2 * share);
        assert!((dark - wanted).abs() < 2.5, "{} px under the popup: {dark} and not {wanted}", y - under);
    }
}

#[test]
fn a_popup_without_an_output_goes_with_the_one_in_use() {
    let desk = Desk::start(&["640x480", "1280x960*2"]);
    let mut shell = desk.connect_as(Client::Shell);
    let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, 0xff35_84e4);
    desk.control(&Command::Pointer { x: 900., y: 300. });
    toggle(&desk, "calendar");
    rest(&desk);
    assert_ne!(desk.capture(1).at(320, 100), BLUE);
    assert_eq!(desk.capture(2).at(640, 200), BLUE, "scaled from the picture that was there");
    assert_eq!(desk.report().surfaces[0].output, 2);
}

#[test]
fn a_popup_closed_on_the_other_output_opens_where_the_pointer_is() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let popup = shell.part(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, (300, 200), 0xff35_84e4);
    let is_open = || desk.report().surfaces[0].open;
    desk.control(&Command::Pointer { x: 10., y: 300. });
    toggle(&desk, "calendar");
    assert!(is_open());
    desk.control(&Command::Pointer { x: 900., y: 470. });
    toggle(&desk, "calendar");
    assert!(!is_open(), "its key closes it from the other output");

    desk.control(&Command::Pointer { x: 10., y: 300. });
    toggle(&desk, "calendar");
    desk.control(&Command::Pointer { x: 900., y: 470. });
    desk.control(&Command::Button { code: 0x110, pressed: true });
    desk.control(&Command::Button { code: 0x110, pressed: false });
    assert!(!is_open());
    toggle(&desk, "calendar");
    shell.sync();
    assert!(shell.last(&model, "Wanted").is_none(), "it is there already");
    assert!(is_open());
    assert_eq!(desk.report().surfaces[0].output, 2);
}

#[test]
fn a_commit_of_a_subsurface_is_not_one_of_the_surface_it_is_in() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, (300, 200), 0xff35_84e4);
    let child = shell.surface();
    shell.subcompositor.get_subsurface(&child, &popup.surface, &shell.handle, ()).set_desync();
    popup.surface.commit();
    shell.sync();
    let commits = desk.report().surfaces[0].commits;
    popup.role.open();
    shell.paint(&child, (10, 10), 0xffff_ffff);
    child.commit();
    shell.sync();
    let surface = desk.report().surfaces[0].clone();
    assert_eq!((surface.open, surface.commits), (false, commits));
}

#[test]
fn a_shell_that_breaks_the_protocol_is_told_how() {
    type Mistake = fn(&mut App, &Part);
    let (invalid_size, invalid_serial, unconfigured, invalid_popup) = (1, 2, 3, 7);
    let mistakes: [(u32, Mistake); 7] = [
        (invalid_size, |_, part| part.role.set_anchor(&part.role, 0., 0., -1., 10.)),
        (invalid_size, |_, part| part.role.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 0, 10., -1.)),
        (invalid_serial, |shell, part| part.role.ack_configure(shell.serial(&part.role).wrapping_add(1000))),
        (invalid_serial, |_, part| part.role.ready(1)),
        (unconfigured, |shell, _| {
            let surface = shell.surface();
            let shell_v1 = shell.shell.as_ref().unwrap();
            shell_v1.get_surface(&surface, Role::Popup, "early".into(), None, &shell.handle, ());
            surface.commit();
            shell.paint(&surface, (10, 10), 0xffff_ffff);
            surface.commit();
        }),
        (invalid_popup, |shell, part| {
            let popup = shell.bare_popup(None, &shell.below((10, 10), (0, 0, 10, 10)));
            part.role.get_popup(&popup.popup);
            part.role.get_popup(&popup.popup);
        }),
        (invalid_popup, |shell, part| {
            let window = shell.window((100, 100), 0xffff_ffff);
            let popup = shell.bare_popup(Some(&window.xdg), &shell.below((10, 10), (0, 0, 10, 10)));
            part.role.get_popup(&popup.popup);
        }),
    ];
    let desk = Desk::start(&["640x480"]);
    for (i, (code, mistake)) in mistakes.into_iter().enumerate() {
        let mut shell = shell(&desk);
        let part = shell.part(Role::Popup, "calendar", None, (300, 200));
        shell.fill(&part, (300, 200), 0xff35_84e4);
        mistake(&mut shell, &part);
        assert_eq!(shell.error(), ("dwerg_surface_v1".into(), code), "mistake {i}");
    }
}

#[test]
fn the_lock_process_hears_nothing_of_the_windows() {
    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    app.window("secret", (100, 100), 0xffff_ffff);
    let mut lock = App::new(desk.connect_as(Client::Lock).connection.clone());
    let model = lock.shell.as_ref().unwrap().get_desktop(&lock.handle, ());
    let invalid_role = 1;
    assert_eq!(lock.error(), ("dwerg_shell_v1".into(), invalid_role));
    assert_eq!(lock.told(&model), [""; 0]);
}

#[test]
fn the_shell_knows_which_output_is_the_primary_one() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let primary = |shell: &App| {
        let told = shell.told(&model).into_iter().filter(|event| event.starts_with("Output {"));
        told.map(|event| event.contains("Primary")).collect::<Vec<_>>()
    };
    assert_eq!(primary(&shell), [true, false]);
    shell.forget();
    desk.control(&Command::Disconnect { output: 1 });
    shell.sync();
    assert_eq!(primary(&shell).last(), Some(&true), "the other one is it now");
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
    let panel = next.surface(Role::Panel, "", Some(0), (0, 20));
    next.fill(&panel, 0xff00_0000);
    desk.frame();
    assert_eq!(desk.capture(1).at(10, 10), BLACK);
    assert_ne!(desk.capture(1).at(10, 25), BLUE, "the old one is gone and not only covered");
}

#[test]
fn a_panel_that_a_living_shell_takes_away_leaves_neither_a_picture_nor_room() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let mut app = app(&desk);
    let window = app.window((100, 100), 0xffff_ffff);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), 0xff35_84e4);
    let size = |app: &mut App| {
        window.toplevel.set_maximized();
        app.sync();
        let size = app.last(&window.toplevel, "Configure {").unwrap().to_owned();
        window.toplevel.unset_maximized();
        app.sync();
        size
    };
    assert!(size(&mut app).starts_with("Configure { width: 640, height: 448,"));
    // Its picture goes before its role, though the other order is the right one.
    panel.surface.destroy();
    shell.sync();
    desk.frame();
    assert_ne!(desk.capture(1).at(10, 10), BLUE);
    assert!(size(&mut app).starts_with("Configure { width: 640, height: 480,"));
}

#[test]
fn every_size_that_is_asked_for_is_answered() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, (300, 200), 0xff35_84e4);
    let sizes = |shell: &App| {
        let told = shell.told(&popup.role).into_iter().filter(|event| event.starts_with("Configure"));
        told.map(|event| event[event.find("width").unwrap()..].to_owned()).collect::<Vec<_>>()
    };
    let answer = "width: 300, height: 200 }";
    assert_eq!(sizes(&shell), [answer]);
    popup.role.set_size(300, 200);
    popup.surface.commit();
    popup.surface.commit();
    shell.sync();
    assert_eq!(sizes(&shell), [answer; 2]);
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
    let woken = probe::wakeups(&[desk.pid()]);
    println!("{woken:?}");
    budget!("core", "compositor-wakeups", woken.values().sum::<u64>() as u32);
    budget!("core", "compositor-memory", desk.memory());
}
