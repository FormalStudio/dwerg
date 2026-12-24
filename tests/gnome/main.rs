//! Our elements against those of a real GNOME Shell. Each package adds its scenes in a file of its own, with the row of
//! `docs/research/gnome/features.md` as the test's name.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use dwerg_test::{Client, Desk, Role, gnome};

#[test]
fn the_top_bar_is_as_high_as_gnomes() {
    let desk = Desk::start(&["1920x1080"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    desk.frame();
    let (width, height) = shell.size(&panel).unwrap();
    let scene = gnome::scene("notification");
    scene.check("#panel", &[[0., 0., f64::from(width), f64::from(height)]], 1.).unwrap();
    gnome::beside("topbar-notification-dark-1", &desk.capture(1));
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
