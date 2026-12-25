//! Our elements against those of a real GNOME Shell. Each package adds its scenes in a file of its own, with the row of
//! `docs/research/gnome/features.md` as the test's name.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use dwerg_test::{Client, Desk, Role, gnome};

const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
fn the_top_bar_is_as_high_as_gnomes() {
    let desk = Desk::start(&["1920x1080"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    desk.frame();
    let scene = gnome::scene("notification");
    let picture = desk.capture(1);
    // Where the compositor has it at rest, and where it is seen.
    scene.check("#panel", &[desk.report().surfaces[0].rect.unwrap()], 1.).unwrap();
    scene.check("#panel", &[picture.bounds(BLACK).unwrap()], 1.).unwrap();
    gnome::beside("topbar-notification-dark-1", &picture);
}

/// As large as GNOME's and at another place, by the compositor and then by what the shell draws.
#[test]
fn a_bar_that_is_not_at_the_edge_is_named() {
    let desk = Desk::start(&["1920x1080"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_00ff);
    let item = shell.surface(Role::BarItem, "", Some(0), (1920, 32));
    assert_eq!(shell.size(&item), Some((1920, 32)));
    item.role.set_anchor(&panel.role, 0., 40., 1920., 32.);
    shell.fill(&item, 0xff00_0000);
    desk.frame();
    let scene = gnome::scene("notification");
    let named = |ours| {
        let error = scene.check("#panel", &[ours], 1.).unwrap_err();
        assert!(error.starts_with("#panel 0: ours"), "{error}");
    };
    let surfaces = desk.report().surfaces;
    let moved = surfaces.iter().find(|surface| surface.role == u32::from(Role::BarItem)).unwrap().rect.unwrap();
    assert_eq!(moved, [0., 40., 1920., 32.]);
    named(moved);
    named(desk.capture(1).bounds(BLACK).unwrap());

    let lower = shell.pixels((1920, 32), |_, y| if y < 16 { 0xff00_00ff } else { 0xff00_0000 });
    item.role.set_anchor(&panel.role, 0., 0., 1920., 32.);
    item.surface.attach(Some(&lower), 0, 0);
    item.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    item.surface.commit();
    shell.sync();
    desk.frame();
    named(desk.capture(1).bounds(BLACK).unwrap());
}

#[test]
fn an_element_two_pixels_off_is_named() {
    let scene = gnome::scene("overview-3-desktop");
    let mut ours = scene.all("#window-2");
    assert_eq!(ours.len(), 1);
    scene.check("#window-2", &ours, 1.).unwrap();
    ours[0][2] += 2.;
    let error = scene.check("#window-2", &ours, 1.).unwrap_err();
    assert!(error.starts_with("#window-2 0: ours"), "{error}");
    assert!(scene.check("#window-2", &[], 1.).unwrap_err().contains("we have 0"));
}
