//! What one app gives to another with `wl_data_device`, and what becomes of it when one of the two is slow, refuses or dies.

use std::{io::Read, io::pipe, os::fd::AsFd};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::{Desk, Image};
use wayland_client::{
    Proxy,
    protocol::{
        wl_data_device::WlDataDevice,
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::WlDataOffer,
        wl_data_source::WlDataSource,
        wl_surface::WlSurface,
    },
};

use crate::{
    protocols::cursor::{WHITE, once, with_shapes},
    windows::{
        BLUE, GREEN, LEFT, RED, app,
        client::{App, Made, Window},
        ms, rgba, window_at,
    },
};

mod items;
mod rest;
mod tow;

const TEXT: &str = "text/plain;charset=utf-8";
const YELLOW: u32 = 0xfff6_d32d;
const PURPLE: u32 = 0xff91_41ac;
const ORANGE: u32 = 0xffff_7800;
/// `BTN_MIDDLE`, and `KEY_ESC`, `KEY_LEFTCTRL`, `KEY_LEFTSHIFT` and `KEY_LEFTALT`.
const MIDDLE: u32 = 0x112;
const ESCAPE: u32 = 1;
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const ALT: u32 = 56;
/// Where a drag begins, and a point of the window that it goes to.
const FROM: (f64, f64) = (100., 200.);
const TO: (f64, f64) = (400., 200.);

fn all() -> DndAction {
    DndAction::Copy | DndAction::Move | DndAction::Ask
}

/// An app with a window that takes part in drags.
pub struct Side {
    pub app: App,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    window: Window,
}

impl Side {
    pub fn new(desk: &Desk, name: &str, x: f64, color: u32) -> Self {
        let mut app = app(desk);
        let manager: WlDataDeviceManager = app.bind();
        let device = manager.get_data_device(&app.seat, &app.handle, ());
        let window = window_at(desk, &mut app, name, (x, 100.), (200, 200), color);
        app.sync();
        app.forget();
        Self { app, manager, device, window }
    }

    /// What it was told of drags since it was asked the last time, by the names of the events.
    pub fn drags(&mut self) -> Vec<String> {
        self.app.sync();
        let told = self.app.order(&[self.device.id()]).into_iter();
        // The clipboard comes with the focus of the keyboard.
        let told = told.filter(|event| *event != "Selection").map(str::to_owned).collect();
        self.app.forget();
        told
    }

    pub fn offer(&mut self) -> WlDataOffer {
        self.app.sync();
        let made = self.app.made(&self.device).pop();
        let Some(Made::Offer(offer)) = made else { panic!("nothing is offered: {made:?}") };
        offer
    }

    /// Takes what is over it, and would like to do this with it.
    pub fn takes(&mut self, preferred: DndAction) -> WlDataOffer {
        let offer = self.offer();
        offer.accept(0, Some(TEXT.into()));
        offer.set_actions(all(), preferred);
        self.app.sync();
        offer
    }

    fn refuses(&mut self) {
        let offer = self.offer();
        offer.accept(0, None);
        offer.set_actions(DndAction::empty(), DndAction::empty());
        self.app.sync();
    }

    /// Has the hand that went down last on it carry a red picture of 40 by 40, whose middle is under the hand.
    pub fn lifts(&mut self, by: &impl Proxy) -> Held {
        let source = self.manager.create_data_source(&self.app.handle, ());
        source.offer(TEXT.into());
        source.set_actions(all());
        self.app.heard.copied.push((source.id(), b"given".to_vec()));
        let icon = self.app.surface();
        self.app.sync();
        let serial = self.app.serial(by);
        self.device.start_drag(Some(&source), &self.window.surface, Some(&icon), serial);
        self.app.paint(&icon, (40, 40), RED);
        icon.offset(-20, -20);
        icon.commit();
        self.app.sync();
        Held { source, icon }
    }

    /// What the source of a drag was told since the last time, without the pipes.
    pub fn told(&mut self, held: &Held) -> Vec<String> {
        self.app.sync();
        let told = self.app.told(&held.source).into_iter().map(str::to_owned).collect();
        self.app.forget();
        told
    }
}

pub struct Held {
    source: WlDataSource,
    icon: WlSurface,
}

struct Scene {
    desk: Desk,
    from: Side,
    to: Side,
}

fn button(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Button { code, pressed });
}

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

fn point(desk: &Desk, (x, y): (f64, f64)) {
    desk.control(&Command::Pointer { x, y });
}

impl Scene {
    fn on(desk: Desk) -> Self {
        let from = Side::new(&desk, "from", 0., BLUE);
        let to = Side::new(&desk, "to", 300., GREEN);
        Self { desk, from, to }
    }

    fn new() -> Self {
        Self::on(Desk::start(&["640x480"]))
    }

    fn lift_with(&mut self, code: u32) -> Held {
        point(&self.desk, FROM);
        button(&self.desk, code, true);
        let pointer = self.from.app.pointer.clone();
        self.from.lifts(&pointer)
    }

    fn lift(&mut self) -> Held {
        self.lift_with(LEFT)
    }

    /// Lifts it, and carries it over the other window, which takes it.
    fn offer(&mut self, preferred: DndAction) -> (Held, WlDataOffer) {
        let held = self.lift();
        point(&self.desk, TO);
        let offer = self.to.takes(preferred);
        (held, offer)
    }

    fn drop(&self) {
        button(&self.desk, LEFT, false);
    }

    fn after(&self, time: u64) -> Image {
        self.desk.advance(ms(time));
        self.desk.frame();
        self.desk.capture(1)
    }

    /// Where the picture is, when it is whole and nothing shines through.
    fn picture(&self) -> Option<[f64; 4]> {
        self.after(0).bounds(rgba(RED))
    }
}

fn around((x, y): (f64, f64)) -> Option<[f64; 4]> {
    Some([x - 20., y - 20., 40., 40.])
}

pub fn has(told: &[String], what: &str) -> bool {
    told.iter().any(|event| event.contains(what))
}

#[test]
fn what_one_app_gives_another_one_takes() {
    let mut scene = Scene::new();
    let held = scene.lift();
    assert!(scene.from.app.last(&scene.from.app.pointer, "Leave").is_some(), "no surface hears of the pointer");
    assert_eq!(scene.from.drags(), ["DataOffer", "Enter"], "it can be dropped where it began");
    point(&scene.desk, (250., 200.));
    assert_eq!(scene.from.drags(), ["Leave"], "it is over the desktop");
    point(&scene.desk, TO);
    scene.to.app.sync();
    let enter = scene.to.app.last(&scene.to.device, "Enter").unwrap();
    assert!(enter.contains("x: 100.0, y: 100.0") && enter.contains("id: Some"), "{enter}");
    let offer = scene.to.takes(DndAction::Move);
    let told = scene.to.app.told(&offer).join(" ");
    assert!(told.contains(TEXT) && told.contains("SourceActions") && told.contains("Move"), "{told}");
    let told = scene.from.told(&held);
    assert!(has(&told, TEXT) && has(&told, "Move"), "{told:?}");
    point(&scene.desk, (410., 220.));
    scene.to.app.sync();
    assert!(scene.to.app.last(&scene.to.device, "Motion").unwrap().ends_with("x: 110.0, y: 120.0 }"));
    assert_eq!(scene.to.drags(), ["DataOffer", "Enter", "Motion"]);
    assert!(scene.to.app.last(&scene.to.app.pointer, "Enter").is_none());

    scene.drop();
    scene.to.app.sync();
    let of = [scene.to.device.id(), scene.to.app.pointer.id()];
    let mut order = scene.to.app.order(&of);
    order.retain(|event| *event != "Selection");
    assert_eq!(order[..3], ["Drop", "Leave", "Enter"], "and then the pointer is there");
    assert!(!order.contains(&"Button"), "a release without a press");
    assert!(scene.from.app.last(&scene.from.app.pointer, "Button").is_none());
    assert!(has(&scene.from.told(&held), "DndDropPerformed"));

    let (mut out, into) = pipe().unwrap();
    offer.receive(TEXT.into(), into.as_fd());
    drop(into);
    scene.to.app.sync();
    scene.from.app.sync();
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"given");
    assert!(!has(&scene.from.told(&held), "DndFinished"), "the source has to keep it until the target has it");
    offer.finish();
    offer.destroy();
    scene.to.app.sync();
    assert_eq!(scene.from.told(&held), ["DndFinished"]);
}

#[test]
fn a_finger_gives_as_the_pointer_does_and_the_pointer_moves_nothing_of_it() {
    let mut scene = Scene::new();
    scene.desk.touch(Touch::Down { finger: 3, x: FROM.0, y: FROM.1 });
    let touch = scene.from.app.touch.clone();
    let held = scene.from.lifts(&touch);
    scene.desk.advance(ms(500));
    scene.desk.touch(Touch::Move { finger: 3, x: TO.0, y: TO.1 });
    assert_eq!(scene.picture(), around(TO));
    point(&scene.desk, (550., 400.));
    assert_eq!(scene.picture(), around(TO));
    let offer = scene.to.takes(DndAction::Copy);
    scene.desk.touch(Touch::Up { finger: 3 });
    assert_eq!(scene.to.drags(), ["DataOffer", "Enter", "Drop", "Leave"]);
    offer.finish();
    scene.to.app.sync();
    let told = scene.from.told(&held);
    assert!(has(&told, "DndDropPerformed") && has(&told, "DndFinished") && !has(&told, "Cancelled"), "{told:?}");
}

#[test]
fn the_picture_is_under_the_hand_in_the_same_frame_whoever_answers() {
    let mut scene = Scene::new();
    let _held = scene.lift();
    scene.after(500);
    let commits = || scene.desk.report().surfaces.iter().map(|surface| surface.commits).sum::<u64>();
    let before = commits();
    for at in [(110., 210.), (250., 60.), TO, (401., 201.), (520., 420.), (420., 280.)] {
        point(&scene.desk, at);
        assert_eq!(scene.picture(), around(at), "{at:?}");
    }
    // The window below it has not said a word.
    scene.after(1000);
    assert_eq!(scene.picture(), around((420., 280.)), "it looks as it does over nothing");
    assert_eq!(commits(), before);
}

#[test]
fn the_picture_comes_in_and_goes_into_what_took_it() {
    let mut scene = Scene::new();
    let _held = scene.lift();
    point(&scene.desk, (250., 400.));
    let early = scene.after(20);
    assert!(early.at(250, 400) != rgba(RED), "it is not whole at once");
    scene.after(500);
    assert_eq!(scene.picture(), around((250., 400.)));
    point(&scene.desk, TO);
    scene.to.takes(DndAction::Copy);
    scene.drop();
    let way = scene.after(100);
    let [_, green, ..] = way.at(400, 200);
    assert!(way.at(400, 200) != rgba(RED) && way.at(400, 200) != rgba(GREEN), "it is on its way out: {green}");
    assert_eq!(way.at(384, 184), rgba(GREEN), "and smaller");
    assert_eq!(scene.after(120).at(400, 200), rgba(GREEN));
}

#[test]
fn what_is_refused_gets_smaller_and_flies_home() {
    let mut scene = Scene::new();
    let held = scene.lift();
    point(&scene.desk, TO);
    scene.after(500);
    scene.to.refuses();
    let refused = scene.after(500);
    let mixed = refused.at(400, 200);
    assert!(mixed != rgba(RED) && mixed != rgba(GREEN), "it shines through");
    assert_eq!(refused.at(382, 200), rgba(GREEN), "it is smaller");
    assert!(refused.at(384, 200) != rgba(GREEN), "around the hand");
    scene.drop();
    assert_eq!(scene.to.drags().last().unwrap(), "Leave");
    let told = scene.from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndDropPerformed"), "{told:?}");
    scene.after(300);
    let [x, ..] = scene.picture().expect("it is whole again on its way");
    assert!(x > FROM.0 - 20. && x < TO.0 - 20., "{x}");
    let steps = (0..60).take_while(|_| scene.after(20).bounds(rgba(RED)).is_some()).count();
    assert!(steps < 60, "it is still there");
    // Where it was last is where it was pressed.
    assert_eq!(scene.after(0).bounds(rgba(RED)), None);
}

#[test]
fn it_arrives_where_the_pressed_point_is_now() {
    let mut scene = Scene::new();
    let _held = scene.lift();
    point(&scene.desk, (500., 420.));
    scene.after(500);
    button(&scene.desk, LEFT, false);
    let mut last = None;
    for _ in 0..80 {
        let Some(at) = scene.after(10).bounds(rgba(RED)) else { break };
        last = Some(at);
    }
    let [x, y, ..] = last.unwrap();
    assert!((x - 80.).abs() <= 1. && (y - 180.).abs() <= 1., "{x}, {y}");
    assert_eq!(scene.after(100).bounds(rgba(RED)), None);
}

/// The one it came from went somewhere else during the drag, and the picture goes there.
#[test]
fn it_arrives_in_a_window_that_has_moved_since() {
    let mut scene = Scene::new();
    let _held = scene.lift();
    point(&scene.desk, (500., 420.));
    scene.from.window.toplevel.set_maximized();
    scene.from.app.sync();
    scene.from.app.ack(&scene.from.window.xdg);
    scene.from.app.paint(&scene.from.window.surface, (640, 480), BLUE);
    scene.from.window.surface.commit();
    scene.from.app.sync();
    assert_eq!(scene.after(500).at(620, 20), rgba(BLUE), "it fills the display");
    scene.drop();
    let mut last = None;
    for _ in 0..80 {
        let Some(at) = scene.after(10).bounds(rgba(RED)) else { break };
        last = Some(at);
    }
    let [x, y, ..] = last.unwrap();
    // The point that was pressed is 100 from the left and from the top of the window.
    assert!((x - 80.).abs() <= 1. && (y - 80.).abs() <= 1., "{x}, {y}");
}

#[test]
fn an_app_that_knows_no_drags_takes_nothing() {
    let mut scene = Scene::new();
    let mut other = app(&scene.desk);
    window_at(&scene.desk, &mut other, "other", (300., 300.), (200, 100), GREEN);
    let held = scene.lift();
    point(&scene.desk, (400., 350.));
    let refused = scene.after(500);
    assert_eq!(refused.at(382, 350), rgba(GREEN), "it is smaller at once");
    assert!(refused.at(400, 350) != rgba(GREEN) && refused.at(400, 350) != rgba(RED));
    scene.drop();
    assert!(has(&scene.from.told(&held), "Cancelled"));
}

/// Its app would be ended for what it has not read, and others can make it enter as often as they like.
#[test]
fn an_app_that_answers_nothing_is_not_told_without_an_end() {
    for answers in [false, true] {
        let mut scene = Scene::new();
        let held = scene.lift();
        for i in 0..100 {
            held.source.offer(format!("application/x-{i:0>126}"));
        }
        scene.from.told(&held);
        let mut entered = 0;
        for _ in 0..12 {
            point(&scene.desk, TO);
            entered += usize::from(has(&scene.to.drags(), "Enter"));
            if answers {
                scene.to.takes(DndAction::Copy);
            }
            point(&scene.desk, (250., 200.));
        }
        assert_eq!(entered, if answers { 12 } else { 8 }, "{answers}");
        assert!(!has(&scene.from.told(&held), "Cancelled"));
        point(&scene.desk, FROM);
        assert!(has(&scene.from.drags(), "Enter"), "the others hear of it as before");
    }
}

#[test]
fn a_key_is_another_action_at_once_and_the_pointer_says_which() {
    let shapes: [(&str, &[u32], u32); 4] =
        [("default", &[ORANGE], 0), ("copy", &[YELLOW], 0), ("dnd-ask", &[PURPLE], 0), ("no-drop", &[WHITE], 0)];
    let mut scene = Scene::on(with_shapes(&["640x480"], &shapes));
    let (held, offer) = scene.offer(DndAction::Move);
    let shows = |scene: &Scene, color: u32| {
        // The shapes are 8 by 8, and the hotspot is at 2 and 3.
        once(&scene.desk, 1, |image| image.at(402, 202) == rgba(color));
    };
    shows(&scene, ORANGE);
    let says = |scene: &mut Scene, action: &str, color: u32| {
        let told = scene.from.told(&held);
        assert!(told.last().is_some_and(|last| last.contains(action)), "{action}: {told:?}");
        scene.to.app.sync();
        assert!(scene.to.app.last(&offer, "Action").unwrap().contains(action), "{action}");
        shows(scene, color);
    };
    says(&mut scene, "Move", ORANGE);
    for (held, action, color) in [(CTRL, "Copy", YELLOW), (ALT, "Ask", PURPLE)] {
        key(&scene.desk, held, true);
        says(&mut scene, action, color);
        key(&scene.desk, held, false);
        says(&mut scene, "Move", ORANGE);
    }
    // What the target likes counts again as soon as nothing is held.
    offer.set_actions(all(), DndAction::Copy);
    scene.to.app.sync();
    says(&mut scene, "Copy", YELLOW);
    key(&scene.desk, SHIFT, true);
    says(&mut scene, "Move", ORANGE);
    // A target that can only copy does that, whatever is held.
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    scene.to.app.sync();
    says(&mut scene, "Copy", YELLOW);
    key(&scene.desk, SHIFT, false);
    offer.accept(0, None);
    offer.set_actions(DndAction::empty(), DndAction::empty());
    scene.to.app.sync();
    shows(&scene, WHITE);
    point(&scene.desk, (250., 60.));
    once(&scene.desk, 1, |image| image.at(252, 62) == rgba(ORANGE));
}

#[test]
fn the_middle_button_asks() {
    let mut scene = Scene::new();
    let held = scene.lift_with(MIDDLE);
    point(&scene.desk, TO);
    let offer = scene.to.takes(DndAction::Move);
    assert!(has(&scene.from.told(&held), "Ask"));
    button(&scene.desk, MIDDLE, false);
    // The user has said what to do, and no key changes that.
    key(&scene.desk, CTRL, true);
    offer.set_actions(DndAction::Move, DndAction::Move);
    offer.finish();
    scene.to.app.sync();
    key(&scene.desk, CTRL, false);
    let told = scene.from.told(&held);
    assert!(has(&told, "Move") && !has(&told, "Copy") && told.last().unwrap() == "DndFinished", "{told:?}");
}

#[test]
fn escape_takes_it_back() {
    let mut scene = Scene::new();
    let (held, _offer) = scene.offer(DndAction::Copy);
    scene.from.app.forget();
    key(&scene.desk, ESCAPE, true);
    key(&scene.desk, ESCAPE, false);
    assert_eq!(scene.to.drags().last().unwrap(), "Leave");
    assert!(scene.to.app.last(&scene.to.app.keyboard, "Key {").is_none(), "no app hears of the key");
    let told = scene.from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndDropPerformed"), "{told:?}");
    scene.drop();
    assert!(!has(&scene.to.drags(), "Drop"));
    scene.after(1500);
    assert_eq!(scene.picture(), None);
}

#[test]
fn a_source_that_goes_takes_nothing_with_it() {
    for over in [false, true] {
        for client in [false, true] {
            let mut scene = Scene::new();
            let held = if over { scene.offer(DndAction::Copy).0 } else { scene.lift() };
            if !over {
                point(&scene.desk, (250., 420.));
            }
            scene.after(500);
            let Scene { desk, mut from, mut to } = scene;
            if client {
                drop(from);
            } else {
                held.source.destroy();
                from.app.sync();
            }
            desk.settle();
            let (x, y) = if over { (400, 200) } else { (250, 420) };
            desk.advance(ms(75));
            desk.frame();
            let half = desk.capture(1).at(x, y);
            desk.advance(ms(80));
            desk.frame();
            let gone = desk.capture(1).at(x, y);
            assert!(half != rgba(RED) && half != gone, "{over}, {client}: it goes in 150 ms, not at once: {half:?}");
            assert_eq!(desk.capture(1).bounds(rgba(RED)), None);
            let drags = to.drags();
            assert_eq!(drags.last().map(String::as_str), over.then_some("Leave"), "{client}: {drags:?}");
            button(&desk, LEFT, false);
            assert!(!has(&to.drags(), "Drop"));
        }
    }
}

#[test]
fn a_target_that_goes_gets_nothing_and_the_source_loses_nothing() {
    // Before the drop there is only nothing under the hand any more.
    let mut scene = Scene::new();
    let (held, _offer) = scene.offer(DndAction::Move);
    drop(scene.to);
    scene.desk.settle();
    assert!(!has(&scene.from.told(&held), "Cancelled"));
    button(&scene.desk, LEFT, false);
    let told = scene.from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndDropPerformed"), "{told:?}");

    // After it, what was on its way into the window turns round.
    let mut scene = Scene::new();
    let (held, _offer) = scene.offer(DndAction::Move);
    scene.after(500);
    scene.drop();
    scene.after(60);
    drop(scene.to);
    scene.desk.settle();
    let told = scene.from.told(&held);
    assert!(has(&told, "DndDropPerformed") && told.last().unwrap() == "Cancelled", "{told:?}");
    scene.desk.advance(ms(300));
    scene.desk.frame();
    let [x, _, width, _] = scene.desk.capture(1).bounds(rgba(RED)).expect("it is whole again");
    assert!(x < TO.0 - 20. && width > 38., "{x}, {width}");
    scene.desk.advance(ms(1500));
    scene.desk.frame();
    assert_eq!(scene.desk.capture(1).bounds(rgba(RED)), None);
}

#[test]
fn a_target_that_hangs_after_the_drop_is_given_up_and_one_that_is_slow_is_not() {
    let mut scene = Scene::new();
    let (held, offer) = scene.offer(DndAction::Move);
    scene.drop();
    scene.after(9900);
    let told = scene.from.told(&held);
    assert!(has(&told, "DndDropPerformed") && !has(&told, "Cancelled"), "{told:?}");
    scene.after(200);
    assert_eq!(scene.from.told(&held), ["Cancelled"]);
    // It wakes up after all, and is too late.
    offer.finish();
    scene.to.app.sync();
    assert_eq!(scene.from.told(&held), [""; 0]);

    let mut scene = Scene::new();
    let (held, offer) = scene.offer(DndAction::Move);
    scene.drop();
    // It answers that it lives, and reads for a minute.
    scene.to.app.sync();
    scene.after(60_000);
    assert!(!has(&scene.from.told(&held), "Cancelled"));
    offer.finish();
    scene.to.app.sync();
    assert_eq!(scene.from.told(&held), ["DndFinished"]);
}

#[test]
fn only_who_was_pressed_can_begin_and_only_one_thing_is_carried() {
    let mut scene = Scene::new();
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    let pointer = scene.from.app.pointer.clone();
    scene.from.app.sync();
    let serial = scene.from.app.serial(&pointer);
    // Another app that has seen the number.
    let stolen = scene.to.manager.create_data_source(&scene.to.app.handle, ());
    stolen.offer(TEXT.into());
    scene.to.device.start_drag(Some(&stolen), &scene.to.window.surface, None, serial);
    scene.to.app.sync();
    assert_eq!(scene.to.app.last(&stolen, "Cancelled"), Some("Cancelled"));
    button(&scene.desk, LEFT, false);
    let late = scene.from.lifts(&pointer);
    assert_eq!(scene.from.told(&late), ["Cancelled"], "the button is up");

    let held = scene.lift();
    scene.after(500);
    scene.desk.touch(Touch::Down { finger: 0, x: 50., y: 150. });
    let touch = scene.from.app.touch.clone();
    let second = scene.from.lifts(&touch);
    let told = scene.from.told(&second);
    assert!(has(&told, "Cancelled"), "{told:?}");
    assert_eq!(scene.picture(), around(FROM), "the first one is held as before");
    scene.desk.touch(Touch::Up { finger: 0 });
    point(&scene.desk, TO);
    scene.to.takes(DndAction::Copy);
    scene.drop();
    assert!(has(&scene.from.told(&held), "DndDropPerformed"));
}

#[test]
fn the_picture_is_the_apps_to_change_until_it_lets_go_of_it() {
    let mut scene = Scene::new();
    let held = scene.lift();
    point(&scene.desk, (300., 400.));
    scene.after(500);
    // It grows to the left and up, and stays under the hand.
    scene.from.app.paint(&held.icon, (60, 60), RED);
    held.icon.offset(-20, -20);
    held.icon.commit();
    scene.from.app.sync();
    assert_eq!(scene.picture(), Some([260., 360., 60., 60.]));
    held.icon.destroy();
    scene.from.app.sync();
    point(&scene.desk, (310., 400.));
    assert_eq!(scene.picture(), Some([270., 360., 60., 60.]), "the last one goes on");
    scene.drop();
    scene.after(1500);
    assert_eq!(scene.picture(), None);
}

#[test]
fn a_drag_without_a_picture_is_one_too() {
    let mut scene = Scene::new();
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    scene.from.app.sync();
    let serial = scene.from.app.serial(&scene.from.app.pointer);
    let source = scene.from.manager.create_data_source(&scene.from.app.handle, ());
    source.offer(TEXT.into());
    source.set_actions(DndAction::Copy);
    scene.from.device.start_drag(Some(&source), &scene.from.window.surface, None, serial);
    scene.from.app.sync();
    point(&scene.desk, TO);
    scene.to.takes(DndAction::Copy);
    scene.drop();
    assert_eq!(scene.to.drags().last().unwrap(), "Leave");
    scene.from.app.sync();
    assert!(scene.from.app.last(&source, "DndDropPerformed").is_some());
}

#[test]
fn a_drag_without_a_source_is_the_apps_own_affair() {
    let shapes: [(&str, &[u32], u32); 2] = [("default", &[ORANGE], 0), ("no-drop", &[WHITE], 0)];
    let mut scene = Scene::on(with_shapes(&["640x480"], &shapes));
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    scene.from.app.sync();
    let serial = scene.from.app.serial(&scene.from.app.pointer);
    scene.from.device.start_drag(None, &scene.from.window.surface, None, serial);
    scene.from.app.sync();
    let enter = scene.from.app.last(&scene.from.device, "Enter").unwrap();
    assert!(enter.contains("id: None"), "{enter}");
    point(&scene.desk, TO);
    assert_eq!(scene.to.drags(), [""; 0], "nobody else hears of it");
    once(&scene.desk, 1, |image| image.at(402, 202) == rgba(WHITE));
    point(&scene.desk, (110., 200.));
    once(&scene.desk, 1, |image| image.at(112, 202) == rgba(ORANGE));
    scene.drop();
    assert_eq!(scene.from.drags(), ["Enter", "Leave", "Enter", "Drop", "Leave"]);
}

#[test]
fn a_window_that_is_dragged_out_of_stays_behind_the_one_it_goes_to() {
    let desk = Desk::start(&["640x480"]);
    let mut from = Side::new(&desk, "from", 0., BLUE);
    let _to = Side::new(&desk, "to", 120., GREEN);
    point(&desk, FROM);
    button(&desk, LEFT, true);
    let pointer = from.app.pointer.clone();
    from.lifts(&pointer);
    point(&desk, (50., 200.));
    desk.advance(ms(1000));
    desk.frame();
    assert_eq!(desk.capture(1).at(150, 150), rgba(GREEN));
    button(&desk, LEFT, false);
    desk.advance(ms(1000));
    desk.frame();
    assert_eq!(desk.capture(1).at(150, 150), rgba(GREEN), "nor does it come in front at the end");
}

#[test]
fn both_displays_show_their_half() {
    let desk = Desk::start(&["640x480", "1280x960*2"]);
    let mut from = Side::new(&desk, "from", 0., BLUE);
    point(&desk, FROM);
    button(&desk, LEFT, true);
    let pointer = from.app.pointer.clone();
    from.lifts(&pointer);
    let halves = || {
        desk.advance(ms(500));
        desk.frame();
        [1, 2].map(|output| desk.capture(output).bounds(rgba(RED)))
    };
    for (x, left, right) in [(5., 25., 15.), (-5., 15., 25.)] {
        point(&desk, (640. + x, 300.));
        let [first, second] = halves();
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(first, [640. + x - 20., 280., 40. - left, 40.], "{x}");
        assert_eq!(second.map(|side| side / 2.), [0., 280., 40. - right, 40.], "{x}");
    }
    point(&desk, (640. + 100., 300.));
    let [first, second] = halves();
    assert_eq!(first, None);
    assert_eq!(second.map(|all| all.map(|side| side / 2.)), Some([80., 280., 40., 40.]));
}

#[test]
fn a_display_that_goes_takes_the_picture_off_nobodys_hand() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut from = Side::new(&desk, "from", 0., BLUE);
    point(&desk, FROM);
    button(&desk, LEFT, true);
    let pointer = from.app.pointer.clone();
    let held = from.lifts(&pointer);
    point(&desk, (900., 300.));
    desk.advance(ms(500));
    desk.frame();
    assert!(desk.capture(2).bounds(rgba(RED)).is_some());
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(5000));
    point(&desk, (300., 300.));
    desk.frame();
    assert_eq!(desk.capture(1).bounds(rgba(RED)), around((300., 300.)));
    assert!(!has(&from.told(&held), "Cancelled"));
}

/// One that comes during a drag waits until the hand is empty, and what flies home is seen on it.
#[test]
fn a_display_that_is_back_shows_what_flies_home() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut from = Side::new(&desk, "from", 0., BLUE);
    point(&desk, FROM);
    button(&desk, LEFT, true);
    let pointer = from.app.pointer.clone();
    let _held = from.lifts(&pointer);
    let seen = |output, time| {
        desk.advance(ms(time));
        desk.frame();
        desk.capture(output).bounds(rgba(RED))
    };
    point(&desk, (640., 300.));
    assert_eq!(seen(2, 500), Some([0., 280., 20., 40.]));
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(5000));
    point(&desk, (639., 300.));
    assert_eq!(seen(1, 500), Some([619., 280., 21., 40.]));
    desk.control(&Command::Return { output: 2 });
    assert_eq!(seen(2, 500), None);
    button(&desk, LEFT, false);
    let [x, .., height] = seen(2, 8).unwrap();
    assert!(x == 0. && height > 38., "{x}, {height}");
}
