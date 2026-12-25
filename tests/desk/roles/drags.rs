//! What the shell has the pointer carry.

use dwerg_comp::control::{Command, Touch};
use dwerg_protocol::client::dwerg_drag_v1::DwergDragV1;
use dwerg_test::{Client, Desk, Role};
use wayland_client::Proxy;

use super::{button, key, point, reduce_motion, rest};
use crate::windows::{
    app,
    client::{App, Part},
    ms, rgba, shell,
};

const RED: u32 = 0xffe0_1b24;
const BLUE: u32 = 0xff35_84e4;
/// The upper left corner of an open popup of 300 by 200 on an output of 640 by 480 without a panel.
const CORNER: (f64, f64) = (170., 8.);
const WHITE: u32 = 0xffff_ffff;
/// `BTN_RIGHT` and `KEY_ESC`.
const RIGHT: u32 = 0x111;
const ESCAPE: u32 = 1;

/// How a drag of the scene ends.
type End<'a> = &'a dyn Fn(&mut Scene, &DwergDragV1);

struct Scene {
    shell: App,
    popup: Part,
    icon: Part,
}

/// An open popup with a place at its right that takes drops.
fn scene(desk: &Desk) -> Scene {
    let mut shell = shell(desk);
    let popup = shell.part(Role::Popup, "folder", None, (300, 200));
    popup.role.add_drop_target(9, 200., 0., 100., 200.);
    popup.role.open();
    shell.fill(&popup, (300, 200), BLUE);
    let icon = shell.part(Role::DragIcon, "", None, (40, 40));
    shell.fill(&icon, (40, 40), RED);
    rest(desk);
    Scene { shell, popup, icon }
}

impl Scene {
    /// Lifts the icon at the middle of a thing of its size, whose corner is at 30, 30 in the popup.
    fn lift(&mut self, desk: &Desk) -> DwergDragV1 {
        point(desk, CORNER.0 + 50., CORNER.1 + 50.);
        button(desk, true);
        let pointer = self.shell.pointer.clone();
        self.carry(desk, &pointer)
    }

    /// Has the icon carried by what was pressed last.
    fn carry(&mut self, desk: &Desk, by: &impl Proxy) -> DwergDragV1 {
        self.shell.sync();
        let serial = self.shell.serial(by);
        let drag = self.popup.role.start_drag(&self.icon.role, 20., 20., serial, &self.shell.handle, ());
        self.shell.sync();
        desk.frame();
        drag
    }

    fn told(&mut self, drag: &DwergDragV1) -> Vec<String> {
        self.shell.sync();
        self.shell.told(drag).into_iter().map(str::to_owned).collect()
    }
}

fn is_red(desk: &Desk, x: f64, y: f64) -> bool {
    desk.capture(1).at(x as u32, y as u32) == rgba(RED)
}

#[test]
fn a_carried_icon_is_under_the_pointer_in_the_same_frame_without_a_commit() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let drag = scene.lift(&desk);
    assert!(is_red(&desk, CORNER.0 + 50., CORNER.1 + 50.), "it is where it lay");
    scene.shell.sync();
    assert!(scene.shell.last(&scene.shell.pointer, "Leave").is_some());
    let commits = || desk.report().surfaces.iter().map(|surface| surface.commits).sum::<u64>();
    let before = commits();
    for (x, y) in [(100., 300.), (500., 400.), (600., 100.), (60., 60.)] {
        point(&desk, x, y);
        desk.frame();
        assert!(is_red(&desk, x, y), "at {x}, {y}");
        assert!(is_red(&desk, x - 17., y - 17.) && is_red(&desk, x + 17., y + 17.), "around {x}, {y}");
        assert!(!is_red(&desk, x + 26., y), "at {x}, {y}");
    }
    assert_eq!(commits(), before);
    assert_eq!(scene.told(&drag), [""; 0], "over nothing that takes it");
    assert!(scene.shell.last(&scene.shell.pointer, "Button").unwrap().contains("Pressed"), "no release");
}

#[test]
fn escape_that_cancels_a_drag_stops_a_key_that_repeats_as_any_key_does() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let drag = scene.lift(&desk);
    // `KEY_VOLUMEUP`.
    desk.control(&Command::Key { code: 115, pressed: true });
    desk.advance(ms(1000));
    assert!(desk.report().actions.len() > 3);
    key(&desk, ESCAPE, true);
    assert_eq!(scene.told(&drag), ["Cancelled"]);
    desk.control(&Command::Reset);
    desk.advance(ms(1000));
    assert_eq!(desk.report().actions, [""; 0]);
}

#[test]
fn a_drop_flies_into_the_rectangle_and_goes_with_the_picture_that_has_it() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let drag = scene.lift(&desk);
    point(&desk, CORNER.0 + 250., CORNER.1 + 150.);
    let over = scene.told(&drag).pop().unwrap();
    assert!(over.starts_with("Over { surface: Some(") && over.ends_with("target: 9, x: 250.0, y: 150.0 }"), "{over}");
    button(&desk, false);
    assert_eq!(scene.told(&drag).last().unwrap(), "Dropped");
    desk.advance(ms(100));
    assert!(is_red(&desk, CORNER.0 + 250., CORNER.1 + 150.), "it waits for the answer");
    drag.finish(1, 210., 10., 20., 20.);
    scene.shell.sync();
    let (x, y) = (CORNER.0 + 220., CORNER.1 + 20.);
    let arrived = || is_red(&desk, x, y) && is_red(&desk, x + 8., y + 8.) && !is_red(&desk, x + 12., y);
    let steps = (0..50).take_while(|_| !arrived()).inspect(|_| desk.advance(ms(20))).count();
    assert!(steps < 30, "it took {steps} steps of 20 ms");
    // The rest of its way is less than a pixel and takes 150 ms.
    desk.advance(ms(180));
    assert_eq!(scene.told(&drag).last().unwrap(), "Landed");
    assert!(arrived(), "it waits for the picture that has it");
    scene.popup.surface.commit();
    scene.shell.sync();
    desk.frame();
    assert!(!is_red(&desk, x, y));
}

#[test]
fn a_mouse_that_is_pulled_out_drops_nothing() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let drag = scene.lift(&desk);
    point(&desk, CORNER.0 + 250., CORNER.1 + 150.);
    desk.control(&Command::ButtonLost { code: crate::windows::LEFT });
    assert_eq!(scene.told(&drag).last().unwrap(), "Cancelled");
}

#[test]
fn what_nothing_takes_flies_home() {
    let desk = Desk::start(&["640x480"]);
    let home = (CORNER.0 + 50., CORNER.1 + 50.);
    let refused = |scene: &mut Scene, drag: &DwergDragV1| {
        point(&desk, CORNER.0 + 250., CORNER.1 + 150.);
        button(&desk, false);
        drag.finish(0, 0., 0., 0., 0.);
        assert_eq!(scene.told(drag).last().unwrap(), "Dropped");
    };
    let silent = |scene: &mut Scene, drag: &DwergDragV1| {
        point(&desk, CORNER.0 + 250., CORNER.1 + 150.);
        button(&desk, false);
        assert_eq!(scene.told(drag).last().unwrap(), "Dropped");
        desk.advance(ms(1000));
    };
    let outside = |scene: &mut Scene, drag: &DwergDragV1| {
        point(&desk, 600., 400.);
        button(&desk, false);
        assert_eq!(scene.told(drag), ["Cancelled"]);
    };
    let escape = |scene: &mut Scene, drag: &DwergDragV1| {
        point(&desk, 600., 400.);
        key(&desk, ESCAPE, true);
        key(&desk, ESCAPE, false);
        assert_eq!(scene.told(drag), ["Cancelled"]);
        assert!(scene.shell.last(&scene.shell.keyboard, "Key {").is_none(), "the popup does not hear of it");
        button(&desk, false);
    };
    let ends: [End<'_>; 4] = [&refused, &silent, &outside, &escape];
    let mut scene = scene(&desk);
    for (i, end) in ends.into_iter().enumerate() {
        let drag = scene.lift(&desk);
        end(&mut scene, &drag);
        desk.advance(ms(150));
        assert!(!is_red(&desk, 600., 400.) && !is_red(&desk, home.0 + 15., home.1 + 15.), "end {i}: on its way");
        let landed = |scene: &mut Scene| scene.told(&drag).last().is_some_and(|last| last == "Landed");
        assert!(!landed(&mut scene), "end {i}: on its way");
        let steps = (0..50).take_while(|_| !landed(&mut scene)).inspect(|_| desk.advance(ms(20))).count();
        assert!(steps < 50 && is_red(&desk, home.0, home.1), "end {i}: it lies there until the original is whole");
        scene.popup.surface.commit();
        scene.shell.sync();
        desk.frame();
        assert!(!is_red(&desk, home.0, home.1), "end {i}: it is gone, and the original is there");
        scene.shell.forget();
    }
}

#[test]
fn what_is_refused_flies_to_where_its_place_is_now() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    for still in [false, true] {
        if still {
            reduce_motion(&desk);
        }
        for (rect, seen) in [((130., 80., 40., 40.), true), ((0., 100., 0., 0.), false)] {
            let drag = scene.lift(&desk);
            point(&desk, 600., 400.);
            drag.set_home(rect.0, rect.1, rect.2, rect.3);
            scene.shell.sync();
            key(&desk, ESCAPE, true);
            key(&desk, ESCAPE, false);
            button(&desk, false);
            let landed = |scene: &mut Scene| scene.told(&drag).last().is_some_and(|last| last == "Landed");
            let steps = (0..60).take_while(|_| !landed(&mut scene)).inspect(|_| desk.advance(ms(20))).count();
            desk.frame();
            assert!(steps < 60, "{rect:?}, {still}");
            assert!(!is_red(&desk, CORNER.0 + 50., CORNER.1 + 50.), "{rect:?}, {still}: not to where it was");
            assert_eq!(is_red(&desk, CORNER.0 + 150., CORNER.1 + 100.), seen, "{rect:?}, {still}");
            let red = desk.capture(1).bounds(rgba(RED));
            assert_eq!(red.is_some(), seen, "{rect:?}, {still}: {red:?}");
            scene.popup.surface.commit();
            scene.shell.sync();
            desk.frame();
            scene.shell.forget();
        }
    }
}

#[test]
fn what_was_carried_lands_once_whatever_happens_on_its_way() {
    let escape = |desk: &Desk, scene: &mut Scene, drag: &DwergDragV1| {
        let landed = |scene: &mut Scene| scene.told(drag).last().is_some_and(|last| last == "Landed");
        let steps = (0..100).take_while(|_| !landed(scene)).inspect(|_| desk.advance(ms(10))).count();
        assert!(steps < 100 && is_red(desk, CORNER.0 + 50., CORNER.1 + 50.), "it waits for the next picture");
        key(desk, ESCAPE, true);
        key(desk, ESCAPE, false);
        scene.popup.surface.commit();
    };
    let gone = |_: &Desk, scene: &mut Scene, _: &DwergDragV1| {
        scene.popup.role.destroy();
        scene.popup.surface.destroy();
    };
    type Way<'a> = &'a dyn Fn(&Desk, &mut Scene, &DwergDragV1);
    let ways: [(&str, Way<'_>); 2] = [("Escape", &escape), ("without the surface", &gone)];
    for (name, way) in ways {
        for accepted in [false, true] {
            let desk = Desk::start(&["640x480"]);
            let mut scene = scene(&desk);
            let drag = scene.lift(&desk);
            point(&desk, CORNER.0 + 250., CORNER.1 + 150.);
            button(&desk, false);
            // Accepted, it goes to the same place as home.
            drag.finish(accepted.into(), 30., 30., 40., 40.);
            scene.shell.sync();
            desk.advance(ms(50));
            way(&desk, &mut scene, &drag);
            scene.shell.sync();
            desk.advance(ms(1500));
            let told = scene.told(&drag);
            let count = |what: &str| told.iter().filter(|event| *event == what).count();
            assert_eq!(
                [count("Dropped"), count("Landed"), count("Cancelled")],
                [1, 1, 0],
                "{name}, {accepted}: {told:?}"
            );
            assert_eq!(told.last().unwrap(), "Landed");
            assert!(!is_red(&desk, CORNER.0 + 50., CORNER.1 + 50.), "{name}, {accepted}: nothing is left");
        }
    }
}

#[test]
fn a_drag_whose_press_is_over_is_cancelled() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    point(&desk, CORNER.0 + 50., CORNER.1 + 50.);
    button(&desk, true);
    scene.shell.sync();
    let serial = scene.shell.serial(&scene.shell.pointer);
    button(&desk, false);
    let drag = scene.popup.role.start_drag(&scene.icon.role, 0., 0., serial, &scene.shell.handle, ());
    assert_eq!(scene.told(&drag), ["Cancelled", "Landed"]);
    desk.frame();
    assert!(!is_red(&desk, CORNER.0 + 60., CORNER.1 + 60.));
}

#[test]
fn a_drag_of_an_icon_without_a_picture_ends_no_other_drag() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let empty = scene.shell.part(Role::DragIcon, "", None, (40, 40));
    let icon = std::mem::replace(&mut scene.icon, empty);
    let nothing = scene.lift(&desk);
    button(&desk, false);
    assert_eq!(scene.told(&nothing), ["Cancelled"]);
    scene.icon = icon;
    let drag = scene.lift(&desk);
    point(&desk, 500., 400.);
    desk.advance(ms(2000));
    assert!(is_red(&desk, 500., 400.));
    assert_eq!(scene.told(&drag), [""; 0]);
}

#[test]
fn what_is_below_a_drag_hears_nothing_of_the_buttons_that_were_down() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    app.window((640, 480), WHITE);
    let mut scene = scene(&desk);
    let right = |pressed| desk.control(&Command::Button { code: RIGHT, pressed });
    let ends: [&dyn Fn(); 2] = [&|| {}, &|| {
        key(&desk, ESCAPE, true);
        key(&desk, ESCAPE, false);
    }];
    for (i, end) in ends.into_iter().enumerate() {
        scene.popup.role.open();
        scene.popup.surface.commit();
        scene.shell.sync();
        rest(&desk);
        point(&desk, CORNER.0 + 50., CORNER.1 + 50.);
        button(&desk, true);
        scene.shell.sync();
        let serial = scene.shell.serial(&scene.shell.pointer);
        right(true);
        let drag = scene.popup.role.start_drag(&scene.icon.role, 20., 20., serial, &scene.shell.handle, ());
        // While it is open the app would get no input.
        scene.popup.role.close();
        scene.shell.sync();
        point(&desk, 600., 400.);
        app.sync();
        app.forget();
        end();
        button(&desk, false);
        right(false);
        assert_eq!(scene.told(&drag), ["Cancelled"]);
        app.sync();
        assert!(app.last(&app.pointer, "Enter").is_some(), "end {i}");
        assert!(app.last(&app.pointer, "Button").is_none(), "end {i}: a release without a press");
        rest(&desk);
    }
    button(&desk, true);
    app.sync();
    assert!(app.last(&app.pointer, "Button").is_some(), "the next press is an ordinary one");
}

#[test]
fn a_finger_carries_and_drops_and_the_mouse_does_not_pull_at_it() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let (x, y) = (CORNER.0 + 50., CORNER.1 + 50.);
    desk.touch(Touch::Down { finger: 0, x, y });
    let touch = scene.shell.touch.clone();
    let drag = scene.carry(&desk, &touch);
    desk.touch(Touch::Move { finger: 0, x: 500., y: 400. });
    desk.frame();
    assert!(is_red(&desk, 500., 400.));
    point(&desk, 100., 300.);
    desk.frame();
    assert!(is_red(&desk, 500., 400.) && !is_red(&desk, 100., 300.));
    desk.touch(Touch::Move { finger: 0, x: CORNER.0 + 250., y: CORNER.1 + 150. });
    desk.touch(Touch::Up { finger: 0 });
    let told = scene.told(&drag);
    assert!(told[0].starts_with("Over { surface: Some(") && told[1] == "Dropped", "{told:?}");
}

/// What two fingers did on a screen, by the milliseconds since the one before: the first one holds the thing still over
/// the place that takes it, and the second one scrolls beside it and is lifted first.
const TWO_FINGERS: [(u64, Touch); 9] = [
    (16, Touch::Move { finger: 0, x: CORNER.0 + 240., y: CORNER.1 + 150. }),
    (120, Touch::Down { finger: 1, x: CORNER.0 + 100., y: CORNER.1 + 160. }),
    (16, Touch::Move { finger: 1, x: CORNER.0 + 100., y: CORNER.1 + 140. }),
    (8, Touch::Move { finger: 0, x: CORNER.0 + 250., y: CORNER.1 + 150. }),
    (8, Touch::Move { finger: 1, x: CORNER.0 + 101., y: CORNER.1 + 100. }),
    (16, Touch::Move { finger: 1, x: CORNER.0 + 101., y: CORNER.1 + 60. }),
    (16, Touch::Up { finger: 1 }),
    (200, Touch::Down { finger: 1, x: CORNER.0 + 20., y: CORNER.1 + 20. }),
    (40, Touch::Up { finger: 1 }),
];

#[test]
fn a_second_finger_works_on_while_the_first_one_carries() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    desk.touch(Touch::Down { finger: 0, x: CORNER.0 + 50., y: CORNER.1 + 50. });
    let touch = scene.shell.touch.clone();
    let drag = scene.carry(&desk, &touch);
    scene.shell.forget();
    for (wait, touch) in TWO_FINGERS {
        desk.advance(ms(wait));
        desk.touch(touch);
    }
    desk.frame();
    assert!(is_red(&desk, CORNER.0 + 250., CORNER.1 + 150.), "the first one has it");
    scene.shell.sync();
    let told = scene.shell.told(&touch);
    let of = |kind: &str| told.iter().filter(|event| event.starts_with(kind)).count();
    assert_eq!([of("Down"), of("Motion"), of("Up"), of("Cancel")], [2, 3, 2, 0], "{told:?}");
    desk.touch(Touch::Up { finger: 0 });
    let told = scene.told(&drag);
    assert!(told[0].starts_with("Over { surface: Some(") && told.last().unwrap() == "Dropped", "{told:?}");
}

#[test]
fn a_target_that_goes_away_under_a_hand_that_rests_takes_nothing() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let target = |scene: &mut Scene| {
        let panel = scene.shell.part(Role::Panel, "", Some(0), (0, 32));
        panel.role.add_drop_target(3, 0., 0., 640., 32.);
        scene.shell.fill(&panel, (640, 32), BLUE);
        panel
    };
    type Leave = fn(&Scene, &Part);
    let leaves: [Leave; 4] = [
        |_, panel| {
            panel.surface.attach(None, 0, 0);
            panel.surface.commit();
        },
        |_, panel| panel.role.destroy(),
        |_, panel| panel.surface.destroy(),
        |scene, _| scene.popup.role.close(),
    ];
    for (i, leave) in leaves.into_iter().enumerate() {
        let panel = target(&mut scene);
        let drag = scene.lift(&desk);
        // The last one is over the popup.
        let over = if i == 3 { (CORNER.0 + 250., CORNER.1 + 150.) } else { (600., 16.) };
        point(&desk, over.0, over.1);
        assert!(scene.told(&drag).pop().unwrap().starts_with("Over { surface: Some("), "way {i}");
        leave(&scene, &panel);
        assert!(scene.told(&drag).pop().unwrap().starts_with("Over { surface: None"), "way {i}");
        button(&desk, false);
        assert_eq!(scene.told(&drag).pop().unwrap(), "Cancelled", "way {i}");
        rest(&desk);
        if i == 0 {
            panel.role.destroy();
        }
    }
}

#[test]
fn a_lock_ends_a_drag_and_closes_the_popup() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let drag = scene.lift(&desk);
    desk.control(&Command::Lock(true));
    let mut lock = App::new(desk.connect_as(Client::Lock).connection.clone());
    let screen = lock.part(Role::Lock, "", Some(0), (640, 480));
    lock.fill(&screen, (640, 480), BLUE);
    // It flies nowhere: there is nobody to see it.
    assert_eq!(scene.told(&drag), ["Cancelled", "Landed"]);
    assert_eq!(scene.shell.last(&scene.popup.role, "Closed"), Some("Closed { reason: Value(Desktop) }"));
}

#[test]
fn a_round_icon_has_a_shadow_and_one_without_corners_has_no_box_around_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    app.window((640, 480), WHITE);
    let mut scene = scene(&desk);
    let _drag = scene.lift(&desk);
    point(&desk, 400., 350.);
    rest(&desk);
    let around = || {
        let picture = desk.capture(1);
        [(400, 380), (400, 390), (425, 365), (380, 372)].map(|(x, y)| picture.at(x, y)[0])
    };
    assert_eq!(around(), [255; 4]);
    scene.icon.role.set_radius(20.);
    scene.icon.surface.commit();
    scene.shell.sync();
    desk.frame();
    let dark = around();
    assert!(dark.iter().all(|value| *value < 245), "{dark:?}");
}

#[test]
fn with_reduced_motion_what_was_let_go_fades_out_here_and_in_there() {
    let desk = Desk::start(&["640x480"]);
    reduce_motion(&desk);
    let mut scene = scene(&desk);
    let home = (CORNER.0 + 50., CORNER.1 + 50.);
    let hand = (CORNER.0 + 250., CORNER.1 + 150.);
    let place = (CORNER.0 + 150., CORNER.1 + 100.);
    // How red a point of the blue popup is, from 0 to 1.
    let red = |(x, y): (f64, f64)| {
        let [now, blue, red] = [desk.capture(1).at(x as u32, y as u32), rgba(BLUE), rgba(RED)];
        (f64::from(now[0]) - f64::from(blue[0])) / (f64::from(red[0]) - f64::from(blue[0]))
    };
    let middle = |(a, b): (f64, f64)| ((a + hand.0) / 2., (b + hand.1) / 2.);
    let half = |value: f64| (0.05..0.95).contains(&value);
    for (accepted, to) in [(0, home), (1, place)] {
        let drag = scene.lift(&desk);
        point(&desk, hand.0, hand.1);
        rest(&desk);
        assert_eq!(red(hand), 1.);
        button(&desk, false);
        drag.finish(accepted, to.0 - CORNER.0 - 20., to.1 - CORNER.1 - 20., 40., 40.);
        scene.shell.sync();
        desk.advance(ms(50));
        assert!(half(red(hand)) && red(to) == 0., "it goes where it is: {} and {}", red(hand), red(to));
        desk.advance(ms(100));
        assert!(half(red(to)) && red(hand) == 0., "and comes where it belongs: {} and {}", red(to), red(hand));
        assert_eq!(red(middle(to)), 0., "it is never on the way");
        desk.advance(ms(70));
        assert_eq!(red(to), 1., "until the picture there has it");
        rest(&desk);
        assert_eq!(red(to), 0.);
    }
}

#[test]
fn a_shell_that_dies_or_forgets_its_icon_leaves_nothing_in_the_hand() {
    let desk = Desk::start(&["640x480"]);
    let mut scene = scene(&desk);
    let drag = scene.lift(&desk);
    scene.icon.role.destroy();
    scene.icon.surface.destroy();
    scene.shell.sync();
    point(&desk, 500., 400.);
    desk.frame();
    assert!(is_red(&desk, 500., 400.), "its last picture goes on");
    drop((drag, scene));
    desk.until("the shell is gone", |report| report.surfaces.is_empty());
    rest(&desk);
    assert!(!is_red(&desk, 500., 400.));
    let mut app = app(&desk);
    app.window((640, 480), BLUE);
    desk.advance(ms(200));
    button(&desk, false);
    button(&desk, true);
    app.sync();
    assert!(app.last(&app.pointer, "Button").is_some(), "the pointer is free again");
}
