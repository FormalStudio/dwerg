//! A hand that rests with what an app gave it, and the way to a window that is not seen: a covered one comes to the front,
//! and through the overview every other one can be reached.

use dwerg_comp::control::Pen;

use super::*;

const SUPER: u32 = 125;
/// A point of the window it goes to that the one over that leaves free, and one that both have.
const SEEN: (f64, f64) = (320., 200.);
const BOTH: (u32, u32) = (450, 120);
/// No window is there, on the desktop and in the overview.
const NOWHERE: (f64, f64) = (250., 420.);

pub fn settings(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

/// The window it goes to has another one over most of it.
fn covered() -> (Scene, Side) {
    let scene = Scene::new();
    let over = Side::new(&scene.desk, "over", 350., ORANGE);
    (scene, over)
}

/// The window in use.
pub fn used(desk: &Desk) -> String {
    desk.report().windows.last().unwrap().1.clone()
}

impl Scene {
    fn front(&self, after: u64) -> [u8; 4] {
        self.after(after).at(BOTH.0, BOTH.1)
    }

    /// Where the preview of the window is that it goes to, in logical pixels.
    fn preview(&self, scale: f64) -> [f64; 4] {
        self.after(1000).bounds(rgba(GREEN)).unwrap().map(|side| side / scale)
    }

    /// Whether that is a preview, which is a twentieth smaller at least. The border is not green.
    fn has_overview(&self, scale: f64) -> bool {
        self.preview(scale)[2] < 194.
    }
}

#[test]
fn a_covered_window_comes_to_the_front_after_a_rest_and_goes_back() {
    for escapes in [false, true] {
        let (mut scene, _over) = covered();
        let held = scene.lift();
        point(&scene.desk, SEEN);
        assert_eq!(scene.front(480), rgba(ORANGE));
        assert_eq!(scene.front(40), rgba(GREEN));
        assert_eq!(used(&scene.desk), "from", "it has not got the focus");
        point(&scene.desk, (250., 420.));
        assert_eq!(scene.front(1000), rgba(GREEN), "until the drag is over");
        if escapes {
            key(&scene.desk, ESCAPE, true);
            key(&scene.desk, ESCAPE, false);
        } else {
            scene.drop();
        }
        assert_eq!(scene.front(0), rgba(ORANGE), "{escapes}");
        assert!(has(&scene.from.told(&held), "Cancelled"));
        assert_eq!(used(&scene.desk), "from");
    }
}

#[test]
fn one_that_the_user_goes_to_meanwhile_stays_in_front() {
    let (mut scene, _over) = covered();
    scene.lift();
    point(&scene.desk, SEEN);
    assert_eq!(scene.front(600), rgba(GREEN));
    scene.desk.touch(Touch::Down { finger: 1, x: TO.0, y: TO.1 });
    scene.desk.touch(Touch::Up { finger: 1 });
    assert_eq!(used(&scene.desk), "to");
    // The press is over, and does not bring it up once more.
    assert_eq!(scene.front(300), rgba(GREEN));
    scene.drop();
    assert_eq!(scene.front(1000), rgba(GREEN));
}

#[test]
fn a_source_that_goes_puts_it_back_too() {
    let (mut scene, _over) = covered();
    let held = scene.lift();
    point(&scene.desk, SEEN);
    assert_eq!(scene.front(600), rgba(GREEN));
    held.source.destroy();
    scene.from.app.sync();
    assert_eq!(scene.front(0), rgba(ORANGE));
}

#[test]
fn the_window_that_something_is_dropped_on_is_in_front_and_in_use() {
    for rests in [false, true] {
        let (mut scene, _over) = covered();
        scene.lift();
        point(&scene.desk, SEEN);
        scene.to.takes(DndAction::Copy);
        if rests {
            scene.after(600);
        }
        scene.drop();
        assert_eq!(scene.front(1000), rgba(GREEN), "{rests}");
        assert_eq!(used(&scene.desk), "to", "{rests}");
        scene.to.app.sync();
        assert!(scene.to.app.last(&scene.to.app.keyboard, "Enter").is_some());
    }
}

#[test]
fn a_rest_is_within_8_px_and_as_long_as_the_settings_say() {
    let (mut scene, _over) = covered();
    scene.lift();
    point(&scene.desk, (310., 200.));
    scene.after(300);
    point(&scene.desk, (317., 200.));
    assert_eq!(scene.front(250), rgba(GREEN), "it is where it was, as good as");
    scene.drop();
    scene.after(1000);

    scene.lift();
    point(&scene.desk, (310., 200.));
    scene.after(300);
    point(&scene.desk, (325., 200.));
    assert_eq!(scene.front(300), rgba(ORANGE), "it has moved");
    assert_eq!(scene.front(250), rgba(GREEN));
    scene.drop();
    scene.after(1000);

    settings(&scene.desk, "drag.raise-delay = \"off\"");
    scene.lift();
    point(&scene.desk, SEEN);
    assert_eq!(scene.front(3000), rgba(ORANGE));
    scene.drop();
    scene.after(1000);

    settings(&scene.desk, "drag.raise-delay = 300");
    scene.lift();
    point(&scene.desk, SEEN);
    assert_eq!(scene.front(320), rgba(GREEN));
}

/// A press that lasts brings it to the front, before anybody can know that it is the start of a drag.
#[test]
fn the_window_it_comes_from_goes_back_behind_what_covered_it() {
    let desk = Desk::start(&["640x480"]);
    let mut from = Side::new(&desk, "from", 0., BLUE);
    let _over = Side::new(&desk, "over", 150., ORANGE);
    let front = |time| {
        desk.advance(ms(time));
        desk.frame();
        desk.capture(1).at(175, 120)
    };
    point(&desk, FROM);
    button(&desk, LEFT, true);
    assert_eq!(front(250), rgba(BLUE));
    let pointer = from.app.pointer.clone();
    from.lifts(&pointer);
    assert_eq!(front(0), rgba(ORANGE));
    assert_eq!(front(2000), rgba(ORANGE), "nor does it come back under the hand that rests on it");
    key(&desk, ESCAPE, true);
    key(&desk, ESCAPE, false);
    assert_eq!(front(1000), rgba(ORANGE));
}

/// The preview of the window it comes from is a way back to it, and no reason to have it in front.
#[test]
fn the_preview_of_the_window_it_comes_from_only_closes_the_overview() {
    let mut scene = Scene::new();
    let _over = Side::new(&scene.desk, "over", 150., ORANGE);
    scene.lift();
    point(&scene.desk, NOWHERE);
    let desktop = scene.after(1000).bounds(rgba(GREEN));
    scene.desk.control(&Command::Overview { view: 1 });
    let overview = scene.after(1000);
    assert_ne!(overview.bounds(rgba(GREEN)), desktop);
    let [x, y, _, height] = overview.bounds(rgba(BLUE)).unwrap();
    point(&scene.desk, (x + 20., y + height / 2.));
    let both = |image: Image| image.at(175, 120);
    let image = scene.after(2000);
    assert_eq!(image.bounds(rgba(GREEN)), desktop, "the overview is closed");
    assert_eq!(both(image), rgba(ORANGE));
    key(&scene.desk, ESCAPE, true);
    key(&scene.desk, ESCAPE, false);
    assert_eq!(both(scene.after(1000)), rgba(ORANGE));
}

/// The pointer has something of one window, and a finger lies on another one.
#[test]
fn a_drag_keeps_no_window_down_that_another_hand_presses() {
    let (mut scene, _over) = covered();
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    scene.desk.touch(Touch::Down { finger: 1, x: SEEN.0, y: SEEN.1 });
    let pointer = scene.from.app.pointer.clone();
    scene.from.lifts(&pointer);
    assert_eq!(scene.front(100), rgba(ORANGE));
    assert_eq!(scene.front(150), rgba(GREEN));
}

#[test]
fn a_drop_through_a_preview_arrives_at_the_same_point_of_the_window() {
    for (output, scale) in [("1280x800", 1.), ("1280x800*2", 2.), ("1280x800*1.5", 1.5)] {
        let mut scene = Scene::on(Desk::start(&[output]));
        let held = scene.lift();
        key(&scene.desk, SUPER, true);
        key(&scene.desk, SUPER, false);
        assert!(scene.has_overview(scale), "{output}");
        let [x, y, width, height] = scene.preview(scale);
        scene.to.drags();
        point(&scene.desk, (x + width / 4., y + height * 3. / 4.));
        scene.to.app.sync();
        let enter = scene.to.app.last(&scene.to.device, "Enter").unwrap().to_owned();
        let number = |name: &str| -> f64 {
            enter.split_once(&format!(" {name}: ")).unwrap().1.split([',', ' ']).next().unwrap().parse().unwrap()
        };
        let (x, y) = (number("x"), number("y"));
        assert!((x - 50.).abs() < 2. && (y - 150.).abs() < 2., "{output}: {enter}");
        scene.to.takes(DndAction::Copy);
        scene.drop();
        assert!(has(&scene.to.drags(), "Drop"), "{output}");
        assert!(has(&scene.from.told(&held), "DndDropPerformed"));
        assert!(!scene.has_overview(scale), "{output}: it is closed");
        assert_eq!(used(&scene.desk), "to", "{output}");
    }
}

/// The app hears of it as of a pointer.
#[test]
fn a_pen_goes_through_the_overview_with_what_it_holds() {
    let mut scene = Scene::new();
    scene.desk.control(&Command::Pen(Pen::Near { x: FROM.0, y: FROM.1 }));
    scene.desk.control(&Command::Pen(Pen::Tip { down: true }));
    let pointer = scene.from.app.pointer.clone();
    let held = scene.from.lifts(&pointer);
    key(&scene.desk, SUPER, true);
    key(&scene.desk, SUPER, false);
    assert!(scene.has_overview(1.));
    let [x, y, width, height] = scene.preview(1.);
    scene.desk.control(&Command::Pen(Pen::Move { x: x + width / 2., y: y + height / 2., pressure: 0.5 }));
    scene.to.takes(DndAction::Copy);
    scene.desk.control(&Command::Pen(Pen::Tip { down: false }));
    assert!(has(&scene.from.told(&held), "DndDropPerformed"));
}

#[test]
fn a_rest_on_a_preview_opens_its_window() {
    let (mut scene, _over) = covered();
    let held = scene.lift();
    // It would go back through the preview of its own window.
    point(&scene.desk, NOWHERE);
    scene.desk.control(&Command::Overview { view: 1 });
    let [x, y, width, height] = scene.preview(1.);
    point(&scene.desk, (x + width / 2., y + height / 2.));
    assert!(!scene.has_overview(1.), "it is closed after half a second");
    assert_eq!(scene.front(0), rgba(GREEN), "and it is in front");
    assert_eq!(used(&scene.desk), "from");
    point(&scene.desk, TO);
    scene.to.takes(DndAction::Copy);
    assert!(has(&scene.from.told(&held), TEXT), "it goes on being carried");
    point(&scene.desk, (250., 420.));
    scene.drop();
    assert_eq!(scene.front(1000), rgba(ORANGE), "nothing was dropped on it");

    settings(&scene.desk, "drag.spring-delay = \"off\"");
    scene.lift();
    scene.desk.control(&Command::Overview { view: 1 });
    let [x, y, width, height] = scene.preview(1.);
    point(&scene.desk, (x + width / 2., y + height / 2.));
    assert!(scene.has_overview(1.));
}

#[test]
fn a_rest_on_the_workspace_beside_goes_there() {
    let mut scene = Scene::on(Desk::start(&["1280x800"]));
    scene.lift();
    scene.desk.control(&Command::Overview { view: 1 });
    scene.preview(1.);
    point(&scene.desk, (1277., 400.));
    scene.after(450);
    scene.desk.control(&Command::Overview { view: 1 });
    scene.after(1000);
    scene.desk.control(&Command::Overview { view: 0 });
    let there = scene.after(1000);
    assert_eq!((there.bounds(rgba(GREEN)), there.bounds(rgba(BLUE))), (None, None), "it is an empty one");
    point(&scene.desk, (640., 400.));
    assert!(scene.picture().is_some(), "what is carried came along");
}

#[test]
fn the_hot_corner_opens_the_overview_during_a_drag() {
    let mut scene = Scene::on(Desk::start(&["1280x800"]));
    scene.lift();
    assert!(!scene.has_overview(1.));
    point(&scene.desk, (0., 0.));
    for _ in 0..11 {
        scene.desk.control(&Command::PointerBy { x: -10., y: -2. });
        scene.desk.advance(ms(8));
    }
    assert!(scene.has_overview(1.));
}

/// Super is alone also with something in the hand, but not with a second button.
#[test]
fn super_with_another_button_down_is_no_tap_during_a_drag() {
    let mut scene = Scene::on(Desk::start(&["1280x800"]));
    scene.lift();
    button(&scene.desk, 0x111, true);
    key(&scene.desk, SUPER, true);
    key(&scene.desk, SUPER, false);
    assert!(!scene.has_overview(1.));
    button(&scene.desk, 0x111, false);
    key(&scene.desk, SUPER, true);
    key(&scene.desk, SUPER, false);
    assert!(scene.has_overview(1.));
}

#[test]
fn the_lock_takes_it_out_of_the_hand() {
    let (mut scene, _over) = covered();
    let held = scene.lift();
    point(&scene.desk, SEEN);
    scene.to.takes(DndAction::Copy);
    assert_eq!(scene.front(600), rgba(GREEN));
    scene.to.drags();
    scene.desk.control(&Command::Lock(true));
    assert_eq!(scene.after(0).bounds(rgba(RED)), None, "nothing of it is over the lock");
    assert_eq!(scene.to.drags(), ["Leave"]);
    let told = scene.from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndDropPerformed"), "{told:?}");
    scene.drop();
    scene.desk.control(&Command::Lock(false));
    assert_eq!(scene.front(1000), rgba(ORANGE));
    assert!(!has(&scene.to.drags(), "Drop"));
}
