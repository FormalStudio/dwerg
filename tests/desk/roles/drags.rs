//! What the shell has the pointer carry.

use dwerg_protocol::client::dwerg_drag_v1::DwergDragV1;
use dwerg_test::{Desk, Role};

use super::{button, key, point, rest};
use crate::windows::{
    app,
    client::{App, Part},
    ms, rgba, shell,
};

const RED: u32 = 0xffe0_1b24;
const BLUE: u32 = 0xff35_84e4;
/// The upper left corner of an open popup of 300 by 200 on an output of 640 by 480 without a panel.
const CORNER: (f64, f64) = (170., 8.);
/// `KEY_ESC`.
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
        self.shell.sync();
        let serial = self.shell.serial(&self.shell.pointer);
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
    assert!(arrived(), "it waits for the picture that has it");
    scene.popup.surface.commit();
    scene.shell.sync();
    desk.frame();
    assert!(!is_red(&desk, x, y));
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
        desk.advance(ms(1000));
        assert!(!is_red(&desk, home.0, home.1), "end {i}: it is gone, and the original is there");
        scene.shell.sync();
        scene.shell.forget();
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
    assert_eq!(scene.told(&drag), ["Cancelled"]);
    desk.frame();
    assert!(!is_red(&desk, CORNER.0 + 60., CORNER.1 + 60.));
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
    button(&desk, false);
    button(&desk, true);
    app.sync();
    assert!(app.last(&app.pointer, "Button").is_some(), "the pointer is free again");
}
