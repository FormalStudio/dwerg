//! Locks, confinement, the screen of a game, and a mouse that counts by itself.

use dwerg_protocol::client::dwerg_surface_v1::Placement;
use dwerg_test::Role;
use wayland_client::{Proxy as _, protocol::wl_surface::WlSurface};
use wayland_protocols::wp::{
    pointer_constraints::zv1::client::{
        zwp_confined_pointer_v1::ZwpConfinedPointerV1,
        zwp_locked_pointer_v1::ZwpLockedPointerV1,
        zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
    },
    pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1,
    relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
};

use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer,
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity},
};

use super::*;
use crate::guests::layers;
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
    assert_eq!(names(&mut game, &lock), [""; 0], "it does not open in front of one that was just clicked");
    shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ()).activate_window(2);
    shell.sync();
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
    // Somebody else's surface is over that part, and takes no keys.
    let mut other = crate::windows::app(&desk);
    let note = layers::bare(&other, None, Layer::Top);
    note.layer.set_anchor(Anchor::Top | Anchor::Left);
    layers::show(&mut other, &note, (130, 130), BLUE);
    let serial = app.serial(&app.pointer);
    warp.warp_pointer(&window.surface, &app.pointer, 7., 8., serial);
    assert_eq!(place(&mut app), (50., 60.));
    warp.warp_pointer(&window.surface, &app.pointer, 40., 8., serial);
    assert_eq!(place(&mut app), (40., 8.));
}

fn lock(app: &App, surface: &WlSurface) -> ZwpLockedPointerV1 {
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    constraints.lock_pointer(surface, &app.pointer, None, Lifetime::Persistent, &app.handle, ())
}

/// A confinement to rectangles: left, top, width and height. Those that are false are taken out.
fn confine(app: &App, surface: &WlSurface, rects: &[(bool, [i32; 4])]) -> ZwpConfinedPointerV1 {
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let region = app.compositor.create_region(&app.handle, ());
    for (adds, [x, y, width, height]) in rects {
        if *adds { region.add(*x, *y, *width, *height) } else { region.subtract(*x, *y, *width, *height) }
    }
    constraints.confine_pointer(surface, &app.pointer, Some(&region), Lifetime::Persistent, &app.handle, ())
}

fn motions(app: &mut App) -> usize {
    app.sync();
    let count = app.told(&app.pointer).iter().filter(|event| event.starts_with("Motion")).count();
    app.forget();
    count
}

#[test]
fn a_locked_pointer_is_told_of_no_place_until_the_lock_ends() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let part = app.compositor.create_surface(&app.handle, ());
    let role = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
    role.set_desync();
    app.paint(&part, (100, 100), RED);
    part.commit();
    window.surface.commit();
    go(&desk, 150., 150.);
    let lock = lock(&app, &part);
    assert_eq!(names(&mut app, &lock), ["Locked"]);
    by(&desk, 5., 5.);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    go(&desk, 160., 160.);
    role.set_position(20, 0);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(motions(&mut app), 0);
    lock.destroy();
    app.sync();
    desk.frame();
    assert_eq!(place(&mut app), (30., 50.));
    assert_eq!(motions(&mut app), 1);
}

#[test]
fn a_window_in_the_background_does_not_move_the_pointer_and_neither_does_one_that_holds_it() {
    let desk = Desk::start(&["640x480"]);
    let (mut back, mut front) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut back, "back", (100., 100.), (200, 200), GREEN);
    go(&desk, 150., 160.);
    window_at(&desk, &mut front, "front", (400., 100.), (100, 100), BLUE);
    let warp: WpPointerWarpV1 = back.bind();
    back.sync();
    let serial = back.serial(&back.pointer);
    warp.warp_pointer(&window.surface, &back.pointer, 7., 8., serial);
    back.sync();
    assert_eq!(desk.report().pointer, (150., 160.));
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    let lock = lock(&back, &window.surface);
    assert_eq!(names(&mut back, &lock), ["Locked"]);
    warp.warp_pointer(&window.surface, &back.pointer, 7., 8., serial);
    back.sync();
    assert_eq!(desk.report().pointer, (150., 160.));
    lock.destroy();
    warp.warp_pointer(&window.surface, &back.pointer, 7., 8., serial);
    back.sync();
    assert_eq!(desk.report().pointer, (107., 108.));
    confine(&back, &window.surface, &[(true, [0, 0, 50, 200])]);
    back.sync();
    warp.warp_pointer(&window.surface, &back.pointer, 90., 8., serial);
    back.sync();
    assert_eq!(desk.report().pointer, (107., 108.), "out of what it is confined to");
}

#[test]
fn a_lock_is_for_its_region_and_one_that_never_held_the_pointer_does_not_move_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let region = app.compositor.create_region(&app.handle, ());
    region.add(0, 0, 200, 50);
    go(&desk, 150., 200.);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let ask = |app: &App| {
        constraints.lock_pointer(&window.surface, &app.pointer, Some(&region), Lifetime::Persistent, &app.handle, ())
    };
    let lock = ask(&app);
    assert!(names(&mut app, &lock).is_empty());
    lock.set_cursor_position_hint(20., 30.);
    window.surface.commit();
    lock.destroy();
    app.sync();
    assert_eq!(desk.report().pointer, (150., 200.));
    let lock = ask(&app);
    go(&desk, 150., 120.);
    assert_eq!(names(&mut app, &lock), ["Locked"]);
}

#[test]
fn a_pointer_that_is_told_its_place_is_held_as_a_mouse_is() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    go(&desk, 150., 150.);
    let confined = confine(&app, &window.surface, &[(true, [10, 10, 100, 100])]);
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    go(&desk, 600., 400.);
    assert_eq!(desk.report().pointer, (209., 209.));
    confined.destroy();
    app.sync();
    go(&desk, 5000., -30.);
    assert_eq!(desk.report().pointer, (1279., 0.), "it is on a display always");
    fullscreen(&desk, &mut app, "steam_app_620", (640, 480));
    go(&desk, 900., 200.);
    assert_eq!(desk.report().pointer, (639., 200.));
}

#[test]
fn a_game_does_not_hold_a_pointer_that_is_on_another_display() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    fullscreen(&desk, &mut app, "steam_app_620", (640, 480));
    desk.control(&Command::Overview { view: 1 });
    go(&desk, 900., 200.);
    close_overview(&desk);
    by(&desk, 50., 0.);
    assert_eq!(desk.report().pointer, (950., 200.));
    by(&desk, -400., 0.);
    by(&desk, 400., 0.);
    assert_eq!(desk.report().pointer, (639., 200.), "it went back in");
}

#[test]
fn a_confined_pointer_goes_around_a_hole_and_across_parts_that_touch() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    go(&desk, 110., 200.);
    let ring = [(true, [0, 0, 200, 200]), (false, [50, 50, 100, 100])];
    let confined = confine(&app, &window.surface, &ring);
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    by(&desk, 80., 0.);
    assert_eq!(place(&mut app), (49., 100.));
    // Down along the edge of the hole, and past its corner.
    for _ in 0..6 {
        by(&desk, 10., 10.);
    }
    assert_eq!(place(&mut app), (69., 160.));
    confined.destroy();
    let bands = [(true, [0, 0, 60, 200]), (true, [60, 150, 60, 50]), (true, [120, 0, 30, 200])];
    let confined = confine(&app, &window.surface, &bands);
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    by(&desk, 900., 0.);
    assert_eq!(place(&mut app), (149., 160.), "in one go");
}

#[test]
fn a_region_of_very_many_rectangles_counts_as_the_one_around_them_and_costs_as_much() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let many: Vec<_> = (0..200_000).map(|i| (i % 100, 10 + i / 100 % 90)).collect();
    let region = app.compositor.create_region(&app.handle, ());
    for some in many.chunks(500) {
        some.iter().for_each(|(x, y)| region.add(*x, *y, 1, 1));
        app.sync();
    }
    window.surface.set_input_region(Some(&region));
    window.surface.commit();
    app.sync();
    go(&desk, 150., 150.);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let all = Lifetime::Persistent;
    let confined = constraints.confine_pointer(&window.surface, &app.pointer, Some(&region), all, &app.handle, ());
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    let begin = std::time::Instant::now();
    for _ in 0..50 {
        often(&desk, 10, Command::PointerBy { x: 1., y: 0. });
        app.sync();
        often(&desk, 10, Command::PointerBy { x: -1., y: 0. });
        app.sync();
    }
    // At 33 ms for each, as it was, these would take half a minute.
    assert!(begin.elapsed().as_secs() < 5, "{:?}", begin.elapsed());
    by(&desk, 500., 500.);
    assert_eq!(place(&mut app), (99., 99.));
    by(&desk, 0., -500.);
    assert_eq!(place(&mut app), (99., 10.));
}

#[test]
fn a_confined_pointer_stays_where_its_surface_takes_input() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let region = app.compositor.create_region(&app.handle, ());
    region.add(0, 0, 80, 200);
    window.surface.set_input_region(Some(&region));
    window.surface.commit();
    app.sync();
    go(&desk, 150., 150.);
    let confined = confine(&app, &window.surface, &[(true, [0, 0, 200, 200])]);
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    by(&desk, 60., 0.);
    app.sync();
    assert!(app.told(&confined).is_empty());
    assert!(desk.report().pointer.0 < 180., "{:?}", desk.report().pointer);
}

#[test]
fn a_confined_pointer_crosses_displays_of_another_scale() {
    let desk = Desk::start(&["640x480", "1280x960@2"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (540., 100.), (200, 200), GREEN);
    go(&desk, 600., 150.);
    let confined = confine(&app, &window.surface, &[(true, [0, 0, 200, 200])]);
    assert_eq!(names(&mut app, &confined), ["Confined"]);
    for (step, at) in [(30., (90., 50.)), (30., (120., 50.)), (500., (199., 50.)), (-150., (49., 50.))] {
        by(&desk, step, 0.);
        assert_eq!(place(&mut app), at);
    }
    app.sync();
    assert!(app.told(&confined).is_empty());
}

#[test]
fn a_popup_that_types_gets_the_pointer_from_a_lock() {
    let desk = Desk::start(&["640x480"]);
    let mut game = app(&desk);
    let window = window_at(&desk, &mut game, "game", (100., 100.), (200, 200), GREEN);
    go(&desk, 150., 160.);
    let lock = lock(&game, &window.surface);
    assert_eq!(names(&mut game, &lock), ["Locked"]);
    let mut shell = crate::windows::shell(&desk);
    let picker = shell.part(Role::Popup, "emoji-picker", None, (200, 100));
    picker.role.set_placement(Placement::Caret);
    picker.role.get_input_method(&shell.handle, ());
    shell.fill(&picker, (200, 100), BLUE);
    picker.role.open();
    picker.surface.commit();
    shell.sync();
    desk.advance(ms(500));
    assert_eq!(names(&mut game, &lock), ["Unlocked"]);
}

#[test]
fn a_press_while_the_pointer_is_locked_is_for_the_game_and_not_for_what_is_drawn_over_it() {
    let desk = Desk::start(&["640x480"]);
    let (mut game, mut notes) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut game, "game", (0., 0.), (640, 480), GREEN);
    let note = layers::bare(&notes, None, Layer::Top);
    note.layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
    layers::show(&mut notes, &note, (100, 100), RED);
    let click = || {
        desk.control(&Command::Button { code: LEFT, pressed: true });
        desk.control(&Command::Button { code: LEFT, pressed: false });
    };
    go(&desk, 20., 20.);
    click();
    let lock = lock(&game, &window.surface);
    assert_eq!(names(&mut game, &lock), ["Locked"]);
    layers::show(&mut notes, &note, (640, 480), BLUE);
    desk.frame();
    click();
    press(&desk, &[A]);
    game.sync();
    assert!(game.told(&lock).is_empty());
    assert!(game.told(&game.keyboard).iter().any(|event| event.starts_with("Key {")), "it has the keys");
}

#[test]
fn what_is_carried_over_the_screen_of_a_game_is_not_kept_there() {
    let desk = Desk::start(&["640x480", "640x480"]);
    desk.control(&Command::Settings { toml: "bar.displays = \"all\"".into() });
    let mut game = app(&desk);
    let mut shell = crate::windows::shell(&desk);
    let dock = shell.part(Role::Panel, "bar", Some(1), (0, 32));
    shell.fill(&dock, (640, 32), BLUE);
    let icon = shell.part(Role::DragIcon, "", None, (40, 40));
    shell.fill(&icon, (40, 40), RED);
    desk.advance(ms(500));
    fullscreen(&desk, &mut game, "steam_app_620", (640, 480));
    go(&desk, 639., 10.);
    by(&desk, 200., 0.);
    assert_eq!(desk.report().pointer.0, 639., "it is held");
    desk.control(&Command::Overview { view: 1 });
    go(&desk, 700., 10.);
    close_overview(&desk);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    shell.sync();
    let drag = dock.role.start_drag(&icon.role, 20., 20., shell.serial(&shell.pointer), &shell.handle, ());
    shell.sync();
    by(&desk, -200., 100.);
    by(&desk, 200., 0.);
    assert_eq!(desk.report().pointer.0, 700.);
    shell.sync();
    assert!(!shell.told(&drag).iter().any(|event| event.starts_with("Cancelled")));
}
