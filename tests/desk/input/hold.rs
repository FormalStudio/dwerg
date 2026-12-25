//! Locks, confinement, the screen of a game, and a mouse that counts by itself.

use wayland_client::{Proxy as _, protocol::wl_surface::WlSurface};
use wayland_protocols::wp::{
    pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
    pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1,
    relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
};

use super::*;
use crate::windows::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    window_at,
};

fn by(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::PointerBy { x, y });
}

fn go(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

/// The names of what the pointer said, and of the relative one.
fn names(app: &mut App, of: &impl wayland_client::Proxy) -> Vec<String> {
    app.sync();
    let names = app.told(of).into_iter().map(|event| event.split(' ').next().unwrap().to_owned()).collect();
    app.forget();
    names
}

/// Where in its surface the pointer was last.
fn place(app: &mut App) -> (f64, f64) {
    app.sync();
    let events = app.told(&app.pointer);
    let last = events.into_iter().rfind(|event| event.starts_with("Motion") || event.starts_with("Enter")).unwrap();
    let after = |name: &str| last.split(name).nth(1).unwrap().split([',', ' ', '}']).next().unwrap().parse().unwrap();
    (after("_x: "), after("_y: "))
}

fn is_on(app: &mut App, surface: &WlSurface) -> bool {
    app.sync();
    let events = app.told(&app.pointer);
    let last = events.into_iter().rfind(|event| event.starts_with("Enter") || event.starts_with("Leave"));
    last.is_some_and(|last| last.starts_with("Enter") && last.contains(&format!("{:?}", surface.id())))
}

/// A window that fills the first output.
fn fullscreen(desk: &Desk, app: &mut App, name: &str, size: (i32, i32)) -> Window {
    go(desk, 100., 100.);
    let window = window_at(desk, app, name, (0., 0.), size, GREEN);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, size, GREEN);
    window.surface.commit();
    app.sync();
    desk.advance(ms(500));
    window
}

#[test]
fn a_locked_pointer_stays_and_the_app_hears_how_far_the_mouse_went() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let relative = app.bind::<ZwpRelativePointerManagerV1>().get_relative_pointer(&app.pointer, &app.handle, ());
    go(&desk, 150., 160.);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let lock = constraints.lock_pointer(&window.surface, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    app.sync();
    assert_eq!(names(&mut app, &lock), ["Locked"]);
    by(&desk, 500., -3.);
    app.sync();
    let told = app.told(&relative);
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("dx: 500.0, dy: -3.0, dx_unaccel: 1000.0, dy_unaccel: -6.0"), "{told:?}");
    assert_eq!(app.told(&app.pointer), ["Frame"], "it has not moved");
    // The app says where its own pointer was when it let go.
    lock.set_cursor_position_hint(20., 30.);
    window.surface.commit();
    lock.destroy();
    assert_eq!(place(&mut app), (20., 30.));
    by(&desk, 5., 5.);
    assert_eq!(place(&mut app), (25., 35.));
}

#[test]
fn a_lock_outlives_what_is_drawn_over_its_window_and_ends_with_the_keyboard() {
    let desk = Desk::start(&["640x480"]);
    let mut game = app(&desk);
    let window = window_at(&desk, &mut game, "game", (100., 100.), (200, 200), GREEN);
    go(&desk, 150., 160.);
    let constraints: ZwpPointerConstraintsV1 = game.bind();
    let lock = constraints.lock_pointer(&window.surface, &game.pointer, None, Lifetime::Persistent, &game.handle, ());
    assert_eq!(names(&mut game, &lock), ["Locked"]);
    let mut shell = crate::windows::shell(&desk);
    let toast = shell.part(dwerg_test::Role::Banner, "toast", None, (640, 480));
    shell.fill(&toast, (640, 480), RED);
    toast.role.open();
    toast.surface.commit();
    shell.sync();
    desk.advance(ms(500));
    by(&desk, 3., 3.);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    game.sync();
    shell.sync();
    assert!(game.told(&lock).is_empty());
    assert!(game.told(&game.pointer).iter().any(|event| event.starts_with("Button")));
    assert!(shell.told(&shell.pointer).is_empty());
    toast.role.close();
    toast.surface.commit();
    shell.sync();
    desk.advance(ms(500));
    // Another window takes the keyboard, and gives it back.
    let mut other = app(&desk);
    let above = window_at(&desk, &mut other, "other", (400., 100.), (100, 100), BLUE);
    assert_eq!(names(&mut game, &lock), ["Unlocked"]);
    above.surface.attach(None, 0, 0);
    above.surface.commit();
    other.sync();
    assert_eq!(names(&mut game, &lock), ["Locked"]);
    desk.control(&Command::Overview { view: 1 });
    assert_eq!(names(&mut game, &lock), ["Unlocked"]);
}

#[test]
fn a_locked_pointer_goes_with_its_window_to_another_display() {
    let desk = Desk::start(&["640x480", "800x600"]);
    let mut app = app(&desk);
    go(&desk, 750., 160.);
    let window = window_at(&desk, &mut app, "app", (700., 100.), (200, 200), GREEN);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let lock = constraints.lock_pointer(&window.surface, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    assert_eq!(names(&mut app, &lock), ["Locked"]);
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(1000));
    assert!(names(&mut app, &lock).is_empty());
    lock.destroy();
    app.sync();
    by(&desk, 1., 1.);
    assert_eq!(place(&mut app), (51., 61.));
    assert!(!app.told(&app.pointer).iter().any(|event| event.starts_with("Leave")));
}

#[test]
fn a_confined_pointer_goes_along_the_edges_of_its_region() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let region = app.compositor.create_region(&app.handle, ());
    region.add(10, 10, 100, 50);
    go(&desk, 250., 250.);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let confined = constraints.confine_pointer(
        &window.surface,
        &app.pointer,
        Some(&region),
        Lifetime::Persistent,
        &app.handle,
        (),
    );
    assert!(names(&mut app, &confined).is_empty(), "the pointer is not in it yet");
    go(&desk, 150., 150.);
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    by(&desk, 300., 5.);
    assert_eq!(place(&mut app), (109., 55.));
    by(&desk, -4., 300.);
    assert_eq!(place(&mut app), (105., 59.));
    confined.set_region(None);
    window.surface.commit();
    app.sync();
    by(&desk, 0., 300.);
    assert_eq!(place(&mut app), (105., 199.));
    confined.destroy();
    app.sync();
    by(&desk, 0., 30.);
    assert!(!is_on(&mut app, &window.surface));
}

#[test]
fn an_app_that_moves_its_surface_does_not_move_the_pointer_with_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let part = app.compositor.create_surface(&app.handle, ());
    let role = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
    role.set_desync();
    app.paint(&part, (100, 100), RED);
    part.commit();
    window.surface.commit();
    app.sync();
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let put = |app: &mut App, x: i32| {
        role.set_position(x, 0);
        window.surface.commit();
        app.sync();
        desk.frame();
        desk.report().pointer
    };
    go(&desk, 150., 150.);
    let lock = constraints.lock_pointer(&part, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    assert_eq!(names(&mut app, &lock), ["Locked"]);
    assert_eq!(put(&mut app, 400), (150., 150.));
    assert!(names(&mut app, &lock).is_empty());
    lock.destroy();
    assert_eq!(put(&mut app, 0), (150., 150.));
    let confined = constraints.confine_pointer(&part, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    assert_eq!(put(&mut app, 400), (150., 150.));
    assert_eq!(names(&mut app, &confined), ["Unconfined"]);
}

#[test]
fn the_pointer_stays_on_the_screen_of_a_fullscreen_game_until_the_overview_opens() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    let leaves = |desk: &Desk| {
        go(desk, 600., 200.);
        by(desk, 100., 0.);
        // It is on the other one when it can go there from there.
        by(desk, 100., 0.);
        desk.control(&Command::Reset);
        desk.report().pointer.0 >= 640.
    };
    fullscreen(&desk, &mut app, "steam_app_620", (640, 480));
    assert!(!leaves(&desk));
    desk.control(&Command::Overview { view: 1 });
    assert!(leaves(&desk));
    close_overview(&desk);
    assert!(!leaves(&desk));
    settings(&desk, "[apps.steam_app_620]\nhold-pointer = false");
    assert!(leaves(&desk));
    settings(&desk, "[apps.film]\nhold-pointer = true");
    fullscreen(&desk, &mut app, "film", (640, 480));
    assert!(!leaves(&desk));
    fullscreen(&desk, &mut app, "other", (640, 480));
    assert!(leaves(&desk));
}

#[test]
fn an_app_moves_the_pointer_in_its_own_surface_while_it_is_there() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let warp: WpPointerWarpV1 = app.bind();
    go(&desk, 150., 160.);
    app.sync();
    let serial = app.serial(&app.pointer);
    warp.warp_pointer(&window.surface, &app.pointer, 7., 8., serial);
    assert_eq!(place(&mut app), (7., 8.));
    warp.warp_pointer(&window.surface, &app.pointer, 300., 8., serial);
    assert_eq!(place(&mut app), (7., 8.));
    go(&desk, 20., 20.);
    go(&desk, 150., 160.);
    warp.warp_pointer(&window.surface, &app.pointer, 7., 8., serial);
    assert_eq!(place(&mut app), (50., 60.), "that was for the visit before");
    // A window of somebody else's is over that part.
    let mut other = crate::windows::app(&desk);
    window_at(&desk, &mut other, "other", (100., 100.), (30, 30), BLUE);
    let serial = app.serial(&app.pointer);
    warp.warp_pointer(&window.surface, &app.pointer, 7., 8., serial);
    assert_eq!(place(&mut app), (50., 60.));
    warp.warp_pointer(&window.surface, &app.pointer, 40., 8., serial);
    assert_eq!(place(&mut app), (40., 8.));
}
