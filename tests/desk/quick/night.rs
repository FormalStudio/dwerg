//! The tile of the night light, with the shell's word for where the machine is and the compositor's for the night.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, Sender, channel},
};

use async_io::{Timer, block_on};
use zbus::{Connection, connection::Builder, interface};

use super::{
    fake::around::{GEOCLUE, SENSOR},
    *,
};

#[test]
fn the_night_light_is_turned_on_and_left_out_until_tomorrow() {
    let machine = laptop();
    machine.owns(GEOCLUE);
    machine.is_at(28.12, -15.44);
    let scene = Scene {
        settings: "appearance.style = \"dark\"\nmotion.reduced = true\nquick-settings.tiles = ['night-light', 'wi-fi']",
        machine: &["surroundings=goes"],
        ..Scene::default()
    };
    let desk = Desk::open(scene, machine);
    desk.show();
    let look = || desk.part(1, 260);
    let becomes = |what: &str, is: &dyn Fn(&Image) -> bool| {
        for _ in 0..50 {
            let now = look();
            // It can be on its way still: the place comes after the switch.
            std::thread::sleep(ms(300));
            desk.stage.settle();
            if is(&now) && look() == now {
                return now;
            }
        }
        panic!("never: {what}");
    };
    let off = look();
    desk.tile(0, false);
    desk.stage.desk.until("it is written", |_| desk.stage.settings().contains("when = \"sun\""));
    // The compositor of a stage has a file of its own.
    desk.stage.desk.control(&Command::Settings { toml: desk.stage.settings() });
    let on = becomes("it is on", &|now| *now != off);
    desk.tile(0, false);
    let skipped = becomes("it is off until tomorrow", &|now| *now != on);
    assert!(skipped != off, "it says until when");
    desk.tile(0, false);
    becomes("it is on again", &|now| *now == on);
    assert!(desk.stage.settings().contains("when = \"sun\""), "no setting says so");
}

/// With the light of the room the display is brighter, and the keys are dark.
#[test]
fn the_display_and_the_keys_follow_the_light_of_the_room() {
    let machine = laptop();
    machine.keys(0, 3);
    machine.owns(SENSOR);
    machine.room(100., 0.);
    let scene = Scene {
        outputs: &["1280x800+notch=200x32"],
        settings: "power.automatic-keyboard-light = true",
        machine: &["surroundings=goes"],
        ..Scene::default()
    };
    let desk = Desk::open(scene, machine);
    let now = || std::fs::read_to_string(desk.light.join("brightness")).unwrap().trim().parse::<u32>().unwrap_or(0);
    let becomes = |what: &str, is: &dyn Fn(u32) -> bool| {
        for _ in 0..500 {
            if is(now()) {
                return now();
            }
            std::thread::sleep(ms(20));
        }
        panic!("never {what}: it is {}", now());
    };
    let is_asked = |what: &str| while desk.machine.next() != what {};
    is_asked("ClaimLight");
    let room = becomes("as in a room", &|now| (200..300).contains(&now));
    desk.machine.room(5., 0.);
    is_asked("keys 3");
    becomes("darker", &|now| now < room - 40);
    desk.machine.room(3000., 0.);
    is_asked("keys 0");
    becomes("as bright as it gets", &|now| now == 401);
}

/// A service whose first answer waits until the test has it go on.
struct Slow {
    asked: Sender<String>,
    goes_on: Arc<AtomicBool>,
}

impl Slow {
    async fn waits(&self) {
        self.asked.send("waits".into()).unwrap();
        while !self.goes_on.load(Ordering::Relaxed) {
            Timer::after(ms(5)).await;
        }
    }
}

struct Clock(Slow);

#[interface(name = "org.freedesktop.timedate1")]
impl Clock {
    #[zbus(property)]
    async fn timezone(&self) -> &str {
        self.0.waits().await;
        "Europe/Brussels"
    }

    fn set_timezone(&self, zone: &str, _asks: bool) {
        self.0.asked.send(zone.into()).unwrap();
    }
}

struct Keyboard(Slow);

#[interface(name = "org.freedesktop.UPower.KbdBacklight")]
impl Keyboard {
    async fn get_max_brightness(&self) -> i32 {
        self.0.waits().await;
        3
    }

    fn get_brightness(&self) -> i32 {
        0
    }

    fn set_brightness(&self, to: i32) {
        self.0.asked.send(format!("keys {to}")).unwrap();
    }
}

/// Has one of them on the machine's bus. Gives what it is asked for and what has it go on.
fn slow<I: zbus::object_server::Interface>(
    machine: &Fake,
    name: &str,
    path: &str,
    service: impl FnOnce(Slow) -> I,
) -> (Connection, Receiver<String>, Arc<AtomicBool>) {
    let (asked, hears) = channel();
    let goes_on = Arc::new(AtomicBool::new(false));
    let service = service(Slow { asked, goes_on: goes_on.clone() });
    let builder = Builder::address(&*machine.address).unwrap().serve_at(path, service).unwrap().name(name).unwrap();
    (block_on(builder.build()).unwrap(), hears, goes_on)
}

#[test]
fn a_zone_that_is_still_looked_up_is_not_set_once_the_user_chooses_it() {
    let machine = laptop();
    machine.owns(GEOCLUE);
    machine.is_at(28.12, -15.44);
    let (_clock, hears, goes_on) = slow(&machine, "org.freedesktop.timedate1", "/org/freedesktop/timedate1", Clock);
    let scene = Scene { settings: "clock.automatic-zone = true", machine: &["surroundings=goes"], ..Scene::default() };
    let desk = Desk::open(scene, machine);
    assert_eq!(hears.recv_timeout(ms(20_000)).unwrap(), "waits");
    desk.stage.edit_settings("automatic-zone = true", "automatic-zone = false");
    while desk.machine.next() != "leaves GeoClue" {}
    goes_on.store(true, Ordering::Relaxed);
    std::thread::sleep(ms(1000));
    let set: Vec<_> = hears.try_iter().filter(|asked| asked != "waits").collect();
    assert!(set.is_empty(), "{set:?}");
}

#[test]
fn keys_that_are_found_after_the_first_light_are_lit_in_the_dark() {
    let machine = laptop();
    machine.owns(SENSOR);
    machine.room(5., 0.);
    machine.loses("org.freedesktop.UPower");
    let (_keyboard, hears, goes_on) =
        slow(&machine, "org.freedesktop.UPower", "/org/freedesktop/UPower/KbdBacklight", Keyboard);
    let scene = Scene {
        outputs: &["1280x800+notch=200x32"],
        settings: "power.automatic-keyboard-light = true",
        machine: &["surroundings=goes"],
        ..Scene::default()
    };
    let desk = Desk::open(scene, machine);
    assert_eq!(hears.recv_timeout(ms(20_000)).unwrap(), "waits");
    // The display says that the light was heard.
    desk.stage.desk.until("the display is darker", |_| {
        let now = std::fs::read_to_string(desk.light.join("brightness")).unwrap();
        now.trim().parse::<u32>().is_ok_and(|now| now < 200)
    });
    goes_on.store(true, Ordering::Relaxed);
    assert_eq!(hears.recv_timeout(ms(20_000)).unwrap(), "keys 3");
}
