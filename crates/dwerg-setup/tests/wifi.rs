//! Joining a wireless network, with a NetworkManager of the test's own and no session.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

#[path = "../../dwerg-services/tests/fake/mod.rs"]
mod fake;

use std::time::Duration;

use async_io::{Timer, block_on};
use dwerg_setup::wifi::{Asks, InReach, JoinError, Security, Step, Wifi, WifiNetwork, asks, can_be_password};
use fake::{Fake, Joins, NO_ADDRESS, NO_SECRETS};
use futures_lite::{
    StreamExt,
    future::{or, zip},
};
use zbus::connection::Builder;

const PASSWORD: u32 = 0x100;
const ENTERPRISE: u32 = 0x200;

async fn now(wifi: &Wifi, what: &str, is: impl Fn(&InReach) -> bool) -> InReach {
    let late = async {
        Timer::after(Duration::from_secs(20)).await;
        panic!("{what} does not come");
    };
    let comes = async {
        let mut changes = std::pin::pin!(wifi.changes());
        loop {
            if let Some(now) = changes.next().await.unwrap()
                && is(&now)
            {
                return now;
            }
        }
    };
    or(comes, late).await
}

#[test]
fn a_network_is_joined_or_it_is_said_why_not() {
    let machine = Fake::start();
    machine.wifi();
    machine.network("Home", 80, PASSWORD, false);
    machine.network("Cafe", 60, 0, false);
    machine.network("Office", 40, ENTERPRISE, false);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, Some("me".into())).await.unwrap();
        let there = now(&wifi, "the networks", |now| now.networks.len() == 3).await;
        assert!(there.has_device && there.is_on);
        let [home, cafe, office] = &there.networks[..] else { panic!("{there:?}") };
        assert_eq!([home, cafe, office].map(|network| &*network.ssid), ["Home", "Cafe", "Office"]);
        assert_eq!([home, cafe, office].map(asks), [Asks::Password, Asks::Nothing, Asks::Identity]);
        assert_eq!(home.security, Security::Wpa2Psk);

        let mut steps = Vec::new();
        assert_eq!(wifi.join(home, None, |_| ()).await, Err(JoinError::NeedsPassword));
        assert_eq!(wifi.join(office, Some("secret"), |_| ()).await, Err(JoinError::NeedsIdentity));
        assert!(machine.asked().is_empty(), "NetworkManager is not asked for what cannot work");

        machine.joins(Joins::Fails(NO_SECRETS));
        let joined = wifi.join(home, Some("wrong password"), |step| steps.push(step)).await;
        assert_eq!((joined, &*steps), (Err(JoinError::WrongPassword), &[Step::Authenticating][..]));
        assert!(!now(&wifi, "the end of it", |now| now.networks.len() == 3).await.networks[0].known);
        machine.joins(Joins::Fails(NO_ADDRESS));
        assert_eq!(wifi.join(cafe, None, |_| ()).await, Err(JoinError::NoAddress));

        machine.asked();
        machine.joins(Joins::Works);
        wifi.join(home, Some("right password"), |step| steps.push(step)).await.unwrap();
        assert_eq!(machine.asked(), ["join Home right password"]);
        assert_eq!(steps, [Step::Authenticating, Step::Authenticating]);
        let there = now(&wifi, "the network in use", |now| now.networks[0].connected()).await;
        assert_eq!((&*there.networks[0].ssid, asks(&there.networks[0])), ("Home", Asks::Nothing));
        wifi.scan().await.unwrap();
        assert_eq!(machine.next(), "scan");
    });
}

#[test]
fn a_join_that_nobody_waits_for_is_given_up() {
    let machine = Fake::start();
    machine.wifi();
    machine.network("Home", 80, PASSWORD, false);
    machine.joins(Joins::Hangs);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let home = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        let waits = async {
            Timer::after(Duration::from_millis(300)).await;
            Err(JoinError::Timeout)
        };
        assert_eq!(or(wifi.join(&home, Some("a password"), |_| ()), waits).await, Err(JoinError::Timeout));
        assert!(now(&wifi, "the attempt", |now| now.networks[0].known).await.networks[0].known);
        wifi.stop().await.unwrap();
        assert!(!now(&wifi, "the end of it", |now| !now.networks[0].known).await.networks[0].connected());
    });
}

/// Begins a join, and drops it as soon as NetworkManager was asked, which can be before it has answered.
async fn dropped(wifi: &Wifi, machine: &Fake, network: &WifiNetwork) {
    let begun = async {
        while !machine.asked().iter().any(|it| it.starts_with("join")) {
            Timer::after(Duration::from_millis(1)).await;
        }
        Err(JoinError::Timeout)
    };
    assert_eq!(or(wifi.join(network, Some("a password"), |_| ()), begun).await, Err(JoinError::Timeout));
}

#[test]
fn to_give_up_takes_back_only_what_the_join_has_made() {
    let machine = Fake::start();
    machine.wifi();
    machine.network("Home", 80, PASSWORD, false);
    machine.joins(Joins::Hangs);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let home = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        dropped(&wifi, &machine, &home).await;
        machine.saves("Home");
        // NetworkManager was asked, and has it in a moment.
        while machine.saved().len() < 2 {
            Timer::after(Duration::from_millis(1)).await;
        }
        wifi.stop().await.unwrap();
        let left = machine.saved();
        assert_eq!(left.len(), 1);
        assert!(!left[0]["802-11-wireless-security"].contains_key("psk"), "the one that somebody else has saved");

        // It was saved after the list was made that this is from.
        assert!(!home.known);
        dropped(&wifi, &machine, &home).await;
        wifi.stop().await.unwrap();
        assert_eq!(machine.saved(), left);
        // Nothing is left to take back.
        wifi.stop().await.unwrap();
        assert!(machine.asked().is_empty() && machine.saved() == left);
    });
}

#[test]
fn a_join_that_is_still_waited_for_ends_when_somebody_stops_it() {
    let machine = Fake::start();
    machine.wifi();
    machine.network("Home", 80, PASSWORD, false);
    machine.joins(Joins::Hangs);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let home = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        let stops = async {
            while !machine.asked().iter().any(|it| it.starts_with("join")) {
                Timer::after(Duration::from_millis(1)).await;
            }
            wifi.stop().await.unwrap();
            // As NetworkManager's device says once it has nothing to do.
            machine.is_left();
        };
        let ended = zip(wifi.join(&home, Some("a password"), |_| ()), stops).await.0;
        assert_eq!((ended, machine.saved().len()), (Err(JoinError::Other), 0));
    });
}

#[test]
fn a_network_that_hides_is_joined_by_its_name() {
    let machine = Fake::start();
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let join = async |name, security, password| wifi.join_hidden(name, security, password, |_| ()).await;
        assert_eq!(join("Attic", Security::Wpa2Psk, Some("a password")).await, Err(JoinError::NoDevice));
        machine.wifi();
        assert_eq!(join("Attic", Security::Wpa2Psk, None).await, Err(JoinError::NeedsPassword));
        assert_eq!(join("Attic", Security::Wpa2Eap, None).await, Err(JoinError::NeedsIdentity));
        machine.joins(Joins::Fails(NO_SECRETS));
        assert_eq!(join("Attic", Security::Wpa2Psk, Some("wrong password")).await, Err(JoinError::WrongPassword));
        assert!(machine.saved().is_empty());

        machine.joins(Joins::Works);
        machine.asked();
        let hides = |at: usize| bool::try_from(&machine.saved()[at]["802-11-wireless"]["hidden"]).unwrap();
        join("Attic", Security::Wpa2Psk, Some("a password")).await.unwrap();
        assert_eq!(machine.asked(), ["join Attic a password"]);
        assert!(hides(0));
        // One that is saved, by somebody who did not know that it hides.
        let cellar = machine.saves_with("Cellar", "its password");
        join("Cellar", Security::Wpa2Psk, None).await.unwrap();
        assert_eq!(machine.asked(), ["join Cellar its password"]);
        assert_eq!(kept(&machine, &cellar), ("its password".into(), Some(true)));
        // It is as any other then.
        join("Cellar", Security::Wpa2Psk, None).await.unwrap();
        assert_eq!((machine.asked(), machine.saved().len()), (vec!["join Cellar".into()], 2));
    });
}

/// The password that is saved at this path, and whether the network hides, where that is said.
fn kept(machine: &Fake, at: &str) -> (String, Option<bool>) {
    let all = machine.profile(at).unwrap();
    let password = <&str>::try_from(&all["802-11-wireless-security"]["psk"]).unwrap().to_owned();
    (password, all["802-11-wireless"].get("hidden").map(|hidden| bool::try_from(hidden).unwrap()))
}

#[test]
fn what_is_saved_stays_until_something_else_has_worked() {
    let machine = Fake::start();
    machine.wifi();
    let home = machine.saves_with("Home", "password A");
    let before = ("password A".to_owned(), None);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let join = || wifi.join_hidden("Home", Security::Wpa2Psk, Some("password B"), |_| ());

        machine.joins(Joins::Hangs);
        let begun = async {
            while !machine.asked().contains(&"join Home password B".into()) {
                Timer::after(Duration::from_millis(1)).await;
            }
            Err(JoinError::Timeout)
        };
        assert_eq!(or(join(), begun).await, Err(JoinError::Timeout));
        assert_eq!(kept(&machine, &home), before, "while it is tried");
        wifi.stop().await.unwrap();
        assert_eq!((kept(&machine, &home), machine.saved().len()), (before.clone(), 1), "after it was cancelled");

        machine.joins(Joins::Fails(NO_SECRETS));
        assert_eq!(join().await, Err(JoinError::WrongPassword));
        assert_eq!((kept(&machine, &home), machine.saved().len()), (before.clone(), 1), "after it has failed");

        machine.network("Home", 80, PASSWORD, false);
        let heard = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        assert_eq!(wifi.join(&heard, Some("password B"), |_| ()).await, Err(JoinError::WrongPassword));
        assert_eq!((kept(&machine, &home), machine.saved().len()), (before, 1), "one that does not hide");

        machine.joins(Joins::Works);
        join().await.unwrap();
        assert_eq!(kept(&machine, &home), ("password B".into(), Some(true)));
        // What it was tried with is still in use, and is not what the next one is written into.
        wifi.join(&heard, Some("password C"), |_| ()).await.unwrap();
        assert_eq!(kept(&machine, &home).0, "password C");
        machine.asked();
        wifi.join(&heard, None, |_| ()).await.unwrap();
        assert_eq!((machine.asked(), kept(&machine, &home).0), (vec!["join Home".into()], "password C".into()));
    });
}

#[test]
fn a_network_is_joined_by_the_profile_that_is_asked_for() {
    let machine = Fake::start();
    machine.wifi();
    let first = machine.saves_with("Office", "password A");
    machine.saves_with("Office", "password B");
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        wifi.join_saved(&first.as_str().try_into().unwrap(), |_| ()).await.unwrap();
        assert_eq!((machine.runs(), machine.saved().len()), (Some(first), 2));
    });
}

#[test]
fn only_what_a_network_can_take_is_a_password() {
    assert!(can_be_password(Security::Wpa2Psk, "12345678") && !can_be_password(Security::Wpa2Psk, "1234567"));
    assert!(
        can_be_password(Security::Wpa2Psk, &"a".repeat(64)) && !can_be_password(Security::Wpa2Psk, &"x".repeat(64))
    );
    assert!(can_be_password(Security::Sae, "x") && !can_be_password(Security::Sae, ""));
    assert!(can_be_password(Security::Wep, "12345") && !can_be_password(Security::Wep, "123456"));
}
