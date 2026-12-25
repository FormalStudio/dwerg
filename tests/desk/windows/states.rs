//! What windows ask to be, what size they get, and what is left when they go.

use dwerg_test::Desk;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;

use super::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    ms, plain, rgba, window_at,
};

/// The size and the states of the last configure of a window.
fn configured(app: &App, window: &Window) -> String {
    app.last(&window.toplevel, "Configure ").unwrap().to_owned()
}

fn is_sized(app: &App, window: &Window, (width, height): (i32, i32)) -> bool {
    configured(app, window).starts_with(&format!("Configure {{ width: {width}, height: {height},"))
}

/// Acknowledges the last configure with a picture.
fn answer(app: &mut App, window: &Window, size: (i32, i32)) {
    app.ack(&window.xdg);
    app.paint(&window.surface, size, GREEN);
    window.surface.commit();
    app.sync();
}

#[test]
fn a_window_that_opened_with_the_size_of_a_state_chooses_its_own_when_it_leaves_it() {
    type Ask = fn(&XdgToplevel);
    let states: [(Ask, Ask); 2] = [
        (XdgToplevel::set_maximized, XdgToplevel::unset_maximized),
        (|window| window.set_fullscreen(None), XdgToplevel::unset_fullscreen),
    ];
    for (enter, leave) in states {
        let desk = Desk::start(&["640x480"]);
        plain(&desk);
        let mut app = app(&desk);
        let window = app.bare_window();
        enter(&window.toplevel);
        app.sync();
        assert!(is_sized(&app, &window, (640, 480)));
        answer(&mut app, &window, (640, 480));
        leave(&window.toplevel);
        app.sync();
        assert!(is_sized(&app, &window, (0, 0)), "{}", configured(&app, &window));
        answer(&mut app, &window, (200, 100));
        desk.advance(ms(500));
        let middle = Some([220., 190., 200., 100.]);
        assert_eq!(desk.capture(1).bounds(rgba(GREEN)), middle, "it lies where a new one would");

        enter(&window.toplevel);
        app.sync();
        answer(&mut app, &window, (640, 480));
        leave(&window.toplevel);
        app.sync();
        assert!(is_sized(&app, &window, (200, 100)), "now it is known");
    }
}

#[test]
fn a_picture_that_was_drawn_before_a_size_was_heard_of_is_no_answer_to_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), GREEN);
    window.toplevel.set_maximized();
    app.sync();
    answer(&mut app, &window, (640, 480));
    window.toplevel.unset_maximized();
    app.sync();
    app.paint(&window.surface, (640, 480), GREEN);
    window.surface.commit();
    app.sync();
    // Something else is news, and the size is still the one it was asked to take.
    window_at(&desk, &mut app, "next", (400., 100.), (50, 50), BLUE);
    assert!(is_sized(&app, &window, (200, 100)), "{}", configured(&app, &window));
}

#[test]
fn a_window_that_opens_again_is_asked_for_nothing_of_before() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.bare_window();
    window.toplevel.set_maximized();
    app.sync();
    answer(&mut app, &window, (640, 480));
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    app.sync();
    window.surface.commit();
    app.sync();
    assert!(is_sized(&app, &window, (0, 0)), "{}", configured(&app, &window));
}

#[test]
fn a_window_that_has_just_opened_may_take_another_size() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), GREEN);
    // It has not looked at the configure that says it is in use.
    app.paint(&window.surface, (100, 200), GREEN);
    window.surface.commit();
    app.sync();
    window.toplevel.set_maximized();
    app.sync();
    answer(&mut app, &window, (640, 480));
    window.toplevel.unset_maximized();
    app.sync();
    assert!(is_sized(&app, &window, (100, 200)), "{}", configured(&app, &window));
}

#[test]
fn a_window_goes_to_the_output_it_asks_to_be_fullscreen_on() {
    for before_its_first_picture in [true, false] {
        let desk = Desk::start(&["640x480", "800x600"]);
        let mut app = app(&desk);
        let window = if before_its_first_picture { app.bare_window() } else { app.window((100, 100), RED) };
        window.toplevel.set_fullscreen(Some(&app.outputs[1]));
        window.toplevel.unset_maximized();
        app.sync();
        assert!(is_sized(&app, &window, (800, 600)), "{}", configured(&app, &window));
        answer(&mut app, &window, (800, 600));
        desk.advance(ms(300));
        assert_eq!(desk.capture(2).at(400, 300), rgba(GREEN));
        assert_ne!(desk.capture(1).at(320, 240), rgba(GREEN));
    }
}

#[test]
fn the_layout_knows_the_limits_a_window_has_now() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((200, 100), GREEN);
    window.toplevel.set_min_size(150, 80);
    window.toplevel.set_max_size(300, 0);
    window.surface.commit();
    app.sync();
    assert_eq!(desk.report().limits, [(1, [150., 80., 300., 0.])], "0 is no limit");
}

#[test]
fn a_window_whose_surface_goes_first_ends_its_client_and_leaves_nothing() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    let below = other.window((100, 100), BLUE);
    let mut app = app(&desk);
    let window = app.window((100, 100), GREEN);
    other.sync();
    other.forget();
    window.surface.destroy();
    let defunct_role_object = 6;
    assert_eq!(app.error(), ("xdg_surface".into(), defunct_role_object));
    desk.until("the window is gone", |report| report.windows.len() == 1);
    other.sync();
    let enter = other.last(&other.keyboard, "Enter").unwrap();
    assert!(enter.contains(&format!("{:?}", below.surface)), "{enter}");

    let popup = other.bare_popup(Some(&below.xdg), &other.below((50, 50), (0, 0, 10, 10)));
    other.show_popup(&popup, (50, 50), GREEN);
    popup.surface.destroy();
    assert_eq!(other.error(), ("xdg_surface".into(), defunct_role_object));
    desk.until("the other one is gone as well", |report| report.windows.is_empty());
}

#[test]
fn a_window_out_of_sight_for_3_s_hears_it_and_so_with_its_first_pixel() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let beside = window_at(&desk, &mut app, "beside", (-199.8, 100.), (200, 100), GREEN);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), BLUE);
    // `suspended` is 9.
    let suspended = |app: &mut App, window: &Window| {
        desk.frame();
        app.sync();
        configured(app, window).contains("9, 0, 0, 0")
    };
    desk.advance(ms(2_900));
    assert!(!suspended(&mut app, &beside));
    desk.advance(ms(200));
    assert!(suspended(&mut app, &beside) && !suspended(&mut app, &window));
    beside.toplevel.set_maximized();
    app.sync();
    assert!(!suspended(&mut app, &beside), "with the first pixel");
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(2_900));
    assert!(!suspended(&mut app, &window));
    desk.advance(ms(200));
    assert!(suspended(&mut app, &window) && !suspended(&mut app, &beside));
    // One that opens again is a new one.
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    app.sync();
    window.surface.commit();
    assert!(!suspended(&mut app, &window));
}

#[test]
fn a_window_maximized_for_its_size_has_a_smaller_one_to_go_back_to() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = app.window((1250, 780), GREEN);
    app.sync();
    assert!(is_sized(&app, &window, (1280, 800)), "{}", configured(&app, &window));
    answer(&mut app, &window, (1280, 800));
    window.toplevel.unset_maximized();
    app.sync();
    assert!(is_sized(&app, &window, (1144, 714)), "{}", configured(&app, &window));
}
