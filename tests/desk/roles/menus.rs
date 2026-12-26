//! How the menus of the shell, and the names of what the pointer is on, come and go.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_surface_v1::{Attach, Curve, Driver, Kind};
use dwerg_test::{Desk, Role};
use wayland_client::Proxy;
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor, Gravity, XdgPositioner};

use super::{point, reduce_motion, rest};
use crate::windows::{
    app,
    client::{App, Part, Popup},
    ms, shell,
};

const BLACK: u32 = 0xff00_0000;
const BLUE: u32 = 0xff00_00ff;
const WHITE: u32 = 0xffff_ffff;

/// An open popup of the shell on the last output, black, 300 by 200 with its corner at 170, 8.
fn parent(desk: &Desk, shell: &mut App) -> Part {
    let part = shell.part(Role::Popup, "quick-settings", None, (300, 200));
    shell.fill(&part, (300, 200), BLACK);
    part.role.open();
    part.surface.commit();
    shell.sync();
    rest(desk);
    part
}

fn above(shell: &App, size: (i32, i32), rect: (i32, i32, i32, i32)) -> XdgPositioner {
    let positioner = shell.below(size, rect);
    positioner.set_anchor(Anchor::TopLeft);
    positioner.set_gravity(Gravity::TopRight);
    positioner
}

fn hang(shell: &mut App, part: &Part, place: &XdgPositioner, size: (i32, i32), color: u32, menu: bool) -> Popup {
    let popup = shell.bare_popup(None, place);
    part.role.get_popup(&popup.popup);
    if menu {
        popup.popup.grab(&shell.seat, 0);
    }
    shell.show_popup(&popup, size, color);
    popup
}

fn close(shell: &mut App, popup: &Popup) {
    popup.popup.destroy();
    popup.xdg.destroy();
    popup.surface.destroy();
    shell.sync();
}

/// How light a menu is in its middle and where its upper, lower and right edges are, a millisecond later.
fn look(desk: &Desk, (x, y): (u32, u32)) -> [i32; 4] {
    desk.advance(ms(1));
    let picture = desk.capture(1);
    let light = |x: u32, y: u32| i32::from(picture.at(x, y)[0]);
    let step = |a: (u32, u32), b: (u32, u32)| light(a.0, a.1) - light(b.0, b.1);
    let top = (1..y).max_by_key(|y| step((x, *y), (x, y - 1))).unwrap();
    let bottom = (y..479).max_by_key(|y| step((x, *y), (x, y + 1))).unwrap();
    let right = (x..639).max_by_key(|x| step((*x, y), (x + 1, y))).unwrap();
    [light(x, y), top as i32, bottom as i32, right as i32]
}

fn jump(seen: &[[i32; 4]], what: usize) -> u32 {
    seen.windows(2).map(|two| two[1][what].abs_diff(two[0][what])).max().unwrap()
}

#[test]
fn a_menu_grows_from_its_item_and_turns_round_where_it_is() {
    for (up, middle, still) in [(false, (280, 88), 1), (true, (280, 108), 2)] {
        let desk = Desk::start(&["640x480@1000"]);
        let mut shell = shell(&desk);
        let part = parent(&desk, &mut shell);
        let size = (200, 100);
        // From 180, 38 down to 138, or from 180, 158 up to 58.
        let show = |shell: &mut App| {
            let place = if up { above(shell, size, (10, 150, 20, 20)) } else { shell.below(size, (10, 10, 20, 20)) };
            hang(shell, &part, &place, size, WHITE, true)
        };
        let menu = show(&mut shell);
        let mut seen: Vec<_> = (0..40).map(|_| look(&desk, middle)).collect();
        close(&mut shell, &menu);
        seen.extend((0..20).map(|_| look(&desk, middle)));
        let menu = show(&mut shell);
        seen.extend((0..50).map(|_| look(&desk, middle)));
        desk.advance(ms(300));
        let rests = look(&desk, middle);

        assert!(seen[0][0] < 10 && seen[39][0] > 100, "{seen:?}");
        assert!(seen[40][0] > seen[39][0] && seen[60][0] < seen[59][0], "it keeps its speed for a moment: {seen:?}");
        assert!((50..seen[42][0] - 20).contains(&seen[59][0]), "{seen:?}");
        assert!(jump(&seen, 0) <= 7, "{seen:?}");
        let clear = &seen[8..];
        assert!((1..4).all(|edge| jump(clear, edge) <= 1), "{seen:?}");
        let [grows, stays] = [3 - still, still].map(|edge| clear[0][edge].abs_diff(rests[edge]));
        assert!(grows >= 2 && stays == 0, "the edge at the item stays: {seen:?}");
        assert!(rests[3] - clear[0][3] >= 6, "the item is at the left end: {seen:?}");
        let at_rest = if up { [255, 56, 155, 379] } else { [255, 36, 135, 379] };
        assert_eq!(rests, at_rest);

        close(&mut shell, &menu);
        let seen: Vec<_> = (0..30).map(|_| look(&desk, middle)).collect();
        assert!(seen[20][0] > 50 && jump(&seen, 0) <= 7, "{seen:?}");
        desk.advance(ms(300));
        assert_eq!(look(&desk, middle)[0], 0);
    }
}

#[test]
fn a_menu_that_hangs_from_something_else_now_closes_towards_that_and_never_jumps() {
    let desk = Desk::start(&["640x480@1000"]);
    let mut shell = shell(&desk);
    let part = parent(&desk, &mut shell);
    let size = (200, 100);
    // Both are from 180, 36 to 380, 136: one from an item at the left end, one from an item at the right end.
    let left = shell.below(size, (10, 10, 20, 20));
    let right = shell.below(size, (190, 10, 20, 20));
    right.set_anchor(Anchor::BottomRight);
    right.set_gravity(Gravity::BottomLeft);
    let repositioned = |shell: &mut App, menu: &Popup, place: &XdgPositioner| {
        menu.popup.reposition(place, 1);
        shell.sync();
        assert!(shell.last(&menu.popup, "Repositioned").is_some());
        shell.ack(&menu.xdg);
        menu.surface.commit();
        shell.sync();
    };
    let looks = |count| (0..count).map(|_| look(&desk, (280, 88))).collect::<Vec<_>>();
    let edge = |seen: &[[i32; 4]]| seen.last().unwrap()[3];

    // At rest.
    let menu = hang(&mut shell, &part, &left, size, WHITE, true);
    desk.advance(ms(300));
    repositioned(&mut shell, &menu, &right);
    close(&mut shell, &menu);
    let seen = looks(30);
    assert!(seen.iter().all(|seen| seen[1] == 36 && seen[3] == 379), "the edge at its item stays: {seen:?}");
    assert!(seen[29][2] <= 133, "{seen:?}");
    desk.advance(ms(300));

    // Half way in, and turned round twice after that.
    let menu = hang(&mut shell, &part, &left, size, WHITE, true);
    let mut seen = looks(18);
    assert!(edge(&seen) < 377, "{seen:?}");
    repositioned(&mut shell, &menu, &right);
    seen.extend(looks(6));
    close(&mut shell, &menu);
    seen.extend(looks(6));
    let menu = hang(&mut shell, &part, &right, size, WHITE, true);
    seen.extend(looks(40));
    assert!((1..4).all(|edge| jump(&seen[8..], edge) <= 1) && jump(&seen, 0) <= 7, "{seen:?}");
    desk.advance(ms(300));
    close(&mut shell, &menu);
    let seen = looks(30);
    assert!(seen.iter().all(|seen| seen[3] == 379), "{seen:?}");
}

#[test]
fn with_reduced_motion_a_menu_only_fades() {
    let desk = Desk::start(&["640x480@1000"]);
    reduce_motion(&desk);
    let mut shell = shell(&desk);
    let part = parent(&desk, &mut shell);
    let place = shell.below((200, 100), (10, 10, 20, 20));
    let menu = hang(&mut shell, &part, &place, (200, 100), WHITE, true);
    let mut seen: Vec<_> = (0..40).map(|_| look(&desk, (280, 88))).collect();
    close(&mut shell, &menu);
    seen.extend((0..20).map(|_| look(&desk, (280, 88))));
    assert!(seen[0][0] < 10 && seen[39][0] > 100 && seen[59][0] < seen[42][0], "{seen:?}");
    assert!(seen[8..].iter().all(|seen| seen[1..] == [36, 135, 379]), "{seen:?}");
}

#[test]
fn a_name_that_replaces_another_is_there_at_once() {
    let desk = Desk::start(&["640x480@1000"]);
    let mut shell = shell(&desk);
    let part = parent(&desk, &mut shell);
    let size = (60, 40);
    // The first is from 180, 38, the second from 280, 38.
    let name = |shell: &mut App, x| hang(shell, &part, &shell.below(size, (x, 10, 20, 20)), size, WHITE, false);
    let lights = || {
        desk.advance(ms(1));
        let picture = desk.capture(1);
        [picture.at(210, 58)[0], picture.at(310, 58)[0]]
    };
    let first = name(&mut shell, 10);
    assert!(lights()[0] < 10, "it fades in where none was");
    desk.advance(ms(300));
    assert_eq!(lights(), [255, 0]);

    close(&mut shell, &first);
    let second = name(&mut shell, 110);
    assert_eq!(lights(), [0, 255]);
    let first = name(&mut shell, 10);
    close(&mut shell, &second);
    assert_eq!(lights(), [255, 0], "also when the other one goes after it");

    close(&mut shell, &first);
    desk.advance(ms(20));
    let before = lights()[0];
    let second = name(&mut shell, 110);
    let [gone, light] = lights();
    assert_eq!(gone, 0);
    assert!((50..250).contains(&before) && light.abs_diff(before) <= 7, "from {before} to {light}");
    desk.advance(ms(300));
    assert_eq!(lights(), [0, 255]);

    close(&mut shell, &second);
    let place = shell.below((200, 100), (110, 10, 20, 20));
    let menu = hang(&mut shell, &part, &place, (200, 100), WHITE, true);
    let menus = || {
        desk.advance(ms(1));
        desk.capture(1).at(440, 58)[0]
    };
    assert!(menus() < 10, "a menu does not go on from a name");
    desk.advance(ms(300));
    close(&mut shell, &menu);
    name(&mut shell, 110);
    assert!(menus() > 200, "nor a name from a menu");
}

#[test]
fn the_pointer_is_on_a_menu_when_that_has_grown_under_it_and_off_it_when_it_closes() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let part = parent(&desk, &mut shell);
    point(&desk, 377., 60.);
    shell.sync();
    shell.forget();
    let place = shell.below((200, 100), (10, 10, 20, 20));
    let menu = hang(&mut shell, &part, &place, (200, 100), WHITE, true);
    let enters = |shell: &App, on: &Popup| {
        let of = |event: &&str| event.starts_with("Enter") && event.contains(&on.surface.id().to_string());
        shell.told(&shell.pointer).into_iter().filter(of).count()
    };
    assert_eq!(enters(&shell, &menu), 0);
    rest(&desk);
    shell.sync();
    assert_eq!(enters(&shell, &menu), 1);
    menu.popup.destroy();
    shell.sync();
    assert!(shell.last(&shell.pointer, "Leave").is_some(), "though it can still be seen");
}

/// A menu that is opened with a key would take one that moves for the user's hand.
#[test]
fn a_pointer_that_rests_does_not_move_over_a_menu_that_grows_under_it() {
    for output in ["640x480@1000", "800x600@1000*1.25"] {
        let desk = Desk::start(&[output]);
        let mut shell = shell(&desk);
        let part = parent(&desk, &mut shell);
        point(&desk, 210., 105.);
        shell.sync();
        shell.forget();
        let place = shell.below((200, 100), (10, 10, 20, 20));
        let menu = hang(&mut shell, &part, &place, (200, 100), WHITE, true);
        rest(&desk);
        shell.sync();
        // The menu has its corner at 180, 36.
        let told = shell.told(&shell.pointer);
        let [enter] = told.iter().filter(|event| event.starts_with("Enter")).collect::<Vec<_>>()[..] else {
            panic!("{told:?}")
        };
        assert!(enter.contains(&menu.surface.id().to_string()) && enter.contains("surface_x: 30.0, surface_y: 69.0"));
        assert!(!told.iter().any(|event| event.starts_with("Motion")), "{told:?}");

        // Another one from the middle of that, whose corner is at 190, 66.
        shell.forget();
        let below = shell.below((100, 60), (10, 10, 20, 20));
        let submenu = shell.bare_popup(Some(&menu.xdg), &below);
        submenu.popup.grab(&shell.seat, 0);
        shell.show_popup(&submenu, (100, 60), BLUE);
        rest(&desk);
        shell.sync();
        let enter = shell.last(&shell.pointer, "Enter").unwrap();
        assert!(enter.contains("surface_x: 20.0, surface_y: 39.0"), "{enter}");
        assert_eq!(shell.last(&shell.pointer, "Motion"), None);
    }
}

#[test]
fn a_pointer_that_rests_does_not_move_over_a_popup_that_opens_under_it() {
    for (output, framed) in [("640x480@1000", false), ("640x480@1000", true), ("800x600@1000*1.25", false)] {
        let desk = Desk::start(&[output]);
        let mut shell = shell(&desk);
        point(&desk, 210., 105.);
        let part = shell.part(Role::Popup, "quick-settings", None, (300, 200));
        shell.fill(&part, (300, 200), BLACK);
        if framed {
            // It grows to the left and down, and its picture stays where it is.
            part.role.add_part(Kind::Frame, Attach::Surface, 0, Driver::Track, 1, 0., 0.);
            part.role.add_stop(0, 0., 0., 20., 0., 280., 150., 0., 0., 0., 1., 0);
            part.role.add_stop(1, 0., 0., 0., 0., 300., 200., 0., 0., 0., 1., 0);
            part.role.set_track(1, 1., 100, Curve::EaseOutQuad);
        }
        shell.sync();
        shell.forget();
        part.role.open();
        part.surface.commit();
        shell.sync();
        rest(&desk);
        shell.sync();
        let told = shell.told(&shell.pointer);
        let [enter] = told.iter().filter(|event| event.starts_with("Enter")).collect::<Vec<_>>()[..] else {
            panic!("{output}, {framed}: {told:?}")
        };
        // The picture has its corner at 170, 6. With the frame, which is in the middle at its first stop, it is at 160.
        let x = if framed { 50. } else { 40. };
        assert!(enter.contains(&format!("surface_x: {x:?}, surface_y: 99.0")), "{output}, {framed}: {enter}");
        assert!(!told.iter().any(|event| event.starts_with("Motion")), "{output}, {framed}: {told:?}");
    }
}

#[test]
fn a_menu_goes_with_its_output_and_those_of_apps_have_no_motion() {
    let desk = Desk::start(&["640x480@1000", "640x480"]);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    let window = app.window((640, 480), BLACK);
    desk.advance(ms(200));
    let popup = app.bare_popup(Some(&window.xdg), &app.below((100, 60), (10, 10, 20, 20)));
    app.show_popup(&popup, (100, 60), BLUE);
    desk.advance(ms(1));
    assert_eq!(desk.capture(1).at(60, 60), [0, 0, 255, 255]);
    close(&mut app, &popup);
    desk.advance(ms(1));
    assert_eq!(desk.capture(1).at(60, 60), [0, 0, 0, 255]);

    point(&desk, 900., 300.);
    let part = parent(&desk, &mut shell);
    let place = shell.below((200, 100), (10, 10, 20, 20));
    let menu = hang(&mut shell, &part, &place, (200, 100), WHITE, true);
    desk.advance(ms(50));
    let below = shell.below((40, 20), (10, 10, 20, 20));
    let submenu = shell.bare_popup(Some(&menu.xdg), &below);
    submenu.popup.grab(&shell.seat, 0);
    shell.show_popup(&submenu, (40, 20), BLUE);
    desk.advance(ms(50));
    desk.control(&Command::Disconnect { output: 2 });
    shell.sync();
    assert!(shell.last(&menu.popup, "PopupDone").is_some());
    rest(&desk);
    assert_eq!(desk.capture(1).at(280, 88), [0, 0, 0, 255]);
}
