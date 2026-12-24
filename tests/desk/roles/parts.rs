//! Pictures cut into parts that move without a commit, and what is laid into them.

use dwerg_protocol::client::dwerg_surface_v1::{Attach, Curve, Driver, DwergSurfaceV1, Kind};
use dwerg_test::{Desk, Role};

use super::{button, point, rest};
use crate::windows::{
    app,
    client::{App, Part},
    ms, rgba, shell,
};

const RED: u32 = 0xffe0_1b24;
const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
/// The upper left corner of an open popup of 200 by 100 on an output of 640 by 480 without a panel. It is round, so what
/// is looked at there is a little further in.
const CORNER: (u32, u32) = (220, 8);

fn stop(part: &DwergSurfaceV1, at: u32, source: (f64, f64), rect: (f64, f64, f64, f64)) {
    part.add_stop(at, source.0, source.1, rect.0, rect.1, rect.2, rect.3, 0., 0., 0., 1., 0);
}

/// An open popup whose picture is red on the left and blue on the right half, with parts.
fn popup(desk: &Desk, shell: &mut App, parts: impl Fn(&DwergSurfaceV1)) -> Part {
    let popup = shell.part(Role::Popup, "calendar", None, (200, 100));
    shell.paint_with(&popup.surface, (200, 100), |x, _| if x < 100 { RED } else { BLUE });
    parts(&popup.role);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    rest(desk);
    popup
}

fn at(desk: &Desk, x: u32, y: u32) -> [u8; 4] {
    desk.capture(1).at(CORNER.0 + x, CORNER.1 + y)
}

/// A blue square of 20 that goes from the left to the right edge.
fn slider(part: &DwergSurfaceV1) {
    part.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 7, 20., 20.);
    stop(part, 0, (150., 10.), (0., 0., 20., 20.));
    stop(part, 1, (150., 10.), (180., 0., 20., 20.));
}

#[test]
fn a_part_moves_without_a_commit_and_the_shell_hears_when_it_is_there() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&desk, &mut shell, slider);
    assert_eq!(at(&desk, 15, 15), rgba(BLUE), "a piece of the picture where the part is");
    assert_ne!(at(&desk, 50, 50), rgba(RED), "and nothing where none is");
    popup.role.set_track(7, 1., 200, Curve::Linear);
    popup.surface.commit();
    shell.sync();
    let commits = desk.report().surfaces[0].commits;
    desk.advance(ms(100));
    assert_eq!(at(&desk, 100, 10), rgba(BLUE), "halfway at half the time");
    shell.sync();
    assert!(shell.last(&popup.role, "Arrived").is_none());
    desk.advance(ms(120));
    assert_eq!(at(&desk, 185, 15), rgba(BLUE));
    shell.sync();
    let arrived = shell.told(&popup.role).into_iter().filter(|event| event.starts_with("Arrived"));
    assert_eq!(arrived.collect::<Vec<_>>(), ["Arrived { track: 7 }"]);
    assert_eq!(desk.report().surfaces[0].commits, commits);

    popup.role.set_track(7, 0., 0, Curve::Linear);
    popup.surface.commit();
    shell.sync();
    desk.frame();
    assert_eq!(at(&desk, 15, 15), rgba(BLUE), "at once");
    popup.role.clear_parts();
    popup.surface.commit();
    shell.sync();
    desk.frame();
    assert_eq!([at(&desk, 50, 50), at(&desk, 150, 50)], [rgba(RED), rgba(BLUE)], "whole again");
}

#[test]
fn the_pointer_hears_the_point_of_the_picture_that_a_part_shows() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    popup(&desk, &mut shell, slider);
    let corner = (f64::from(CORNER.0), f64::from(CORNER.1));
    point(&desk, corner.0 + 5., corner.1 + 6.);
    shell.sync();
    let enter = shell.last(&shell.pointer, "Enter").unwrap().to_owned();
    assert!(enter.ends_with("surface_x: 155.0, surface_y: 16.0 }"), "{enter}");
    point(&desk, corner.0 + 100., corner.1 + 50.);
    shell.sync();
    assert!(shell.last(&shell.pointer, "Leave").is_some(), "no part is there");

    point(&desk, corner.0 + 5., corner.1 + 6.);
    button(&desk, true);
    point(&desk, corner.0 + 25., corner.1 + 56.);
    shell.sync();
    let motion = shell.last(&shell.pointer, "Motion").unwrap().to_owned();
    assert!(motion.ends_with("surface_x: 175.0, surface_y: 66.0 }"), "it counts from the pressed part: {motion}");
}

#[test]
fn a_subsurface_goes_with_the_part_its_middle_is_in() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&desk, &mut shell, slider);
    let child = shell.surface();
    let subsurface = shell.subcompositor.get_subsurface(&child, &popup.surface, &shell.handle, ());
    subsurface.set_position(155, 15);
    subsurface.set_desync();
    shell.paint(&child, (10, 10), GREEN);
    child.commit();
    popup.surface.commit();
    shell.sync();
    desk.frame();
    assert_eq!([at(&desk, 13, 13), at(&desk, 17, 17)], [rgba(GREEN), rgba(BLUE)]);
    popup.role.set_track(7, 1., 0, Curve::Linear);
    popup.surface.commit();
    shell.sync();
    desk.frame();
    assert_eq!([at(&desk, 187, 13), at(&desk, 183, 17)], [rgba(GREEN), rgba(BLUE)]);
    let commits = desk.report().surfaces[0].commits;
    shell.paint(&child, (10, 10), RED);
    child.commit();
    shell.sync();
    desk.frame();
    assert_eq!(at(&desk, 187, 13), rgba(RED));
    assert_eq!(desk.report().surfaces[0].commits, commits);
}

#[test]
fn a_subsurface_outlives_the_part_it_was_in() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&desk, &mut shell, |part| {
        part.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 1, 20., 20.);
        stop(part, 0, (0., 0.), (0., 0., 20., 20.));
        slider(part);
    });
    let child = shell.surface();
    let subsurface = shell.subcompositor.get_subsurface(&child, &popup.surface, &shell.handle, ());
    subsurface.set_position(155, 15);
    subsurface.set_desync();
    shell.paint(&child, (10, 10), GREEN);
    child.commit();
    popup.surface.commit();
    shell.sync();
    popup.role.clear_parts();
    popup.role.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 1, 20., 20.);
    stop(&popup.role, 0, (0., 0.), (0., 0., 20., 20.));
    popup.surface.commit();
    shell.sync();
    desk.frame();
    assert_eq!(at(&desk, 13, 13), rgba(RED), "and no part shows the subsurface");
}

#[test]
fn a_frame_part_grows_the_surface_and_not_its_picture() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&desk, &mut shell, |part| {
        part.set_radius(0.);
        part.add_part(Kind::Frame, Attach::Surface, 0, Driver::Track, 1, 0., 0.);
        stop(part, 0, (0., 0.), (0., 0., 200., 40.));
        stop(part, 1, (0., 0.), (0., 0., 200., 100.));
    });
    // Where the pointer is heard says how large the surface is, and at which point where its picture lies.
    let heard = |shell: &mut App, x: u32, y: u32| {
        point(&desk, 0., 400.);
        shell.sync();
        shell.forget();
        point(&desk, f64::from(CORNER.0 + x), f64::from(CORNER.1 + y));
        shell.sync();
        shell.last(&shell.pointer, "Enter").map(|enter| enter[enter.find("surface_x").unwrap()..].to_owned())
    };
    assert_eq!(heard(&mut shell, 50, 20).unwrap(), "surface_x: 50.0, surface_y: 20.0 }");
    assert_eq!(heard(&mut shell, 50, 80), None);
    popup.role.set_track(1, 1., 100, Curve::EaseOutQuad);
    popup.surface.commit();
    shell.sync();
    rest(&desk);
    assert_eq!(heard(&mut shell, 50, 20).unwrap(), "surface_x: 50.0, surface_y: 20.0 }");
    assert_eq!(heard(&mut shell, 50, 80).unwrap(), "surface_x: 50.0, surface_y: 80.0 }");
}

#[test]
fn a_preview_shows_what_its_window_draws_now() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = app.window((200, 100), GREEN);
    let mut shell = shell(&desk);
    popup(&desk, &mut shell, |part| {
        part.add_part(Kind::Preview, Attach::Surface, 1, Driver::Track, 0, 0., 0.);
        stop(part, 0, (0., 0.), (0., 0., 100., 100.));
    });
    // Half as large, in the middle of a square of 100.
    assert_eq!([at(&desk, 50, 50), at(&desk, 2, 27)], [rgba(GREEN); 2]);
    assert_ne!(at(&desk, 50, 10), rgba(GREEN));
    app.paint(&window.surface, (100, 100), RED);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!([at(&desk, 50, 50), at(&desk, 50, 10)], [rgba(RED); 2]);
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.frame();
    assert_ne!(at(&desk, 50, 50), rgba(RED));
}

#[test]
fn what_hangs_under_the_notch_comes_out_from_behind_the_bar() {
    let desk = Desk::start(&["640x480+notch=100x32"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), GREEN);
    let item = shell.part(Role::BarItem, "now-playing", Some(0), (200, 32));
    item.role.set_anchor(&panel.role, 100., 0., 200., 32.);
    shell.paint_with(&item.surface, (200, 32), |x, _| if x < 100 { RED } else { BLUE });
    item.role.add_part(Kind::Picture, Attach::NotchLeft, 0, Driver::Track, 0, 20., 20.);
    stop(&item.role, 0, (0., 0.), (-20., 0., 20., 20.));
    item.role.add_part(Kind::Picture, Attach::NotchBottom, 0, Driver::Track, 1, 60., 20.);
    stop(&item.role, 0, (120., 0.), (-30., -20., 60., 20.));
    stop(&item.role, 1, (120., 0.), (-30., 0., 60., 20.));
    item.surface.commit();
    shell.sync();
    desk.frame();
    let at = |x, y| desk.capture(1).at(x, y);
    assert_eq!(at(260, 10), rgba(RED), "left of the notch");
    assert_eq!(at(320, 25), rgba(GREEN), "behind the bar");
    assert_ne!(at(320, 40), rgba(BLUE));
    item.role.set_track(1, 1., 100, Curve::Linear);
    item.surface.commit();
    shell.sync();
    rest(&desk);
    assert_eq!([at(320, 40), at(320, 25)], [rgba(BLUE), rgba(GREEN)]);
}
