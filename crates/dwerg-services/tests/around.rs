//! What the machine is in, against stand-ins of the test's own: its place, its time zone, the light of the room, a battery
//! that is low and colord's profiles.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{cell::RefCell, path::PathBuf, time::Duration};

use async_io::{Timer, block_on};
use dwerg_services::{
    brightness::ambient::{self, Room},
    colord::{self, Display},
    location::{self, Place},
    power::{self, LOW, Saver},
};
use futures_lite::future;
use zbus::{Connection, connection::Builder};

mod fake;
use fake::{
    Fake,
    around::{CLOCK, COLORD, GEOCLUE, SENSOR},
};

/// Runs `test` beside something that follows the bus of the machine, and ends that.
fn beside<T>(
    fake: &Fake,
    follows: impl AsyncFnOnce(&Connection) -> zbus::Result<()>,
    test: impl AsyncFnOnce() -> T,
) -> T {
    block_on(async {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let ended = async {
            let ended = follows(&bus).await;
            panic!("it has ended: {ended:?}");
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it did not come to that");
        };
        future::or(future::or(ended, late), test()).await
    })
}

async fn until(is: impl Fn() -> bool) {
    while !is() {
        Timer::after(Duration::from_millis(5)).await;
    }
}

/// Everything it was asked for in a while in which nothing is to be asked.
async fn quiet(fake: &Fake) -> Vec<String> {
    Timer::after(Duration::from_millis(200)).await;
    fake.asked()
}

#[test]
fn the_time_zone_goes_with_the_machine() {
    let fake = Fake::start();
    fake.owns(GEOCLUE);
    fake.owns(CLOCK);
    fake.zone("Europe/Brussels");
    fake.is_at(50.85, 4.35);
    let places = RefCell::new(Vec::new());
    let there = &places;
    let come = |count| until(move || there.borrow().len() >= count);
    // As the shell does with each place.
    let sets = async |place: Place| {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        location::set_zone(&bus, &location::zone_at(place).unwrap()).await.unwrap()
    };
    let follows = async |bus: &Connection| location::follow(bus, |place| places.borrow_mut().push(place)).await;
    beside(&fake, follows, async || {
        come(1).await;
        let home = places.borrow()[0];
        assert_eq!(home, Place { latitude: 50.85, longitude: 4.35 });
        assert!(!sets(home).await, "it is there already");
        fake.is_at(28.12, -15.44);
        come(2).await;
        let away = places.borrow()[1];
        assert!(sets(away).await);
        assert_eq!(fake.is_in(), "Atlantic/Canary");
        let asked = fake.asked();
        assert!(asked.contains(&"DesktopId dwerg".to_owned()), "{asked:?}");
        assert!(asked.contains(&"zone Atlantic/Canary".to_owned()), "nobody is asked for a password: {asked:?}");
    });
    assert_eq!(fake.next(), "leaves GeoClue", "it does not keep looking");
}

#[test]
fn a_machine_without_geoclue_says_so_and_one_that_loses_it_ends() {
    let fake = Fake::start();
    block_on(async {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        assert!(location::follow(&bus, |_| ()).await.is_err());
        fake.owns(GEOCLUE);
        fake.is_at(1., 2.);
        location::follow(&bus, |_| fake.loses(GEOCLUE)).await.unwrap();
    });
}

#[test]
fn a_low_battery_holds_the_power_saver() {
    let fake = Fake::start();
    let low = f64::from(LOW);
    fake.profiles("balanced", &["power-saver", "balanced"]);
    fake.battery(low + 1., 2, 60);
    let (saver, allowed) = Saver::new();
    saver.allow(true);
    beside(
        &fake,
        async |bus: &Connection| power::save_when_low(bus, allowed).await,
        async || {
            let next = async |what: &str| {
                let asked = RefCell::new(Vec::new());
                until(|| {
                    asked.borrow_mut().extend(fake.asked());
                    !asked.borrow().is_empty()
                })
                .await;
                assert_eq!(asked.into_inner(), [what]);
            };
            assert!(quiet(&fake).await.is_empty(), "it is not low");
            fake.battery(low, 2, 55);
            next("dwerg holds power-saver").await;
            fake.battery(low - 1., 2, 50);
            assert!(quiet(&fake).await.is_empty(), "once is enough");
            fake.battery(low - 1., 1, 50);
            next("lets go of 7").await;
            fake.battery(low - 1., 2, 50);
            next("dwerg holds power-saver").await;
            saver.allow(false);
            next("lets go of 7").await;
        },
    );
}

#[test]
fn a_daemon_that_comes_while_the_battery_is_low_is_asked_as_well() {
    let daemon = "org.freedesktop.UPower.PowerProfiles";
    let fake = Fake::start();
    let low = f64::from(LOW);
    fake.loses(daemon);
    fake.battery(low + 1., 2, 60);
    let (saver, allowed) = Saver::new();
    saver.allow(true);
    beside(
        &fake,
        async |bus: &Connection| power::save_when_low(bus, allowed).await,
        async || {
            fake.battery(low, 2, 55);
            assert!(quiet(&fake).await.is_empty(), "nobody is there");
            fake.owns(daemon);
            fake.battery(low - 1., 2, 50);
            let asked = RefCell::new(Vec::new());
            until(|| {
                asked.borrow_mut().extend(fake.asked());
                !asked.borrow().is_empty()
            })
            .await;
            assert_eq!(asked.into_inner(), ["dwerg holds power-saver"]);
            fake.battery(low - 2., 2, 45);
            assert!(quiet(&fake).await.is_empty(), "once is enough");
        },
    );
}

#[test]
fn the_light_of_the_room_is_heard_while_somebody_listens() {
    let fake = Fake::start();
    let rooms = RefCell::new(Vec::new());
    let follows = async |bus: &Connection| ambient::follow(bus, |room| rooms.borrow_mut().push(room)).await;
    beside(&fake, follows, async || {
        until(|| *rooms.borrow() == [None]).await;
        fake.room(120., 0.);
        fake.owns(SENSOR);
        until(|| rooms.borrow().last() == Some(&Some(Room { lux: 120., kelvin: None }))).await;
        fake.room(40., 3400.);
        until(|| rooms.borrow().last() == Some(&Some(Room { lux: 40., kelvin: Some(3400.) }))).await;
        fake.loses(SENSOR);
        until(|| rooms.borrow().last() == Some(&None)).await;
        fake.owns(SENSOR);
        until(|| rooms.borrow().last().is_some_and(Option::is_some)).await;
    });
    let asked: Vec<_> = std::iter::repeat_with(|| fake.next()).take(3).collect();
    assert_eq!(asked, ["ClaimLight", "ClaimLight", "ReleaseLight"], "the sensor is off again");
}

/// Whatever still had a part of it would keep the connection open.
#[test]
fn nothing_is_left_of_a_sensor_that_went() {
    let fake = Fake::start();
    fake.room(120., 0.);
    fake.owns(SENSOR);
    block_on(async {
        let watches = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let name = bus.unique_name().unwrap().clone();
        let rooms = RefCell::new(Vec::new());
        let follows = async {
            let ended = ambient::follow(&bus, |room| rooms.borrow_mut().push(room)).await;
            panic!("it has ended: {ended:?}");
        };
        let test = async {
            until(|| rooms.borrow().last().is_some_and(Option::is_some)).await;
            fake.loses(SENSOR);
            until(|| rooms.borrow().last() == Some(&None)).await;
        };
        future::or(follows, test).await;
        drop(bus);
        let names = zbus::fdo::DBusProxy::new(&watches).await.unwrap();
        let leaves = async {
            while names.name_has_owner(name.as_str().try_into().unwrap()).await.unwrap() {
                Timer::after(Duration::from_millis(10)).await;
            }
        };
        let late = async {
            Timer::after(Duration::from_secs(10)).await;
            panic!("the connection stays");
        };
        future::or(leaves, late).await;
    });
}

#[test]
fn the_profile_that_colord_has_for_a_display_is_told() {
    let fake = Fake::start();
    let display = |model: &str| Display {
        maker: "Dell".into(),
        model: model.into(),
        serial: "1".into(),
        connector: "DP-1".into(),
    };
    let told = RefCell::new(Vec::new());
    let displays = [display("One"), display("Two")];
    let follows = async |bus: &Connection| {
        colord::follow(bus, &displays, |index, file| told.borrow_mut().push((index, file))).await
    };
    let last = |is: (usize, Option<&str>)| {
        let is = (is.0, is.1.map(PathBuf::from));
        let told = &told;
        async move { until(|| told.borrow().last() == Some(&is)).await }
    };
    beside(&fake, follows, async || {
        assert!(quiet(&fake).await.is_empty() && told.borrow().is_empty(), "nobody starts it");
        fake.gives_profile("xrandr-Dell-Two-1", "/icc/two.icc");
        fake.owns(COLORD);
        last((1, Some("/icc/two.icc"))).await;
        assert_eq!(told.borrow().len(), 1, "the other one has none");
        assert_eq!(quiet(&fake).await, ["temp xrandr-Dell-One-1"]);
        fake.gives_profile("xrandr-Dell-One-1", "/icc/one.icc");
        last((0, Some("/icc/one.icc"))).await;
    });
}
