//! When apps may draw again.

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Role};
use wayland_client::protocol::{wl_callback::WlCallback, wl_surface::WlSurface};

use super::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    ms, shell, window_at,
};

/// Asks for a callback, with a new picture.
fn draw(app: &App, surface: &WlSurface, size: (i32, i32)) -> WlCallback {
    let callback = surface.frame(&app.handle, ());
    app.paint(surface, size, GREEN);
    surface.commit();
    callback
}

/// How often a surface may draw in this many milliseconds when it does so as soon as it may.
fn draws_in(desk: &Desk, app: &mut App, surface: &WlSurface, size: (i32, i32), time: u64) -> u32 {
    let mut draws = 0;
    let mut callback = draw(app, surface, size);
    for _ in 0..time / 10 {
        desk.advance(ms(10));
        app.sync();
        if !app.told(&callback).is_empty() {
            draws += 1;
            callback = draw(app, surface, size);
        }
    }
    app.sync();
    draws
}

#[test]
fn without_an_output_an_app_draws_once_a_second() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((100, 100), BLUE);
    desk.frame();
    // It waits for a frame that never comes, and does nothing more.
    let callback = draw(&app, &window.surface, (100, 100));
    app.sync();
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(1_000));
    app.sync();
    assert_eq!(app.told(&callback).len(), 1);
    assert_eq!(draws_in(&desk, &mut app, &window.surface, (100, 100), 3_050), 3);
    desk.control(&Command::Connect { output: "640x480".into() });
    assert!(draws_in(&desk, &mut app, &window.surface, (100, 100), 1_000) > 25);
}

/// Shows a picture of which this part is opaque, by the word of the client.
fn paint_opaque(app: &mut App, window: &Window, size: (i32, i32), (x, y, width, height): (i32, i32, i32, i32)) {
    let region = app.compositor.create_region(&app.handle, ());
    region.add(x, y, width, height);
    window.surface.set_opaque_region(Some(&region));
    app.paint(&window.surface, size, RED);
    window.surface.commit();
    app.sync();
}

#[test]
fn a_window_draws_at_the_full_rate_while_one_pixel_of_it_is_seen() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let below = window_at(&desk, &mut app, "below", (100., 100.), (100, 100), BLUE);
    let over = window_at(&desk, &mut app, "over", (70., 70.), (160, 160), RED);
    let draws = |app: &mut App| draws_in(&desk, app, &below.surface, (100, 100), 1_050);
    assert!(draws(&mut app) > 25, "one can see through what is over it");
    paint_opaque(&mut app, &over, (160, 160), (0, 0, 160, 160));
    desk.advance(ms(1_100));
    assert_eq!(draws(&mut app), 1);
    // The last column of the one below is beside the opaque part.
    paint_opaque(&mut app, &over, (160, 160), (0, 0, 129, 160));
    assert!(draws(&mut app) > 25, "one column is seen");
}

#[test]
fn a_window_under_a_popup_that_moves_in_draws_at_the_full_rate_until_it_is_covered() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (200., 60.), (100, 60), BLUE);
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (300, 200));
    let region = shell.compositor.create_region(&shell.handle, ());
    region.add(0, 0, 300, 200);
    popup.surface.set_opaque_region(Some(&region));
    shell.fill(&popup, (300, 200), RED);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    let of_motion = draws_in(&desk, &mut app, &window.surface, (100, 60), 120);
    assert!(of_motion >= 4, "it is seen through the popup: {of_motion}");
    desk.advance(ms(2_000));
    assert_eq!(draws_in(&desk, &mut app, &window.surface, (100, 60), 1_050), 1);
}

#[test]
fn a_window_of_which_only_a_subsurface_is_seen_draws_at_the_full_rate() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (-100., 100.), (90, 50), GREEN);
    let part = app.surface();
    let of_window = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
    of_window.set_position(80, 0);
    of_window.set_desync();
    app.paint(&part, (60, 50), BLUE);
    part.commit();
    window.surface.commit();
    app.sync();
    assert!(draws_in(&desk, &mut app, &part, (60, 50), 1_000) > 25);
}
