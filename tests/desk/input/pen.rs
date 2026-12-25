//! A pen on a drawing tablet: apps that know one, and apps that take it for a mouse.

use dwerg_comp::control::{Pen, Touch};
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2, zwp_tablet_seat_v2::ZwpTabletSeatV2, zwp_tablet_tool_v2::ZwpTabletToolV2,
};
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;

use super::*;
use crate::{
    protocols::cursor,
    windows::{
        BLUE, GREEN, RED, app,
        client::{App, Made},
        rgba, window_at,
    },
};

const STYLUS: u32 = 0x14b;

fn pen(desk: &Desk, pen: Pen) {
    desk.control(&Command::Pen(pen));
}

fn go(desk: &Desk, x: f64, y: f64, pressure: f64) {
    pen(desk, Pen::Move { x, y, pressure });
}

pub fn tablets(app: &mut App) -> ZwpTabletSeatV2 {
    let seat = app.bind::<ZwpTabletManagerV2>().get_tablet_seat(&app.seat, &app.handle, ());
    app.sync();
    seat
}

pub fn tool(app: &mut App, seat: &ZwpTabletSeatV2) -> ZwpTabletToolV2 {
    app.sync();
    let made = app.made(seat).into_iter().rev();
    made.filter_map(|made| if let Made::Tool(tool) = made { Some(tool) } else { None }).next().expect("no tool")
}

/// What an object was told since the last time, without what differs from run to run.
pub fn told(app: &mut App, of: &impl wayland_client::Proxy) -> Vec<String> {
    app.sync();
    let short = |event: &str| {
        let name = event.split([' ', '(']).next().unwrap().to_owned();
        let after = |name: &str| event.split(&format!(" {name}: ")).nth(1)?.split([',', ' ', '}']).next();
        let values = ["surface_x", "surface_y", "x", "y", "pressure", "button"].into_iter().filter_map(after);
        let state =
            if event.contains("(Pressed)") { Some("down") } else { event.contains("(Released)").then_some("up") };
        let words: Vec<_> = values.chain(state).map(str::to_owned).collect();
        [vec![name], words].concat().join(" ")
    };
    let told = app.told(of).into_iter().map(short).collect();
    app.forget();
    told
}

#[test]
fn an_app_that_knows_tablets_hears_of_the_pen_and_not_of_a_pointer() {
    let desk = Desk::start(&["640x480"]);
    let [mut paints, mut other] = [app(&desk), app(&desk)];
    let seat = tablets(&mut paints);
    window_at(&desk, &mut paints, "paints", (100., 100.), (200, 200), GREEN);
    window_at(&desk, &mut other, "other", (400., 100.), (200, 200), BLUE);
    paints.forget();
    other.forget();

    pen(&desk, Pen::Near { x: 150., y: 160. });
    let tool = tool(&mut paints, &seat);
    let about = ["Type", "HardwareSerial", "HardwareIdWacom", "Capability", "Done"];
    let comes = ["ProximityIn", "Motion 50.0 60.0", "Pressure 0", "Frame"];
    assert_eq!(told(&mut paints, &tool), [&about[..], &comes[..]].concat());

    // How hard it is pressed comes with where, and the window it draws in has the keyboard.
    go(&desk, 151., 160., 0.5);
    pen(&desk, Pen::Tip { down: true });
    paints.sync();
    assert!(paints.last(&paints.keyboard, "Enter").is_some());
    assert_eq!(
        told(&mut paints, &tool),
        ["Motion 51.0 60.0", "Pressure 32767", "Frame", "Motion 51.0 60.0", "Down", "Frame"]
    );

    // A line that goes on over another window stays with the one it began in.
    go(&desk, 450., 160., 1.);
    assert_eq!(told(&mut paints, &tool), ["Motion 350.0 60.0", "Pressure 65535", "Frame"]);
    let mouse = other.pointer.clone();
    assert_eq!(told(&mut other, &mouse), [""; 0]);
    pen(&desk, Pen::Tip { down: false });
    let ends = told(&mut paints, &tool);
    assert_eq!(&ends[ends.len() - 5..], ["Up", "Motion 350.0 60.0", "Frame", "ProximityOut", "Frame"]);
    assert_eq!(told(&mut other, &mouse), ["Enter 50.0 60.0", "Frame"]);

    let pointer = paints.pointer.clone();
    assert_eq!(told(&mut paints, &pointer), [""; 0]);
}

#[test]
fn an_app_that_knows_no_tablets_hears_of_a_mouse() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    app.forget();
    let pointer = app.pointer.clone();
    pen(&desk, Pen::Near { x: 150., y: 160. });
    assert_eq!(told(&mut app, &pointer), ["Enter 50.0 60.0", "Frame"]);
    pen(&desk, Pen::Tip { down: true });
    go(&desk, 320., 160., 1.);
    pen(&desk, Pen::Tip { down: false });
    let events = told(&mut app, &pointer);
    let buttons = |events: &[String]| -> Vec<String> {
        events.iter().filter(|event| event.starts_with("Button")).cloned().collect()
    };
    assert_eq!(buttons(&events), ["Button 272 down", "Button 272 up"]);
    assert!(events.contains(&"Motion 220.0 60.0".to_owned()), "what it is pressed on keeps it: {events:?}");

    // The one at its side opens a menu, and what is down when the tablet is pulled out does not stay so.
    go(&desk, 150., 160., 0.);
    pen(&desk, Pen::Button { code: STYLUS, pressed: true });
    pen(&desk, Pen::Gone);
    assert_eq!(buttons(&told(&mut app, &pointer)), ["Button 273 down", "Button 273 up"]);
    // Nothing comes of a pen that is not near.
    pen(&desk, Pen::Tip { down: true });
    go(&desk, 160., 160., 0.);
    assert_eq!(told(&mut app, &pointer), [""; 0]);
}

#[test]
fn a_pen_that_closes_a_menu_draws_nothing_with_that() {
    let desk = Desk::start(&["640x480"]);
    let [mut paints, mut other] = [app(&desk), app(&desk)];
    let seat = tablets(&mut paints);
    window_at(&desk, &mut paints, "paints", (100., 100.), (200, 200), GREEN);
    let window = window_at(&desk, &mut other, "other", (400., 100.), (100, 100), BLUE);
    crate::windows::click(&desk, 420., 120.);
    other.sync();
    let popup = other.bare_popup(Some(&window.xdg), &other.below((50, 50), (0, 0, 10, 10)));
    popup.popup.grab(&other.seat, other.serial(&other.pointer));
    other.show_popup(&popup, (50, 50), RED);

    pen(&desk, Pen::Near { x: 150., y: 160. });
    pen(&desk, Pen::Tip { down: true });
    pen(&desk, Pen::Tip { down: false });
    let tool = tool(&mut paints, &seat);
    other.sync();
    assert!(other.last(&popup.popup, "PopupDone").is_some());
    let events = told(&mut paints, &tool);
    assert!(!events.contains(&"Down".to_owned()), "{events:?}");
    pen(&desk, Pen::Tip { down: true });
    assert!(told(&mut paints, &tool).contains(&"Down".to_owned()), "the next one does");
}

#[test]
fn the_pointer_looks_as_the_app_wants_it_below_its_pen() {
    let desk = cursor::with_pointer(&["640x480"]);
    let mut paints = app(&desk);
    let seat = tablets(&mut paints);
    window_at(&desk, &mut paints, "paints", (100., 100.), (200, 200), GREEN);
    pen(&desk, Pen::Near { x: 150., y: 160. });
    let tool = tool(&mut paints, &seat);
    let picture = paints.surface();
    tool.set_cursor(paints.serial(&tool), Some(&picture), 5, 5);
    paints.paint(&picture, (10, 10), BLUE);
    picture.commit();
    paints.sync();
    let bounds = |color| move |image: &dwerg_test::Image| image.bounds(rgba(color));
    let image = cursor::once(&desk, 1, |image| bounds(BLUE)(image).is_some());
    assert_eq!(bounds(BLUE)(&image), Some([145., 155., 10., 10.]));
    // Beside the window it is the usual one again.
    go(&desk, 400., 160., 0.);
    let image = cursor::once(&desk, 1, |image| bounds(RED)(image).is_some());
    assert_eq!(bounds(BLUE)(&image), None);
}

#[test]
fn a_pen_that_only_hovers_leaves_the_super_key_alone() {
    let desk = Desk::start(&["640x480"]);
    done(&desk);
    key(&desk, SUPER, true);
    pen(&desk, Pen::Near { x: 150., y: 160. });
    go(&desk, 160., 160., 0.);
    pen(&desk, Pen::Gone);
    key(&desk, SUPER, false);
    assert_eq!(done(&desk), ["overview"]);
    close_overview(&desk);
    pen(&desk, Pen::Near { x: 150., y: 160. });
    key(&desk, SUPER, true);
    pen(&desk, Pen::Tip { down: true });
    pen(&desk, Pen::Tip { down: false });
    key(&desk, SUPER, false);
    assert_eq!(done(&desk), [""; 0]);
}

#[test]
fn an_app_that_hangs_below_a_pen_survives_and_hears_where_it_is_at_the_end() {
    let desk = Desk::start(&["640x480"]);
    let mut paints = app(&desk);
    let seat = tablets(&mut paints);
    window_at(&desk, &mut paints, "paints", (100., 100.), (200, 200), GREEN);
    pen(&desk, Pen::Near { x: 150., y: 160. });
    let tool = tool(&mut paints, &seat);
    paints.forget();
    for _ in 0..20 {
        often(&desk, 2000, Command::Pen(Pen::Move { x: 160., y: 160., pressure: 0.5 }));
    }
    go(&desk, 170., 160., 1.);
    paints.sync();
    desk.advance(ms(100));
    let events = told(&mut paints, &tool);
    assert!(events.len() < 9000, "{} events", events.len());
    assert_eq!(&events[events.len() - 3..], ["Motion 70.0 60.0", "Pressure 65535", "Frame"]);
    // What it does with the tip comes after all of the way.
    pen(&desk, Pen::Tip { down: true });
    assert!(told(&mut paints, &tool).contains(&"Down".to_owned()));
}

#[test]
fn a_pen_that_draws_leaves_the_app_when_the_session_is_locked() {
    let desk = cursor::with_pointer(&["640x480"]);
    let mut paints = app(&desk);
    let seat = tablets(&mut paints);
    window_at(&desk, &mut paints, "paints", (100., 100.), (200, 200), GREEN);
    pen(&desk, Pen::Near { x: 150., y: 160. });
    let tool = tool(&mut paints, &seat);
    let picture = paints.surface();
    paints.paint(&picture, (10, 10), BLUE);
    picture.commit();
    pen(&desk, Pen::Tip { down: true });
    let serial = paints.serial(&tool);
    paints.sync();
    paints.forget();
    desk.control(&Command::Lock(true));
    let ends = told(&mut paints, &tool);
    assert!(ends.contains(&"Up".to_owned()) && ends.contains(&"ProximityOut".to_owned()), "{ends:?}");

    go(&desk, 170., 160., 1.);
    pen(&desk, Pen::Tip { down: false });
    pen(&desk, Pen::Gone);
    pen(&desk, Pen::Near { x: 150., y: 160. });
    pen(&desk, Pen::Tip { down: true });
    tool.set_cursor(serial, Some(&picture), 5, 5);
    assert_eq!(told(&mut paints, &tool), [""; 0]);
    let image = cursor::once(&desk, 1, |image| image.bounds(rgba(RED)).is_some());
    assert_eq!(image.bounds(rgba(BLUE)), None, "nor does it say what the pointer looks like");

    desk.control(&Command::Lock(false));
    pen(&desk, Pen::Tip { down: false });
    go(&desk, 160., 160., 0.);
    assert!(told(&mut paints, &tool).contains(&"Motion 60.0 60.0".to_owned()));
}

const SUPER: u32 = 125;

fn place(desk: &Desk, window: u32) -> [f64; 4] {
    desk.report().places.into_iter().find(|(id, _)| *id == window).expect("no such window").1
}

/// Presses the pen on a window of an app that knows tablets, and gives the serial of that.
fn pressed(desk: &Desk, app: &mut App, seat: &ZwpTabletSeatV2, x: f64, y: f64) -> (ZwpTabletToolV2, u32) {
    pen(desk, Pen::Near { x, y });
    let tool = tool(app, seat);
    pen(desk, Pen::Tip { down: true });
    app.sync();
    let serial = app.serial(&tool);
    app.forget();
    (tool, serial)
}

#[test]
fn a_pen_moves_a_window_whose_app_knows_tablets_until_it_is_lifted_or_gone_or_the_session_locks() {
    let ends: [fn(&Desk); 3] = [
        |desk| pen(desk, Pen::Tip { down: false }),
        |desk| pen(desk, Pen::Gone),
        |desk| drop(desk.control(&Command::Lock(true))),
    ];
    for (end, ends) in ends.into_iter().enumerate() {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let seat = tablets(&mut app);
        let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 300), GREEN);
        let (tool, serial) = pressed(&desk, &mut app, &seat, 150., 120.);
        window.toplevel._move(&app.seat, serial);
        app.sync();
        // The app has nothing to draw with while its window is in the hand.
        assert_eq!(told(&mut app, &tool), ["Pressure 0", "Up", "ProximityOut", "Frame"], "{end}");
        go(&desk, 250., 170., 1.);
        assert_eq!(place(&desk, 1), [200., 150., 400., 300.], "{end}");
        assert_eq!(told(&mut app, &tool), [""; 0], "{end}");
        ends(&desk);
        let left = place(&desk, 1);
        go(&desk, 350., 270., 0.);
        assert_eq!(place(&desk, 1), left, "{end}: it is let go");
        if end == 0 {
            // And the pen is one that draws again.
            assert_eq!(told(&mut app, &tool)[0], "ProximityIn");
            pen(&desk, Pen::Tip { down: true });
            assert!(told(&mut app, &tool).contains(&"Down".to_owned()));
        }
    }
}

#[test]
fn a_pen_pulls_the_border_of_a_window_whose_app_knows_tablets() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let seat = tablets(&mut app);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 300), GREEN);
    let (_, serial) = pressed(&desk, &mut app, &seat, 495., 200.);
    window.toplevel.resize(&app.seat, serial, ResizeEdge::Right);
    app.sync();
    go(&desk, 545., 200., 1.);
    desk.frame();
    app.sync();
    let asked = app.last(&window.toplevel, "Configure {").unwrap();
    assert!(asked.contains("width: 450") && asked.contains("height: 300"), "{asked}");
    app.ack(&window.xdg);
    app.paint(&window.surface, (450, 300), GREEN);
    window.surface.commit();
    app.sync();
    assert_eq!(place(&desk, 1), [100., 100., 450., 300.]);
    pen(&desk, Pen::Tip { down: false });
    go(&desk, 595., 200., 0.);
    desk.frame();
    assert_eq!(place(&desk, 1), [100., 100., 450., 300.]);
}

#[test]
fn only_the_app_the_pen_is_pressed_in_moves_its_window_with_that() {
    let desk = Desk::start(&["1280x800"]);
    let [mut app, mut other] = [app(&desk), app(&desk)];
    let seat = tablets(&mut app);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 300), GREEN);
    let theirs = window_at(&desk, &mut other, "other", (700., 100.), (400, 300), BLUE);
    let (_, serial) = pressed(&desk, &mut app, &seat, 150., 120.);
    theirs.toplevel._move(&other.seat, serial);
    other.sync();
    go(&desk, 250., 170., 1.);
    assert_eq!(place(&desk, 2), [700., 100., 400., 300.]);
    pen(&desk, Pen::Tip { down: false });
    window.toplevel._move(&app.seat, serial);
    app.sync();
    go(&desk, 350., 270., 0.);
    assert_eq!(place(&desk, 1), [100., 100., 400., 300.], "nor with a press that is over");
}

#[test]
fn super_and_a_pen_do_what_super_and_a_mouse_do_in_every_app() {
    for knows in [true, false] {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let seat = knows.then(|| tablets(&mut app));
        window_at(&desk, &mut app, "app", (100., 100.), (400, 300), GREEN);
        pen(&desk, Pen::Near { x: 200., y: 200. });
        desk.control(&Command::Key { code: SUPER, pressed: true });
        app.sync();
        app.forget();
        pen(&desk, Pen::Tip { down: true });
        go(&desk, 260., 230., 1.);
        assert_eq!(place(&desk, 1), [160., 130., 400., 300.], "{knows}");
        pen(&desk, Pen::Tip { down: false });
        go(&desk, 300., 300., 0.);
        assert_eq!(place(&desk, 1), [160., 130., 400., 300.], "{knows}");
        if let Some(seat) = seat {
            let tool = tool(&mut app, &seat);
            assert!(!told(&mut app, &tool).contains(&"Down".to_owned()), "it draws nothing");
        }
        desk.control(&Command::Key { code: SUPER, pressed: false });
    }
}

#[test]
fn a_stroke_ends_when_its_display_goes() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    let seat = tablets(&mut app);
    window_at(&desk, &mut app, "app", (700., 100.), (200, 200), GREEN);
    let (tool, _) = pressed(&desk, &mut app, &seat, 750., 150.);
    let touch = app.touch.clone();
    desk.control(&Command::Touch(Touch::Down { finger: 0, x: 850., y: 150. }));
    app.sync();
    app.forget();
    desk.control(&Command::Disconnect { output: 2 });
    app.sync();
    assert_eq!(app.told(&touch).iter().filter(|event| event.starts_with("Cancel")).count(), 1);
    let events = told(&mut app, &tool);
    assert!(events.contains(&"Up".to_owned()) && events.contains(&"ProximityOut".to_owned()), "{events:?}");
}

#[test]
fn a_stroke_goes_on_when_another_display_goes() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    let seat = tablets(&mut app);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let (tool, _) = pressed(&desk, &mut app, &seat, 150., 150.);
    desk.control(&Command::Disconnect { output: 2 });
    let events = told(&mut app, &tool);
    assert!(!events.contains(&"Up".to_owned()), "{events:?}");
    go(&desk, 160., 150., 1.);
    assert_eq!(told(&mut app, &tool), ["Motion 60.0 50.0", "Pressure 65535", "Frame"]);
}
