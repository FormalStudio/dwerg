//! What the commits of an app cost the others.

use dwerg_test::{Desk, budget};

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

/// Opens a window with this many subsurfaces.
fn crowded(desk: &Desk, subsurfaces: i32) -> (App, Window) {
    let mut app = app(desk);
    let window = window_at(desk, &mut app, "app", (0., 0.), (100, 100), GREEN);
    let buffer = app.buffer((1, 1), |_, _| BLUE);
    for i in 0..subsurfaces {
        let part = app.surface();
        app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ()).set_position(i % 100, i / 100);
        part.attach(Some(&buffer), 0, 0);
        part.commit();
    }
    window.surface.commit();
    app.sync();
    (app, window)
}

/// In processor time, of which the least of many runs is hardly touched by what else the machine does. The two take turns,
/// so that both have the same machine. It is 4 when each subsurface costs the same, and 16 when each is looked for among
/// all the others.
#[test]
fn a_commit_costs_as_much_for_each_subsurface_however_many_there_are() {
    let desks = [Desk::start(&["640x480"]), Desk::start(&["640x480"])];
    let mut windows = [crowded(&desks[0], 400), crowded(&desks[1], 1600)];
    let mut least = [u64::MAX; 2];
    for _ in 0..40 {
        for ((desk, (app, window)), least) in desks.iter().zip(&mut windows).zip(&mut least) {
            let before = used(desk);
            window.surface.commit();
            app.sync();
            *least = (*least).min(used(desk) - before);
        }
    }
    let [few, many] = least;
    budget!("protocols", "commit-of-four-times-the-subsurfaces", (many as f64 / few as f64).round() as u32);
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
