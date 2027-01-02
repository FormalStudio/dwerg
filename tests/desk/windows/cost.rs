//! What the commits of an app cost the others.

use dwerg_test::{Desk, budget};
use wayland_client::protocol::wl_surface::WlSurface;

use super::{
    BLUE, GREEN, app,
    client::{App, Window},
    window_at,
};

/// The processor time that the compositor has used, in nanoseconds.
pub fn used(desk: &Desk) -> u64 {
    let used = std::fs::read_to_string(format!("/proc/{}/schedstat", desk.pid())).unwrap();
    used.split(' ').next().unwrap().parse().unwrap()
}

/// Opens windows with this many subsurfaces each, side by side: what an opaque window hides is not drawn.
fn crowded(desk: &Desk, windows: usize, subsurfaces: i32) -> (App, Vec<(Window, Vec<WlSurface>)>) {
    let mut app = app(desk);
    let buffer = app.buffer((1, 1), |_, _| BLUE);
    let windows = (0..windows).map(|number| {
        let window = window_at(desk, &mut app, "app", (150. * number as f64, 0.), (100, 100), GREEN);
        let parts = (0..subsurfaces).map(|i| {
            let part = app.surface();
            app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ()).set_position(i % 100, i / 100);
            part.attach(Some(&buffer), 0, 0);
            part.commit();
            part
        });
        let parts = parts.collect();
        window.surface.commit();
        (window, parts)
    });
    let windows = windows.collect();
    app.sync();
    (app, windows)
}

/// In processor time, of which the least of many runs is hardly touched by what else the machine does. The two take turns,
/// so that both have the same machine, and they have as many surfaces, so that the processor's caches hold as much of
/// either. It is 1 when each subsurface costs the same, and 4 when all the time goes into looking for each among the others
/// of its window. It was 0.94 to 1.15 when the limit was set, all but once under 1.07. With one search by id in
/// `frames::read` it was from 1.38 on aarch64, and 1.16 to 1.23 on x86_64, where the limit lets that pass.
#[test]
fn a_commit_costs_as_much_for_each_subsurface_however_many_there_are() {
    let desks = [Desk::start(&["640x480"]), Desk::start(&["640x480"])];
    let mut windows = [crowded(&desks[0], 4, 400), crowded(&desks[1], 1, 1600)];
    let mut least = [u64::MAX; 2];
    for _ in 0..40 {
        for ((desk, (app, windows)), least) in desks.iter().zip(&mut windows).zip(&mut least) {
            let before = used(desk);
            for (window, parts) in windows.iter() {
                parts.iter().for_each(WlSurface::commit);
                window.surface.commit();
            }
            app.sync();
            *least = (*least).min(used(desk) - before);
        }
    }
    let [four, one] = least;
    budget!("protocols", "commit-of-one-window-with-the-subsurfaces-of-four", one as f64 / four as f64);
}

#[test]
fn a_client_with_too_many_subsurfaces_is_ended_and_nobody_else() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    let mut app = app(&desk);
    let window = app.window((100, 100), GREEN);
    let add = |app: &App| app.subcompositor.get_subsurface(&app.surface(), &window.surface, &app.handle, ());
    (0..1_999).for_each(|_| _ = add(&app));
    app.sync();
    add(&app);
    let bad_parent = 1;
    assert_eq!(app.error(), ("wl_subcompositor".into(), bad_parent));
    other.sync();
}
