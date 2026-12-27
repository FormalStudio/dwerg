//! Pictures cut into parts that move without a commit, and what is laid into them.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_surface_v1::{Attach, Curve, Driver, DwergSurfaceV1, Kind};
use dwerg_test::{Desk, Role};

use super::{button, point, rest};
use crate::windows::{
    app,
    client::{App, Part},
    ms, plain, rgba, shell,
};

const RED: u32 = 0xffe0_1b24;
const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
/// The upper left corner of an open popup of 200 by 100 on an output of 640 by 480 without a panel. It is round, so what
/// is looked at there is a little further in.
const CORNER: (u32, u32) = (220, 6);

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

/// A commit takes along all that was said until then, also what another one said that does not count yet.
#[test]
fn what_is_added_counts_with_its_commit_and_goes_with_the_parts_before_it() {
    let left = |part: &DwergSurfaceV1| {
        part.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 1, 40., 40.);
        stop(part, 0, (20., 20.), (0., 0., 40., 40.));
    };
    let right = |part: &DwergSurfaceV1| {
        part.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 1, 40., 40.);
        stop(part, 0, (120., 20.), (160., 0., 40., 40.));
    };
    let both = [rgba(RED), rgba(BLUE)];
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let seen = || [at(&desk, 20, 20), at(&desk, 180, 20)];
    let surface = shell.surface();
    let made = shell.shell.as_ref().unwrap();
    let role = made.get_surface(&surface, Role::Popup, "calendar".into(), None, &shell.handle, ());
    role.set_size(200, 100);
    left(&role);
    surface.commit();
    shell.sync();
    let popup = Part { surface, role };
    let paint = |shell: &App| shell.paint_with(&popup.surface, (200, 100), |x, _| if x < 100 { RED } else { BLUE });
    right(&popup.role);
    paint(&shell);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    rest(&desk);
    assert_eq!(seen(), both, "the first commit has no picture");

    popup.role.clear_parts();
    popup.surface.commit();
    shell.sync();
    desk.control(&Command::Ready { size: (200, 100), ready: false });
    left(&popup.role);
    popup.role.set_size(100, 60);
    paint(&shell);
    popup.surface.commit();
    right(&popup.role);
    popup.surface.commit();
    popup.role.clear_parts();
    popup.role.set_size(50, 30);
    shell.sync();
    desk.frame();
    assert_eq!(seen(), [at(&desk, 60, 60), at(&desk, 140, 60)], "it is whole for as long as they wait");
    desk.control(&Command::Ready { size: (200, 100), ready: true });
    desk.frame();
    assert_eq!(seen(), both);
    assert_ne!(at(&desk, 60, 60), rgba(RED));
    shell.sync();
    let asked = |shell: &App| shell.last(&popup.role, "Configure").unwrap().to_owned();
    assert!(asked(&shell).contains("width: 100, height: 60"), "{}", asked(&shell));
    popup.surface.commit();
    shell.sync();
    assert!(asked(&shell).contains("width: 50, height: 30"), "{}", asked(&shell));
}

/// How often the shell heard that a track is there.
fn arrivals(shell: &mut App, part: &Part) -> usize {
    shell.sync();
    shell.told(&part.role).into_iter().filter(|event| event.starts_with("Arrived")).count()
}

#[test]
fn a_track_arrives_at_its_end_also_when_that_is_far_or_was_put_off() {
    // One frame a second, since most of them would show the same.
    let desk = Desk::start(&["640x480@1"]);
    let mut shell = shell(&desk);
    let popup = popup(&desk, &mut shell, slider);
    let send = |shell: &mut App, value, duration| {
        popup.role.set_track(7, value, duration, Curve::Linear);
        popup.surface.commit();
        shell.sync();
    };
    send(&mut shell, 1., 90_000);
    desk.advance(ms(89_000));
    assert_eq!(arrivals(&mut shell, &popup), 0);
    desk.advance(ms(1100));
    assert_eq!(arrivals(&mut shell, &popup), 1);

    shell.forget();
    send(&mut shell, 0., 4000);
    desk.advance(ms(2000));
    send(&mut shell, 1., 20_000);
    desk.advance(ms(5000));
    assert_eq!(arrivals(&mut shell, &popup), 0, "another one took its place");
    desk.advance(ms(60_000));
    assert_eq!(arrivals(&mut shell, &popup), 1);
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
    assert_eq!([at(&desk, 50, 50), at(&desk, 4, 26)], [rgba(GREEN); 2]);
    assert_ne!(at(&desk, 50, 10), rgba(GREEN));
    // With the corners that the window has.
    assert_ne!(at(&desk, 99, 74), rgba(GREEN));
    plain(&desk);
    desk.frame();
    assert_eq!(at(&desk, 99, 74), rgba(GREEN));
    app.paint(&window.surface, (100, 100), RED);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!([at(&desk, 50, 50), at(&desk, 50, 10)], [rgba(RED); 2]);
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.advance(ms(200));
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

#[test]
fn an_item_of_the_bar_is_where_the_panel_has_it_also_when_the_panel_comes_later() {
    let desk = Desk::start(&["640x480+notch=100x32"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    let item = shell.part(Role::BarItem, "clock", Some(0), (60, 20));
    item.role.set_anchor(&panel.role, 100., 0., 60., 32.);
    shell.fill(&item, (60, 20), RED);
    let hanging = shell.part(Role::BarItem, "now-playing", Some(0), (60, 20));
    hanging.role.set_anchor(&panel.role, 200., 0., 60., 32.);
    shell.paint(&hanging.surface, (60, 20), BLUE);
    hanging.role.add_part(Kind::Picture, Attach::NotchBottom, 0, Driver::Track, 1, 60., 20.);
    stop(&hanging.role, 0, (0., 0.), (-30., 0., 60., 20.));
    hanging.surface.commit();
    shell.sync();
    let at = |x, y| {
        desk.frame();
        desk.capture(1).at(x, y)
    };
    assert_ne!(at(10, 10), rgba(RED), "without a panel it is nowhere");
    shell.fill(&panel, (640, 32), GREEN);
    assert_eq!([at(110, 10), at(10, 10), at(320, 40)], [rgba(RED), rgba(GREEN), rgba(BLUE)]);
    panel.role.set_size(0, 50);
    shell.fill(&panel, (640, 50), GREEN);
    assert_eq!([at(320, 40), at(320, 60)], [rgba(GREEN), rgba(BLUE)], "it hangs from the bar's lower edge");
    let popup = shell.part(Role::Popup, "calendar", None, (100, 100));
    popup.role.set_anchor(&item.role, 0., 0., 60., 20.);
    popup.role.open();
    shell.fill(&popup, (100, 100), BLUE);
    assert_eq!(desk.report().surfaces[3].rect, Some([80., 56., 100., 100.]));

    // The piece of the panel's picture that the item is in is drawn further right.
    panel.role.add_part(Kind::Picture, Attach::Surface, 0, Driver::Track, 0, 640., 50.);
    stop(&panel.role, 0, (0., 0.), (200., 0., 640., 50.));
    panel.surface.commit();
    shell.sync();
    assert_eq!(at(310, 10), rgba(RED));
    assert_ne!(at(110, 10), rgba(RED));
    assert_eq!(desk.report().surfaces[3].rect, Some([280., 56., 100., 100.]), "and what hangs from the item");
}

#[test]
fn what_the_bar_shows_follows_the_overview_and_the_workspace() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    app.window((100, 100), GREEN);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.paint_with(&panel.surface, (640, 32), |x, _| if x < 20 { RED } else { BLUE });
    for (driver, source, y) in [(Driver::Overview, 0., 0.), (Driver::Workspace, 20., 16.)] {
        panel.role.add_part(Kind::Picture, Attach::Surface, 0, driver, 0, 16., 16.);
        for at in 0..3 {
            stop(&panel.role, at, (source, 0.), (f64::from(at) * 100., y, 16., 16.));
        }
    }
    panel.surface.commit();
    shell.sync();
    // At which stop each of them is.
    let stops = || {
        rest(&desk);
        let picture = desk.capture(1);
        [(RED, 8), (BLUE, 24)].map(|(color, y)| (0..3).find(|at| picture.at(at * 100 + 8, y) == rgba(color)))
    };
    assert_eq!(stops(), [Some(0), Some(0)]);
    for view in [1, 2] {
        desk.control(&Command::Overview { view });
        assert_eq!(stops(), [Some(view), Some(0)]);
    }
    desk.control(&Command::Overview { view: 0 });
    let next = shell.last(&model, "Workspace {").unwrap().to_owned();
    let number = next.split(['{', ',', ':']).nth(2).unwrap().trim().parse().unwrap();
    model.activate_workspace(number);
    shell.sync();
    assert_eq!(stops(), [Some(0), Some(1)], "{next}");
}

#[test]
fn a_label_goes_with_its_window() {
    let desk = Desk::start(&["640x480"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = app.window((100, 100), GREEN);
    let mut shell = shell(&desk);
    desk.control(&Command::Overview { view: 1 });
    let labels = shell.part(Role::Labels, "", Some(0), (640, 480));
    shell.paint(&labels.surface, (640, 480), RED);
    labels.role.add_part(Kind::Picture, Attach::WindowBottom, 1, Driver::Hover, 0, 20., 10.);
    for at in 0..2 {
        stop(&labels.role, at, (0., 0.), (-10., 0., 20., 10.));
    }
    labels.surface.commit();
    shell.sync();
    let label = || {
        rest(&desk);
        desk.capture(1).bounds(rgba(RED))
    };
    let under = || {
        let picture = desk.capture(1).bounds(rgba(GREEN)).unwrap();
        Some([picture[0] + picture[2] / 2. - 10., picture[1] + picture[3], 20., 10.])
    };
    // The middle of a window can be between two pixels.
    let beside = || label().unwrap().iter().zip(under().unwrap()).all(|(label, under)| (label - under).abs() <= 0.5);
    assert!(beside(), "{:?} {:?}", label(), under());
    let before = under();
    app.paint(&window.surface, (200, 160), GREEN);
    window.surface.commit();
    app.sync();
    assert!(beside(), "without a commit of the shell: {:?} {:?}", label(), under());
    assert_ne!(under(), before);
    window.toplevel.destroy();
    app.sync();
    assert_eq!(label(), None);
}

#[test]
fn a_panel_with_a_frame_takes_only_its_room_and_nothing_is_behind_it() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    desk.frame();
    let empty = desk.capture(1).at(300, 10);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 192));
    shell.paint_with(&panel.surface, (640, 192), |_, y| if y < 32 { RED } else { BLUE });
    // One piece goes on below the frame.
    let lay = |height: f64| {
        panel.role.add_part(Kind::Frame, Attach::Surface, 0, Driver::Overview, 0, 0., 0.);
        stop(&panel.role, 0, (0., 0.), (0., 0., 640., height));
        panel.role.add_part(Kind::Picture, Attach::Surface, 0, Driver::Overview, 0, 100., 160.);
        stop(&panel.role, 0, (0., 32.), (0., 0., 100., 160.));
        panel.surface.commit();
    };
    lay(32.);
    shell.sync();
    let mut app = app(&desk);
    let window = app.window((200, 100), GREEN);
    window.toplevel.set_maximized();
    app.sync();
    let room = |app: &App| app.last(&window.toplevel, "Configure ").unwrap().to_owned();
    assert!(room(&app).starts_with("Configure { width: 640, height: 448"), "{}", room(&app));
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 448), GREEN);
    window.surface.commit();
    app.sync();
    desk.advance(ms(200));
    let picture = desk.capture(1);
    assert_eq!([picture.at(50, 10), picture.at(300, 10)], [rgba(BLUE), empty]);

    assert_eq!(picture.at(50, 100), rgba(GREEN));
    point(&desk, 50., 100.);
    button(&desk, true);
    button(&desk, false);
    app.sync();
    shell.sync();
    assert!(app.last(&app.pointer, "Button").is_some(), "the panel ends where its frame does");
    assert!(shell.last(&shell.pointer, "Button").is_none());

    panel.role.clear_parts();
    lay(48.);
    shell.sync();
    app.sync();
    assert!(room(&app).starts_with("Configure { width: 640, height: 432"), "{}", room(&app));
}
