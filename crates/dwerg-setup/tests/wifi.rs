//! Joining a wireless network, with a NetworkManager of the test's own and no session.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

#[path = "../../dwerg-services/tests/fake/mod.rs"]
mod fake;

use std::time::Duration;

use async_io::{Timer, block_on};
use dwerg_setup::wifi::{Asks, InReach, JoinError, Security, Step, Wifi, WifiNetwork, asks, can_be_password, outdated};
use fake::{Fake, Joins, NO_ADDRESS, NO_SECRETS};
use futures_lite::{
    StreamExt,
    future::{or, zip},
};
use zbus::connection::Builder;

const PASSWORD: u32 = 0x100;
const ENTERPRISE: u32 = 0x200;
const WPA3: u32 = 0x400;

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
        machine.protects(&cellar, &["rsn"]);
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
    machine.protects(&home, &["rsn"]);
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
    machine.protects(&first, &["rsn"]);
    machine.saves_with("Office", "password B");
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let at = first.as_str().try_into().unwrap();
        let join = async |name| wifi.join_saved(&at, name, Security::Wpa2Psk, |_| ()).await;
        join("Office").await.unwrap();
        assert_eq!((machine.runs().as_ref(), machine.saved().len()), (Some(&first), 2));
        machine.asked();
        assert_eq!(join("Attic").await, Err(JoinError::Changed));
        machine.protects(&first, &["wpa", "rsn"]);
        assert_eq!(join("Office").await, Err(JoinError::Changed));
        assert!(machine.asked().is_empty());
    });
}

#[test]
fn an_open_network_with_the_name_of_a_secured_one_is_not_joined_for_it() {
    let machine = Fake::start();
    machine.wifi();
    let twin = machine.network("Cafe", 90, 0, false);
    let point = machine.network("Home", 40, PASSWORD, false);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let there = now(&wifi, "the networks", |now| now.networks.len() == 2).await;
        let home = there.networks.into_iter().find(|network| network.ssid == "Home").unwrap();
        assert_eq!(home.security, Security::Wpa2Psk);

        machine.becomes(&twin, "Home");
        machine.becomes(&point, "Shed");
        let password = Some("a password");
        assert_eq!(wifi.join(&home, password, |_| ()).await, Err(JoinError::OutOfReach));
        assert!(machine.asked().is_empty() && machine.saved().is_empty());

        // Both are there, and the open one is the stronger.
        machine.becomes(&point, "Home");
        let is_open = |now: &InReach| matches!(&now.networks[..], [one] if one.security == Security::Open);
        let open = now(&wifi, "the open one", is_open).await.networks.remove(0);
        assert_eq!(wifi.join(&open, password, |_| ()).await, Err(JoinError::Other));
        assert_eq!(wifi.join_hidden("Home", Security::Open, password, |_| ()).await, Err(JoinError::Other));
        assert!(machine.asked().is_empty() && machine.saved().is_empty());
        wifi.join(&home, password, |_| ()).await.unwrap();
        assert_eq!(machine.asked(), ["join Home a password"]);
        let made = machine.runs().unwrap();
        assert_eq!(kept(&machine, &made), ("a password".into(), None));
        let of = &machine.profile(&made).unwrap()["802-11-wireless-security"];
        assert_eq!(<&str>::try_from(&of["key-mgmt"]).unwrap(), "wpa-psk");
        wifi.join_saved(&made.as_str().try_into().unwrap(), "Home", Security::Wpa2Psk, |_| ()).await.unwrap();
        assert_eq!((machine.runs(), machine.saved().len()), (Some(made), 1));
    });
}

#[test]
fn what_is_saved_of_an_open_network_is_not_used_for_a_secured_one() {
    let machine = Fake::start();
    machine.wifi();
    machine.network("Home", 90, 0, true);
    machine.network("Home", 40, PASSWORD, false);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let open = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        assert!(open.known && open.security == Security::Open);
        let home = WifiNetwork { security: Security::Wpa2Psk, ..open.clone() };
        assert_eq!(wifi.join(&home, None, |_| ()).await, Err(JoinError::NeedsPassword));
        let hidden = wifi.join_hidden("Home", Security::Wpa2Psk, None, |_| ()).await;
        assert_eq!(hidden, Err(JoinError::NeedsPassword));
        assert!(machine.asked().is_empty());
        wifi.join(&home, Some("a password"), |_| ()).await.unwrap();
        assert_eq!(kept(&machine, &machine.runs().unwrap()), ("a password".into(), None));
        // It is known then.
        wifi.join(&home, None, |_| ()).await.unwrap();
        assert_eq!(kept(&machine, &machine.runs().unwrap()).0, "a password");
        assert_eq!(machine.saved().len(), 2);
    });
}

#[test]
fn a_network_with_wep_gets_a_key_of_wep() {
    let machine = Fake::start();
    machine.wifi();
    let wep = |at: &str| {
        let of = machine.profile(at).unwrap().remove("802-11-wireless-security").unwrap();
        assert_eq!(<&str>::try_from(&of["key-mgmt"]).unwrap(), "none");
        assert_eq!(u32::try_from(&of["wep-key-type"]).unwrap(), 1);
        assert!(!of.contains_key("psk"));
        <&str>::try_from(&of["wep-key0"]).unwrap().to_owned()
    };
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let join = async |name, key| wifi.join_hidden(name, Security::Wep, key, |_| ()).await;
        for (name, key) in [("Attic", "0123456789"), ("Cellar", "12345")] {
            join(name, Some(key)).await.unwrap();
            assert_eq!(wep(&machine.runs().unwrap()), key);
        }
        let cellar = machine.runs().unwrap();
        join("Cellar", None).await.unwrap();
        assert_eq!(machine.runs().as_ref(), Some(&cellar));

        machine.joins(Joins::Fails(NO_SECRETS));
        assert_eq!(join("Cellar", Some("54321")).await, Err(JoinError::WrongPassword));
        assert_eq!((wep(&cellar), machine.saved().len()), ("12345".into(), 2));
        machine.joins(Joins::Works);
        join("Cellar", Some("54321")).await.unwrap();
        assert_eq!(wep(&cellar), "54321");
    });
}

/// The security that is saved at this path, with what it may use.
fn mode(machine: &Fake, at: &str) -> (Option<String>, Vec<String>) {
    let all = machine.profile(at).unwrap();
    let protocols = all.get("802-11-wireless-security").and_then(|of| of.get("proto"));
    let protocols = protocols.map(|it| Vec::<String>::try_from(it.try_clone().unwrap()).unwrap());
    (management(machine, at), protocols.unwrap_or_default())
}

/// The security that is saved at this path.
fn management(machine: &Fake, at: &str) -> Option<String> {
    let all = machine.profile(at).unwrap();
    all.get("802-11-wireless-security").map(|of| <&str>::try_from(&of["key-mgmt"]).unwrap().to_owned())
}

#[test]
fn a_password_makes_a_profile_beside_those_for_other_security() {
    for others in [[Some("sae"), None], [None, Some("sae")]] {
        let machine = Fake::start();
        machine.wifi();
        let others = others.map(|management| {
            let at = machine.saves_with("Home", "its password");
            machine.secures(&at, management);
            at
        });
        let before = others.each_ref().map(|at| machine.profile(at));
        block_on(async {
            let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
            let wifi = Wifi::new(&bus, None).await.unwrap();
            wifi.join_hidden("Home", Security::Wpa2Psk, Some("a password"), |_| ()).await.unwrap();
            let made = machine.runs().unwrap();
            assert!(!others.contains(&made));
            assert_eq!(mode(&machine, &made), (Some("wpa-psk".into()), vec!["rsn".into()]));
            assert_eq!(kept(&machine, &made), ("a password".into(), Some(true)));
            assert_eq!(others.each_ref().map(|at| machine.profile(at)), before);
            assert_eq!(machine.saved().len(), 3);
        });
    }
}

#[test]
fn a_profile_is_only_used_for_the_security_that_it_is_for() {
    let machine = Fake::start();
    machine.wifi();
    type Mode = (Option<&'static str>, &'static [&'static str]);
    let modes: [Mode; 13] = [
        (None, &[]),
        (Some("owe"), &[]),
        (Some("none"), &[]),
        (Some("wpa-psk"), &[]),
        (Some("wpa-psk"), &["wpa", "rsn"]),
        (Some("wpa-psk"), &["wpa"]),
        (Some("wpa-psk"), &["rsn"]),
        (Some("sae"), &[]),
        (Some("wpa-eap"), &[]),
        (Some("wpa-eap"), &["wpa", "rsn"]),
        (Some("wpa-eap"), &["wpa"]),
        (Some("wpa-eap"), &["rsn"]),
        (Some("wpa-eap-suite-b-192"), &[]),
    ];
    let of = [
        (Security::Open, &modes[..1]),
        (Security::Owe, &modes[1..2]),
        (Security::Wep, &modes[2..3]),
        (Security::WpaPsk, &modes[3..6]),
        (Security::Wpa2Psk, &modes[6..7]),
        (Security::Sae, &modes[7..8]),
        (Security::WpaEap, &modes[8..11]),
        (Security::Wpa2Eap, &modes[11..12]),
        (Security::Wpa3SuiteB192, &modes[12..]),
    ];
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        for (security, fitting) in of {
            for password in [None, Some("0123456789")] {
                let mut taken = Vec::new();
                for one in modes {
                    let name = format!("{} {one:?} {}", security.label(), password.is_some());
                    let at = machine.saves_with(&name, "its password");
                    machine.secures(&at, one.0);
                    if !one.1.is_empty() {
                        machine.protects(&at, one.1);
                    }
                    let before = machine.profile(&at);
                    let joined = wifi.join_hidden(&name, security, password, |_| ()).await;
                    if joined.is_ok() {
                        let (management, protocols) = mode(&machine, &machine.runs().unwrap());
                        let is_it = |one: &Mode| management.as_deref() == one.0 && protocols == one.1;
                        assert!(fitting.iter().any(is_it), "{name} is joined by {management:?} {protocols:?}");
                    }
                    // The one that it is joined by is known to hide then.
                    if machine.profile(&at).unwrap()["802-11-wireless"].contains_key("hidden") {
                        assert_eq!(joined, Ok(()));
                        taken.push(one);
                        continue;
                    }
                    let without = match (security, password) {
                        (Security::Open | Security::Owe, None) => Ok(()),
                        (Security::Open | Security::Owe, Some(_)) => Err(JoinError::Other),
                        _ if security.is_enterprise() => Err(JoinError::NeedsIdentity),
                        (_, None) => Err(JoinError::NeedsPassword),
                        (_, Some(_)) => Ok(()),
                    };
                    assert_eq!(joined, without, "{name}");
                    assert_eq!(machine.profile(&at), before, "{name}");
                    assert!(joined.is_err() || machine.runs().is_some_and(|runs| runs != at), "{name}");
                }
                let takes_it = security.is_secured() && !security.is_enterprise();
                let expected = if password.is_none() || takes_it { fitting } else { &[] };
                assert_eq!(taken, expected, "{security:?} {password:?}");
            }
        }
    });
}

#[test]
fn a_hidden_network_with_wpa3_is_not_joined_with_wpa2() {
    let machine = Fake::start();
    machine.wifi();
    let mixed = machine.saves_with("Home", "its password");
    let before = machine.profile(&mixed);
    let point = machine.network("Home", 80, PASSWORD, false);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let join = async |password| wifi.join_hidden("Home", Security::Sae, password, |_| ()).await;
        assert_eq!(join(Some("a password")).await, Err(JoinError::OutOfReach));
        assert_eq!(machine.asked(), ["join Home a password"]);
        assert_eq!(join(None).await, Err(JoinError::NeedsPassword));
        assert!(machine.asked().is_empty());
        assert_eq!((machine.runs(), machine.saved().len()), (None, 1));
        assert_eq!(machine.profile(&mixed), before);

        machine.secure(&point, PASSWORD | WPA3);
        join(Some("a password")).await.unwrap();
        let made = machine.runs().unwrap();
        assert_eq!(management(&machine, &made).as_deref(), Some("sae"));
        assert_eq!(kept(&machine, &made), ("a password".into(), Some(true)));
        assert_eq!((machine.profile(&mixed), machine.saved().len()), (before, 2));
    });
}

#[test]
fn a_network_with_wpa2_and_wpa3_is_joined_by_what_is_saved_until_a_password_is_given() {
    let machine = Fake::start();
    machine.wifi();
    let mixed = machine.saves_with("Home", "its password");
    let before = machine.profile(&mixed);
    let point = machine.network("Home", 80, PASSWORD | WPA3, false);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let home = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        assert_eq!((home.security, asks(&home)), (Security::Sae, Asks::Nothing));
        wifi.join(&home, None, |_| ()).await.unwrap();
        assert_eq!((machine.asked(), machine.runs().as_ref()), (vec!["join Home".into()], Some(&mixed)));
        assert_eq!((machine.profile(&mixed), machine.saved().len()), (before.clone(), 1));

        // The access point with WPA3 is gone, and one with WPA2 has its name.
        machine.secure(&point, PASSWORD);
        for password in [None, Some("a password")] {
            assert_eq!(wifi.join(&home, password, |_| ()).await, Err(JoinError::OutOfReach));
        }
        assert!(machine.asked().is_empty());

        machine.secure(&point, PASSWORD | WPA3);
        wifi.join(&home, Some("a password"), |_| ()).await.unwrap();
        let made = machine.runs().unwrap();
        assert_eq!(management(&machine, &made).as_deref(), Some("sae"));
        assert_eq!((machine.profile(&mixed), machine.saved().len()), (before, 2));

        // What is for WPA3 alone goes before what is not, in whatever order they are listed.
        machine.saves_with("Home", "its password");
        wifi.join(&home, None, |_| ()).await.unwrap();
        assert_eq!(machine.runs(), Some(made));
    });
}

#[test]
fn a_hidden_network_with_wpa2_is_not_joined_with_wpa() {
    let machine = Fake::start();
    machine.wifi();
    let wider = machine.saves_with("Home", "its password");
    let before = machine.profile(&wider);
    let point = machine.network("Home", 80, 0, false);
    machine.ages(&point, PASSWORD);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let join = async |password| wifi.join_hidden("Home", Security::Wpa2Psk, password, |_| ()).await;
        assert_eq!(join(Some("a password")).await, Err(JoinError::OutOfReach));
        assert_eq!(machine.asked(), ["join Home a password"]);
        assert_eq!(join(None).await, Err(JoinError::NeedsPassword));
        assert!(machine.asked().is_empty());
        assert_eq!((machine.runs(), machine.saved().len()), (None, 1));
        assert_eq!(machine.profile(&wider), before);

        machine.secure(&point, PASSWORD);
        join(Some("a password")).await.unwrap();
        let made = machine.runs().unwrap();
        assert_eq!(mode(&machine, &made), (Some("wpa-psk".into()), vec!["rsn".into()]));
        assert_eq!((machine.profile(&wider), machine.saved().len()), (before, 2));
    });
}

#[test]
fn a_network_with_wpa2_is_joined_by_what_is_saved_until_a_password_is_given() {
    let machine = Fake::start();
    machine.wifi();
    let wider = machine.saves_with("Home", "its password");
    let before = machine.profile(&wider);
    machine.network("Home", 80, PASSWORD, false);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let home = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        assert_eq!((home.security, asks(&home)), (Security::Wpa2Psk, Asks::Nothing));
        wifi.join(&home, None, |_| ()).await.unwrap();
        assert_eq!((machine.runs().as_ref(), machine.saved().len()), (Some(&wider), 1));
        wifi.join(&home, Some("a password"), |_| ()).await.unwrap();
        let made = machine.runs().unwrap();
        assert_eq!(mode(&machine, &made), (Some("wpa-psk".into()), vec!["rsn".into()]));
        assert_eq!((machine.profile(&wider), machine.saved().len()), (before, 2));
    });
}

#[test]
fn a_network_that_has_only_wpa_says_so_and_is_joined() {
    let machine = Fake::start();
    machine.wifi();
    let newer = machine.saves_with("Attic", "its password");
    machine.protects(&newer, &["rsn"]);
    let before = machine.profile(&newer);
    let point = machine.network("Attic", 80, 0, false);
    machine.ages(&point, PASSWORD);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let attic = now(&wifi, "the network", |now| !now.networks.is_empty()).await.networks.remove(0);
        assert_eq!((attic.security, outdated(attic.security)), (Security::WpaPsk, Some("WPA")));
        assert_eq!(wifi.join(&attic, None, |_| ()).await, Err(JoinError::NeedsPassword));
        wifi.join(&attic, Some("a password"), |_| ()).await.unwrap();
        let made = machine.runs().unwrap();
        assert_eq!(mode(&machine, &made), (Some("wpa-psk".into()), Vec::new()));
        assert_eq!((machine.profile(&newer), machine.saved().len()), (before, 2));
        wifi.join(&attic, None, |_| ()).await.unwrap();
        assert_eq!(machine.runs(), Some(made));
    });
}

#[test]
fn a_new_profile_without_a_password_says_whether_it_is_encrypted() {
    let machine = Fake::start();
    machine.wifi();
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        for (security, said) in [(Security::Owe, Some("owe")), (Security::Open, None)] {
            wifi.join_hidden("Cafe", security, None, |_| ()).await.unwrap();
            assert_eq!(management(&machine, &machine.runs().unwrap()).as_deref(), said);
        }
        assert_eq!(machine.saved().len(), 2);
    });
}

#[test]
fn a_profile_that_is_for_something_else_by_the_end_of_a_join_stays_as_it_is() {
    let machine = Fake::start();
    machine.wifi();
    let home = machine.saves_with("Home", "its password");
    machine.protects(&home, &["rsn"]);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let changes = |_| machine.secures(&home, Some("sae"));
        wifi.join_hidden("Home", Security::Wpa2Psk, Some("a password"), changes).await.unwrap();
        assert_eq!(machine.asked(), ["join Home a password"]);
        assert_eq!(management(&machine, &home).as_deref(), Some("sae"));
        assert_eq!(kept(&machine, &home), ("its password".into(), None));
    });
}

#[test]
fn only_what_a_network_can_take_is_a_password() {
    assert!(can_be_password(Security::Wpa2Psk, "12345678") && !can_be_password(Security::Wpa2Psk, "1234567"));
    assert!(
        can_be_password(Security::Wpa2Psk, &"a".repeat(64)) && !can_be_password(Security::Wpa2Psk, &"x".repeat(64))
    );
    assert!(can_be_password(Security::Sae, "x") && !can_be_password(Security::Sae, ""));
    for (key, can_be) in [("12345", true), ("keyè", false), ("123456", false), ("thirteen char", true)] {
        assert_eq!(can_be_password(Security::Wep, key), can_be, "{key}");
    }
    for (key, can_be) in [("0123456789", true), ("0123456xyz", false), ("aBcDeF", false)] {
        assert_eq!(can_be_password(Security::Wep, key), can_be, "{key}");
    }
    assert!(can_be_password(Security::Wep, &"aB".repeat(13)) && !can_be_password(Security::Wep, &"xy".repeat(13)));
}
