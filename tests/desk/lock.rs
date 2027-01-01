//! Nothing of the session is seen or reached while it is locked, whoever ends or stops the lock's process, and it is
//! always there again to let the user in.

mod greeter;
mod passage;
mod process;
mod screen;
mod seen;
mod sleep;
mod typing;

use dwerg_comp::control::{Command, Swipe, Touch};
use dwerg_protocol::client::{dwerg_desktop_v1::DwergDesktopV1, dwerg_lock_v1::DwergLockV1, dwerg_shell_v1::Role};
use dwerg_test::{Client, Desk, Image};
use wayland_client::{
    Proxy,
    protocol::{wl_data_device_manager::WlDataDeviceManager, wl_surface::WlSurface},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::KeyboardInteractivity,
};

use crate::windows::{
    app,
    client::{App, Window},
    ms, shell, window_at,
};

const RED: u32 = 0xffe0_1b24;
const GREEN: u32 = 0xff2e_c27e;
const BLACK: [u8; 4] = [0, 0, 0, 255];
const SIZE: (i32, i32) = (640, 480);
/// `BTN_LEFT`, `KEY_ESC`, `KEY_ENTER`, `KEY_A` and `KEY_LEFTMETA` of `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;
const ESCAPE: u32 = 1;
const ENTER: u32 = 28;
const A: u32 = 30;
const SUPER: u32 = 125;

fn lock(desk: &Desk) {
    desk.control(&Command::Lock(true));
}

#[test]
fn the_shell_hears_of_the_lock_and_so_does_one_that_comes_later() {
    let desk = Desk::start(&["640x480"]);
    let told = |shell: &mut App, model: &DwergDesktopV1| {
        shell.sync();
        let told = shell.told(model).into_iter().filter(|event| event.starts_with("Locked")).map(ToString::to_string);
        let told: Vec<_> = told.collect();
        shell.forget();
        told
    };
    let follow = || {
        let mut shell = shell(&desk);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        let first = told(&mut shell, &model);
        (shell, model, first)
    };
    let (mut first, model, heard) = follow();
    assert_eq!(heard, ["Locked { on: 0 }"]);
    lock(&desk);
    assert_eq!(told(&mut first, &model), ["Locked { on: 1 }"]);
    assert_eq!(follow().2, ["Locked { on: 1 }"]);
    desk.control(&Command::Lock(false));
    assert_eq!(told(&mut first, &model), ["Locked { on: 0 }"]);
}

/// How often the lock was told that nothing of the session can be seen.
fn covered(app: &App, lock: &DwergLockV1) -> usize {
    app.told(lock).iter().filter(|event| **event == "Covered").count()
}

fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

fn tap(desk: &Desk, code: u32) {
    key(desk, code, true);
    key(desk, code, false);
}

fn is_black(picture: &Image) -> bool {
    picture.pixels.as_chunks::<4>().0.iter().all(|pixel| *pixel == BLACK)
}

/// A window over all of the first output.
fn secret(desk: &Desk, app: &mut App) -> Window {
    window_at(desk, app, "secret", (0., 0.), SIZE, RED)
}

/// A surface of layer-shell over all of the first output that wants the keyboard.
fn overlay(app: &mut App, on: usize) -> WlSurface {
    let surface = app.surface();
    let output = app.output(on);
    let layer: ZwlrLayerShellV1 = app.bind();
    let layer = layer.get_layer_surface(&surface, Some(&output), Layer::Overlay, "x".into(), &app.handle, ());
    layer.set_size(SIZE.0 as u32, SIZE.1 as u32);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    surface.commit();
    app.sync();
    layer.ack_configure(app.serial(&layer));
    app.paint(&surface, SIZE, RED);
    surface.commit();
    app.sync();
    surface
}

#[test]
fn nothing_that_is_there_or_comes_is_in_a_picture_after_the_lock() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::ShowPointer);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    secret(&desk, &mut app);
    overlay(&mut app, 0);
    let roles =
        [(Role::Panel, Some(0)), (Role::Dialog, None), (Role::Popup, None), (Role::Banner, None), (Role::Osd, Some(0))];
    let mut open = |name: &str| {
        for (role, output) in roles {
            let part = shell.part(role, name, output, (300, 200));
            shell.fill(&part, (300, 200), RED);
            if role != Role::Panel {
                part.role.open();
                part.surface.commit();
            }
            shell.sync();
        }
    };
    open("before");
    // The pointer's own picture is not black, and may be there.
    point(&desk, 320., 240.);
    desk.touch(Touch::Down { finger: 0, x: 10., y: 10. });
    desk.touch(Touch::Up { finger: 0 });
    desk.advance(ms(1000));
    assert!(!is_black(&desk.capture(1)));

    lock(&desk);
    desk.frame();
    assert!(is_black(&desk.capture(1)));
    assert_eq!(desk.report().locked, (true, true), "a plain screen counts");
    open("after");
    secret(&desk, &mut app);
    overlay(&mut app, 0);
    desk.control(&Command::Overview { view: 1 });
    desk.control(&Command::Connect { output: "640x480".into() });
    for _ in 0..40 {
        desk.frame();
        assert!([1, 2].iter().all(|output| is_black(&desk.capture(*output))));
    }

    desk.control(&Command::Lock(false));
    desk.advance(ms(1000));
    assert!(!is_black(&desk.capture(1)), "it is all there again");
}

#[test]
fn hands_reach_nobody_before_the_lock_has_a_surface() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = secret(&desk, &mut app);
    overlay(&mut app, 0);
    point(&desk, 100., 100.);
    app.sync();
    lock(&desk);
    app.sync();
    assert!(app.last(&app.keyboard, "Leave").is_some() && app.last(&app.pointer, "Leave").is_some());
    app.forget();
    let focus = desk.report().windows;

    // A menu that the app opens now would have the keys.
    let menu = app.bare_popup(Some(&window.xdg), &app.below((50, 50), (0, 0, 100, 100)));
    menu.popup.grab(&app.seat, app.serial(&app.pointer));
    app.show_popup(&menu, (50, 50), RED);
    assert!(app.last(&menu.popup, "PopupDone").is_some());
    point(&desk, 200., 200.);
    button(&desk, true);
    button(&desk, false);
    desk.wheel(0., 3.);
    desk.touch(Touch::Down { finger: 3, x: 50., y: 50. });
    desk.touch(Touch::Move { finger: 3, x: 90., y: 50. });
    desk.touch(Touch::Up { finger: 3 });
    for code in [A, ESCAPE, SUPER, ENTER] {
        tap(&desk, code);
    }
    key(&desk, SUPER, true);
    tap(&desk, 2);
    key(&desk, SUPER, false);
    desk.swipe(Swipe::Begin { fingers: 3 });
    desk.swipe_by((0., -300.), ms(100));
    desk.swipe(Swipe::End { cancelled: false });
    desk.advance(ms(500));
    app.sync();
    for object in [app.pointer.id(), app.keyboard.id(), app.touch.id()] {
        assert_eq!(app.order(&[object]), [""; 0]);
    }
    assert_eq!(desk.report().windows, focus);

    desk.control(&Command::Lock(false));
    tap(&desk, A);
    app.sync();
    assert!(app.last(&app.keyboard, "Key {").is_some(), "it goes back");
    desk.advance(ms(1000));
    assert!(!is_black(&desk.capture(1)));
}

/// The lock comes while a button and a key are down, which go up in it.
#[test]
fn what_is_held_when_the_lock_comes_is_let_go_of() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    point(&desk, 100., 100.);
    button(&desk, true);
    key(&desk, SUPER, true);
    desk.touch(Touch::Down { finger: 0, x: 50., y: 50. });
    lock(&desk);
    app.sync();
    let last = app.last(&app.pointer, "Leave");
    assert!(last.is_some() && app.last(&app.pointer, "Released").is_none(), "it is not a click");
    assert!(app.last(&app.touch, "Cancel").is_some());
    app.forget();
    point(&desk, 200., 200.);
    button(&desk, false);
    key(&desk, SUPER, false);
    desk.touch(Touch::Up { finger: 0 });
    desk.control(&Command::Lock(false));
    desk.advance(ms(1000));
    app.sync();
    assert!(app.last(&app.pointer, "Button").is_none() && app.last(&app.touch, "Up").is_none());
    assert_eq!(desk.capture(1).at(320, 240), [0xe0, 0x1b, 0x24, 255], "the overview did not open for Super");
}

#[test]
fn a_window_in_the_hand_is_back_where_it_was_after_the_lock() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "held", (100., 100.), (100, 100), RED);
    let red = [0xe0, 0x1b, 0x24, 255];
    point(&desk, 150., 150.);
    key(&desk, SUPER, true);
    button(&desk, true);
    point(&desk, 300., 300.);
    point(&desk, 450., 350.);
    desk.advance(ms(500));
    assert_eq!(desk.capture(1).at(450, 350), red, "it is carried");
    lock(&desk);
    point(&desk, 300., 100.);
    button(&desk, false);
    key(&desk, SUPER, false);
    desk.frame();
    assert!(is_black(&desk.capture(1)));
    desk.control(&Command::Lock(false));
    desk.advance(ms(1000));
    let after = desk.capture(1);
    assert_eq!((after.at(150, 150), after.at(450, 350) == red), (red, false));
}

#[test]
fn what_an_app_has_the_pointer_carry_is_dropped_nowhere() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = secret(&desk, &mut app);
    let manager: WlDataDeviceManager = app.bind();
    let device = manager.get_data_device(&app.seat, &app.handle, ());
    for by_finger in [false, true] {
        let serial = if by_finger {
            desk.touch(Touch::Down { finger: 0, x: 50., y: 50. });
            app.sync();
            app.serial(&app.touch)
        } else {
            point(&desk, 100., 100.);
            button(&desk, true);
            app.sync();
            app.serial(&app.pointer)
        };
        let source = manager.create_data_source(&app.handle, ());
        source.offer("text/plain".into());
        let icon = app.surface();
        device.start_drag(Some(&source), &window.surface, Some(&icon), serial);
        app.paint(&icon, (40, 40), GREEN);
        icon.commit();
        app.sync();
        point(&desk, 200., 200.);
        lock(&desk);
        desk.frame();
        app.sync();
        assert!(app.last(&source, "Cancelled").is_some(), "{by_finger}: {:?}", app.told(&source));
        assert!(app.last(&source, "DndDropPerformed").is_none());
        assert!(is_black(&desk.capture(1)));
        button(&desk, false);
        desk.touch(Touch::Up { finger: 0 });
        desk.control(&Command::Lock(false));
        app.forget();
    }
}

#[test]
fn an_apps_picture_of_the_pointer_does_not_stay() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::ShowPointer);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    point(&desk, 100., 100.);
    app.sync();
    let picture = app.surface();
    let set = |app: &mut App| {
        app.pointer.set_cursor(app.serial(&app.pointer), Some(&picture), 0, 0);
        app.paint(&picture, (64, 64), GREEN);
        picture.commit();
        app.sync();
        desk.advance(ms(100));
    };
    let green = [0x2e, 0xc2, 0x7e, 255];
    set(&mut app);
    assert!(desk.capture(1).bounds(green).is_some());
    lock(&desk);
    desk.frame();
    assert_eq!(desk.capture(1).bounds(green), None);
    set(&mut app);
    point(&desk, 120., 120.);
    desk.advance(ms(100));
    assert_eq!(desk.capture(1).bounds(green), None);
    assert_eq!(desk.capture(1).bounds([0xe0, 0x1b, 0x24, 255]), None);
}

#[test]
fn only_the_last_connection_of_the_lock_ends_it() {
    let desk = Desk::start(&["640x480"]);
    let lock_of = |desk: &Desk| App::new(desk.connect_as(Client::Lock).connection.clone());
    let object = |app: &App| app.shell.as_ref().unwrap().get_lock(&app.handle, ());
    lock(&desk);
    let mut old = lock_of(&desk);
    let from_old = object(&old);
    old.sync();
    let mut new = lock_of(&desk);
    from_old.unlock();
    assert!(old.is_dead());
    assert!(desk.report().locked.0);
    let lock = object(&new);
    new.sync();
    desk.frame();
    new.sync();
    assert_eq!(covered(&new, &lock), 1);
    lock.destroy();
    new.sync();
    assert!(desk.report().locked.0, "the object is not the lock");

    let mut shell = shell(&desk);
    shell.shell.as_ref().unwrap().get_lock(&shell.handle, ()).unlock();
    assert_eq!(shell.error().0, "dwerg_shell_v1");
    assert!(desk.report().locked.0);
    assert!(!app(&desk).sees("dwerg_shell_v1"));

    let lock = object(&new);
    lock.unlock();
    new.sync();
    assert_eq!(desk.report().locked, (false, false));
}

/// They are counted over all processes of a lock, until the user is in again.
#[test]
fn after_three_wrong_tries_each_waits_longer_and_nobody_for_more_than_a_minute() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Settings { toml: "power.screensaver-style = 'blank'".into() });
    let lock_of = |desk: &Desk| {
        let app = App::new(desk.connect_as(Client::Lock).connection.clone());
        let object = app.shell.as_ref().unwrap().get_lock(&app.handle, ());
        (app, object)
    };
    let wait = |(app, object): &mut (App, DwergLockV1)| {
        app.sync();
        app.forget();
        object.wrong();
        app.sync();
        app.last(object, "Wait").unwrap().to_owned()
    };
    let seconds = |count: u32| format!("Wait {{ milliseconds: {} }}", count * 1000);
    lock(&desk);
    let mut screen = lock_of(&desk);
    for count in [0, 0, 0, 5, 10] {
        assert_eq!(wait(&mut screen), seconds(count));
        desk.advance(ms(u64::from(count) * 1000));
    }
    desk.advance(ms(3_600_000));
    // One that is under way when its process ends was wrong, and takes as long as it would have.
    screen.1.trying(30_000, 0);
    screen.0.sync();
    let mut screen = lock_of(&desk);
    desk.advance(ms(30_000));
    for count in [40, 60, 60] {
        assert_eq!(wait(&mut screen), seconds(count));
        desk.advance(ms(u64::from(count) * 1000));
    }
    // One that is over was not.
    screen.1.trying(30_000, 0);
    screen.1.trying(0, 0);
    screen.1.unlock();
    screen.0.sync();
    assert!(!desk.report().locked.0);
    lock(&desk);
    let mut screen = lock_of(&desk);
    assert_eq!(wait(&mut screen), seconds(0), "the user was in again");
}

#[test]
fn each_display_has_its_surface_and_input_on_any_of_them_is_the_locks() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    lock(&desk);
    let mut screens = App::new(desk.connect_as(Client::Lock).connection.clone());
    for output in 0..2 {
        let part = screens.part(Role::Lock, "", Some(output), (0, 0));
        screens.fill(&part, SIZE, GREEN);
    }
    desk.frame();
    for (output, x) in [(1, 100.), (2, 740.)] {
        assert_eq!(desk.capture(output).at(300, 200), [0x2e, 0xc2, 0x7e, 255]);
        screens.forget();
        point(&desk, x, 100.);
        button(&desk, true);
        button(&desk, false);
        screens.sync();
        assert!(screens.last(&screens.pointer, "Button").is_some(), "{output}");
    }
    tap(&desk, A);
    screens.sync();
    assert!(screens.last(&screens.keyboard, "Key {").is_some());
    // Without a lock there is nothing that such a surface could be.
    desk.control(&Command::Lock(false));
    desk.frame();
    assert_eq!(desk.capture(1).at(300, 200), [0xe0, 0x1b, 0x24, 255]);
    let part = screens.part(Role::Lock, "", Some(0), (0, 0));
    assert_eq!(screens.last(&part.role, "Finished"), Some("Finished"));
}

#[test]
fn a_frame_from_before_the_lock_that_is_seen_after_it_does_not_count() {
    // Drawing takes most of a refresh, so a frame is on its way for long.
    let desk = Desk::start(&["640x480+takes=4x8"]);
    let mut app = app(&desk);
    let window = secret(&desk, &mut app);
    desk.advance(ms(100));
    desk.control(&Command::Reset);
    app.paint(&window.surface, SIZE, GREEN);
    window.surface.commit();
    app.sync();
    let drawn = |desk: &Desk| desk.report().frames.last().map(|frame| frame.shown_at);
    while drawn(&desk).is_none() {
        desk.advance(ms(1));
    }
    let seen = drawn(&desk).unwrap();
    assert!(desk.report().now < seen);
    lock(&desk);
    while desk.report().now <= seen {
        desk.advance(ms(1));
        assert_eq!(desk.report().locked, (true, false), "the old frame is seen, and is all there is");
    }
    desk.advance(ms(40));
    assert_eq!(desk.report().locked, (true, true));
    assert!(is_black(&desk.capture(1)));
}

#[test]
fn a_frame_that_is_held_back_does_not_count() {
    let desk = Desk::start(&["640x480+holds=2x3"]);
    desk.advance(ms(100));
    lock(&desk);
    let frames = || desk.report().frames.len();
    desk.control(&Command::Reset);
    while frames() < 3 {
        desk.control(&Command::ShowPointer);
        point(&desk, frames() as f64, 5.);
        desk.advance(ms(17));
        if frames() < 4 {
            assert_eq!(desk.report().locked, (true, false), "{}", frames());
        }
    }
    point(&desk, 50., 5.);
    desk.advance(ms(40));
    assert_eq!(desk.report().locked, (true, true));
}

#[test]
fn a_display_owes_the_lock_only_while_the_session_has_the_seat() {
    let desk = Desk::start(&["640x480+fails=2x20"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    desk.advance(ms(1000));
    lock(&desk);
    desk.advance(ms(800));
    desk.control(&Command::Away(true));
    desk.advance(ms(2300));
    let error = "a display does not show the lock";
    assert!(!desk.log().contains(error));
    assert_eq!(desk.report().locked, (true, false));
    desk.control(&Command::Away(false));
    desk.advance(ms(950));
    assert!(!desk.log().contains(error));
    desk.advance(ms(150));
    assert!(desk.log().contains(error));
    assert_eq!(desk.report().locked, (true, true));
}

#[test]
fn a_display_that_refuses_frames_is_tried_until_it_shows_the_lock() {
    // More often than anything else is tried again.
    let desk = Desk::start(&["640x480+fails=2x20"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    desk.advance(ms(1000));
    lock(&desk);
    desk.advance(ms(900));
    assert_eq!(desk.report().locked, (true, false));
    // Then it is switched off, with what is on it, and tried again for as long as it takes.
    desk.advance(ms(200));
    assert_eq!(desk.report().locked, (true, true));
    desk.advance(ms(1000));
    assert_eq!(desk.report().locked, (true, false), "it is lit again and refuses that too");
    desk.advance(ms(60_000));
    assert_eq!(desk.report().locked, (true, true));
    assert!(is_black(&desk.capture(1)));
    desk.control(&Command::Lock(false));
    desk.advance(ms(100));
    assert!(!is_black(&desk.capture(1)));
}

#[test]
fn a_display_that_was_switched_off_for_the_lock_is_lit_when_the_user_is_in() {
    let desk = Desk::start(&["640x480+fails=2x30"]);
    let is_on = || desk.report().outputs[0].on;
    desk.advance(ms(100));
    lock(&desk);
    desk.advance(ms(1100));
    assert!(!is_on());
    desk.control(&Command::Lock(false));
    assert!(is_on());
}

#[test]
fn a_panel_that_the_lock_put_out_stays_off_behind_its_lid() {
    for unlocks in [false, true] {
        let desk = Desk::start(&["640x480+notch=60x20+fails=2x30", "800x600"]);
        desk.advance(ms(100));
        lock(&desk);
        desk.advance(ms(1100));
        assert_eq!(desk.report().outputs.iter().map(|output| output.on).collect::<Vec<_>>(), [false, true]);
        desk.control(&Command::Lid(true));
        if unlocks {
            desk.control(&Command::Lock(false));
            lock(&desk);
        }
        desk.advance(ms(2000));
        assert_eq!(desk.report().locked, (true, true), "the panel is lit where nobody sees it");
        desk.control(&Command::Lid(false));
        assert!(desk.report().outputs.iter().all(|output| output.on));
    }
}

#[test]
fn a_panel_that_is_still_on_behind_its_lid_is_waited_for() {
    let desk = Desk::start(&["640x480+notch=60x20+stays", "800x600"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    desk.control(&Command::Lid(true));
    lock(&desk);
    desk.advance(ms(100));
    assert_eq!(desk.report().locked, (true, false), "the kernel would light it with the session when it wakes");
    desk.control(&Command::Lid(false));
    desk.advance(ms(100));
    assert_eq!(desk.report().locked, (true, true));
}

#[test]
fn a_display_that_comes_shows_it_too_before_all_do() {
    let desk = Desk::start(&["640x480"]);
    lock(&desk);
    let mut screens = App::new(desk.connect_as(Client::Lock).connection.clone());
    let object = screens.shell.as_ref().unwrap().get_lock(&screens.handle, ());
    desk.frame();
    screens.sync();
    assert_eq!(covered(&screens, &object), 1);
    desk.control(&Command::Connect { output: "640x480".into() });
    assert_eq!(desk.report().locked, (true, false));
    desk.frame();
    screens.sync();
    assert_eq!(covered(&screens, &object), 2);
    desk.control(&Command::Disconnect { output: 2 });
    assert_eq!(desk.report().locked, (true, true));
    desk.control(&Command::Disconnect { output: 1 });
    assert_eq!(desk.report().locked, (true, true), "there is nothing to show it on");
}

#[test]
fn a_display_that_went_off_has_to_show_the_lock_again() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    lock(&desk);
    desk.advance(ms(40));
    assert_eq!(desk.report().locked, (true, true));
    desk.control(&Command::Power { output: 1, on: false });
    desk.advance(ms(40));
    desk.control(&Command::Power { output: 1, on: true });
    assert_eq!(desk.report().locked, (true, false));
    desk.advance(ms(1000));
    assert_eq!(desk.report().locked, (true, true));
}

#[test]
fn a_display_that_is_off_is_not_waited_for_and_shows_nothing_of_the_session_when_it_goes_on() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    desk.advance(ms(100));
    desk.control(&Command::Power { output: 1, on: false });
    lock(&desk);
    desk.advance(ms(40));
    assert_eq!(desk.report().locked, (true, true));
    desk.control(&Command::Power { output: 1, on: true });
    assert_eq!(desk.report().locked, (true, false), "it has an old picture first");
    desk.advance(ms(40));
    assert_eq!(desk.report().locked, (true, true));
    assert!(is_black(&desk.capture(1)));
}

#[path = "../../crates/dwerg-setup/tests/logind/mod.rs"]
#[expect(clippy::duplicate_mod, reason = "the greeter test keeps its logind fixture private")]
#[allow(dead_code, reason = "only the sessions and the login screen are needed")]
mod switching;

#[test]
fn switch_user_from_the_password_prompt() {
    for (count, theme) in [(1, "light"), (2, "light"), (2, "dark")] {
        switch_from_prompt(count, theme, false);
    }
}

#[test]
fn a_failed_switch_says_nothing_of_the_password_with_fingerprints_enabled() {
    switch_from_prompt(2, "dark", true);
}

fn with_switch(
    count: usize,
    theme: &str,
    fingers: bool,
    displays: &[&str],
    check: impl FnOnce(&Desk, &switching::Logind, &dyn Fn()),
) {
    use crate::{notices::Bus, settings_app::users::accounts};
    use dwerg_test::{DeskOptions, program};
    use switching::{Logind, One};

    let bus = Bus::start();
    let logind = Logind::default();
    let (_accounts, calls) = async_io::block_on(accounts::start(&bus.address, count));
    let _machine = async_io::block_on(async {
        let machine = logind.on(&bus.address).await;
        logind.opens(&machine, One::greeter("2")).await;
        logind.opens(&machine, One { is_locked: true, ..One::desktop("1", 1000, "own") }).await;
        machine
    });
    let config = tempfile::tempdir().unwrap();
    let folder = config.path().join("dwerg");
    std::fs::create_dir(&folder).unwrap();
    let mut settings = format!("appearance.style = \"{theme}\"");
    if !fingers {
        settings.push_str("\nlock.fingerprint = false");
    }
    std::fs::write(folder.join("settings.toml"), settings).unwrap();
    let desk = Desk::with(DeskOptions {
        outputs: displays.iter().map(|display| (*display).into()).collect(),
        clock: dwerg_comp::ClockKind::Real,
        shell: Vec::new(),
    });
    desk.control(&Command::LockProgram(vec![
        "env".into(),
        format!("DBUS_SYSTEM_BUS_ADDRESS={}", bus.address),
        format!("XDG_CONFIG_HOME={}", config.path().display()),
        "XDG_SESSION_ID=1".into(),
        program("dwerg-shell").display().to_string(),
        "--lock".into(),
    ]));
    desk.control(&Command::AskLock);
    desk.until("the lock reads the accounts", |_| calls.try_recv().is_ok());
    desk.until("the lock is drawn", |r| r.surfaces.iter().any(|s| s.picture.is_some()));
    let wake = || {
        tap(&desk, 57);
        desk.until("the prompt reads the accounts again", |_| calls.try_recv().is_ok());
    };
    check(&desk, &logind, &wake);
}

fn switch_prompt(desk: &Desk) -> Image {
    let picture = || desk.capture(1).part((130, 280, 540, 360));
    let mut last = picture();
    let mut same = 0;
    while same < 10 {
        std::thread::sleep(ms(50));
        let next = picture();
        same = if next == last { same + 1 } else { 0 };
        last = next;
    }
    last
}

fn switch_from_prompt(count: usize, theme: &str, fingers: bool) {
    use dwerg_test::golden;
    with_switch(count, theme, fingers, &["800x720"], |desk, logind, wake| {
        wake();
        let before = switch_prompt(desk);
        tap(desk, 15);
        let focused = switch_prompt(desk);
        if count == 1 {
            assert_eq!(before, focused);
            assert!(focused.part((200, 174, 140, 44)).pixels.as_chunks::<4>().0.iter().all(|p| p[..3] == [0; 3]));
            tap(desk, ENTER);
            assert!(logind.take().is_empty());
            return;
        }
        assert_ne!(before, focused);
        if !fingers {
            golden!("shell", &format!("lock-switch-{theme}"), focused);
        }
        if theme == "dark" {
            logind.change("2", |one| one.class = "user");
            tap(desk, 57);
            let failed = switch_prompt(desk);
            assert_ne!(focused, failed);
            if fingers {
                assert!(!is_black(&failed.part((0, 232, 540, 15))));
                tap(desk, A);
                let typed = switch_prompt(desk);
                assert_ne!(typed.part((0, 125, 540, 37)), failed.part((0, 125, 540, 37)));
                // The shared PAM fixture can add a reader. Only the alert line and its gap should disappear.
                assert_eq!(failed.part((0, 261, 540, 99)), typed.part((0, 230, 540, 99)));
            } else {
                golden!("shell", "lock-switch-failed", failed);
            }
            assert!(desk.report().locked.0);
            logind.change("2", |one| one.class = "greeter");
            crate::a11y::tap(desk, 400., 476.);
        } else {
            tap(desk, ENTER);
        }
        desk.until("the login screen is active", |_| logind.seen() == "2");
        assert_eq!(logind.take(), ["lock 1", "activate 2"]);
        assert!(logind.is_locked("1") && desk.report().locked.0);
    });
}

#[test]
fn the_prompt_checks_for_a_login_screen_each_time_it_wakes() {
    with_switch(2, "dark", false, &["800x720"], |desk, logind, wake| {
        wake();
        let ready = switch_prompt(desk);
        tap(desk, ESCAPE);
        logind.change("2", |one| one.class = "user");
        wake();
        let hidden = switch_prompt(desk);
        assert_ne!(ready, hidden);
        tap(desk, 15);
        assert_eq!(hidden, switch_prompt(desk));
        tap(desk, ESCAPE);
        logind.change("2", |one| one.class = "greeter");
        wake();
        assert_eq!(ready, switch_prompt(desk));
    });
}

#[test]
fn a_short_display_has_room_for_every_note_with_switch_user() {
    with_switch(2, "dark", false, &["800x720", "640x420"], |desk, logind, wake| {
        wake();
        switch_prompt(desk);
        tap(desk, 58);
        tap(desk, 15);
        logind.change("2", |one| one.class = "user");
        tap(desk, 57);
        switch_prompt(desk);
        let short = desk.capture(2);
        // The button, the failure and Caps Lock fit above the space for the remaining notes.
        let lit = |y| (0..640).any(|x| short.at(x, y) != BLACK);
        assert!((234..278).any(lit) && (292..307).any(lit) && (320..344).any(lit));
        assert!(!(365..420).any(lit));
    });
}

#[test]
fn the_entry_keeps_the_keyboard_when_the_focused_switch_disappears() {
    with_switch(2, "dark", false, &["800x720"], |desk, logind, wake| {
        wake();
        let ready = switch_prompt(desk);
        tap(desk, ESCAPE);
        switch_prompt(desk);
        logind.change("2", |one| one.class = "user");
        logind.keeps_silent(1);
        wake();
        tap(desk, 15);
        let button = |image: &Image| image.part((200, 174, 140, 44));
        let focused = switch_prompt(desk);
        assert_ne!(button(&focused), button(&ready));
        assert!(!is_black(&button(&focused)));
        desk.until("the button disappears", |_| is_black(&desk.capture(1).part((330, 454, 140, 44))));
        let hidden = switch_prompt(desk);
        tap(desk, A);
        let typed = switch_prompt(desk);
        assert_ne!(hidden, typed);
        tap(desk, ESCAPE);
        assert_ne!(typed, switch_prompt(desk));
    });
}

#[test]
fn the_name_and_entry_fit_above_the_keyboard_on_a_short_display() {
    with_switch(2, "dark", false, &["640x420"], |desk, _, wake| {
        wake();
        desk.until("the switch is visible", |_| !is_black(&desk.capture(1).part((250, 234, 140, 44))));
        crate::a11y::tap(desk, 320., 200.);
        desk.until("the keyboard opens", |_| !is_black(&desk.capture(1).part((0, 350, 640, 70))));
        desk.until("the name and entry fit", |_| {
            let frame = desk.capture(1);
            let visible = |y, h| !is_black(&frame.part((200, y, 240, h)));
            visible(2, 15) && !visible(18, 4) && visible(24, 34) && visible(64, 44)
        });
    });
}

#[test]
fn releasing_a_switch_key_after_failure_does_not_ask_again() {
    for code in [57, ENTER] {
        with_switch(2, "dark", false, &["800x720"], |desk, logind, wake| {
            wake();
            switch_prompt(desk);
            tap(desk, 15);
            logind.change("2", |one| one.class = "user");
            key(desk, code, true);
            let failed = switch_prompt(desk);
            assert!(!is_black(&failed.part((0, 232, 540, 15))));
            logind.change("2", |one| one.class = "greeter");
            key(desk, code, false);
            assert_eq!(failed, switch_prompt(desk));
            assert!(logind.take().is_empty());
        });
    }
}

#[test]
fn a_switch_failure_leaves_the_notes_above_the_short_keyboard() {
    with_switch(2, "dark", true, &["640x420"], |desk, logind, wake| {
        wake();
        desk.until("the switch is visible", |_| !is_black(&desk.capture(1).part((250, 234, 140, 44))));
        crate::a11y::tap(desk, 320., 200.);
        desk.until("the keyboard opens", |_| !is_black(&desk.capture(1).part((0, 350, 640, 70))));
        tap(desk, 58);
        tap(desk, 15);
        logind.change("2", |one| one.class = "user");
        tap(desk, 57);
        desk.until("the failure is visible", |_| !is_black(&desk.capture(1).part((180, 115, 280, 14))));
        let mut frame = desk.capture(1);
        desk.until("the notes have settled", |_| {
            std::thread::sleep(ms(250));
            let next = desk.capture(1);
            let same = frame == next;
            frame = next;
            same
        });
        assert!(is_black(&frame.part((100, 206, 440, 10))));
        let path = format!("artifacts/golden/shell/{}/lock-switch-short.png", std::env::consts::ARCH);
        dwerg_test::golden::write(&dwerg_test::root().join(path), &frame).unwrap();
    });
}

#[test]
fn a_lock_asked_for_off_the_seat_takes_input_and_covers_the_first_frames_back() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    overlay(&mut app, 1);
    desk.advance(ms(1000));
    for output in [1, 2] {
        assert!(!is_black(&desk.capture(output)));
    }
    desk.control(&Command::Away(true));
    lock(&desk);
    app.sync();
    app.forget();
    for away in [true, false] {
        if !away {
            desk.control(&Command::Away(false));
        }
        point(&desk, 80., 80.);
        button(&desk, true);
        button(&desk, false);
        tap(&desk, A);
        app.sync();
        assert_eq!(app.order(&[app.pointer.id(), app.keyboard.id()]), [""; 0]);
    }
    desk.frame();
    for output in [1, 2] {
        assert!(is_black(&desk.capture(output)));
    }
}

#[test]
fn the_window_does_not_inherit_enter_from_the_lock() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    secret(&desk, &mut app);
    lock(&desk);
    let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
    let lock = screen.shell.as_ref().unwrap().get_lock(&screen.handle, ());
    let part = screen.part(Role::Lock, "", Some(0), (0, 0));
    screen.fill(&part, SIZE, GREEN);
    desk.frame();
    app.sync();
    app.forget();
    key(&desk, ENTER, true);
    screen.sync();
    assert!(screen.last(&screen.keyboard, "Key {").is_some());
    lock.unlock();
    screen.sync();
    desk.advance(ms(1000));
    app.sync();
    let entered = app.last(&app.keyboard, "Enter");
    assert!(entered.is_some_and(|enter| enter.contains("keys: []")), "{entered:?}");
    key(&desk, ENTER, false);
    app.sync();
    assert!(app.last(&app.keyboard, "Key {").is_none());
    tap(&desk, ENTER);
    app.sync();
    assert_eq!(app.told(&app.keyboard).iter().filter(|e| e.starts_with("Key {")).count(), 2);
}
