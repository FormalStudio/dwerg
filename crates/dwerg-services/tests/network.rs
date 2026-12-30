//! The page to sign in on, the profiles of 802.1X and the access point, with a NetworkManager of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod fake;
mod user;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_io::{Timer, block_on};
use dwerg_services::{
    hotspot::{self, Hotspot, HotspotError, PATIENCE, Protection, Running},
    machine::network::{NetworkManager, forget},
    network::{self, Authority, Enterprise, EnterpriseError, Inner, Keeps, Method, SignIn},
};
use dwerg_setup::wifi::{JoinError, Security, Wifi};
use fake::{Fake, Joins, Props};
use futures_lite::future::{self, or};
use user::{User, soon};
use zbus::{
    Connection,
    connection::Builder,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const PORTAL: u32 = 2;
const LIMITED: u32 = 3;
const FULL: u32 = 4;

async fn connect(machine: &Fake) -> Connection {
    Builder::address(&*machine.address).unwrap().build().await.unwrap()
}

/// Longer than anything takes that is to come.
async fn a_moment() {
    Timer::after(Duration::from_millis(400)).await;
}

#[test]
fn a_network_that_wants_a_sign_in_is_told_of_once_until_the_internet_is_there() {
    let machine = Fake::start();
    machine.reaches(FULL, Some((1, "Home")));
    block_on(async {
        let (bus, session) = (connect(&machine).await, connect(&machine).await);
        let user = User::start(connect(&machine).await).await;
        let tells = async {
            network::tell(&bus, &session).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            a_moment().await;
            assert!(user.is_quiet(), "the internet is there");
            machine.reaches(PORTAL, Some((2, "Cafe")));
            let shown = user.shown().await;
            assert_eq!((shown.id, &*shown.title), (1, "Sign in to Cafe"));
            assert_eq!(shown.buttons, ["default", "Sign In", "sign-in", "Sign In"]);
            // NetworkManager looks again and again.
            machine.reaches(LIMITED, Some((2, "Cafe")));
            machine.reaches(PORTAL, Some((2, "Cafe")));
            a_moment().await;
            assert!(user.is_quiet(), "once for each connection");

            user.press(9, "sign-in").await;
            user.press(1, "sign-in").await;
            assert_eq!(user.asked().await, "open http://check.example.org/ token");
            // Nobody waits minutes for NetworkManager to look by itself.
            let (asked, _machine) = blocking::unblock(move || (machine.next(), machine)).await;
            assert_eq!(asked, "check");
            let shown = user.shown().await;
            assert_eq!((shown.id, &*shown.title), (1, ""), "it is put away");
        };
        or(test, tells).await;
    });
}

#[test]
fn a_sign_in_goes_with_its_connection_and_another_one_has_its_own() {
    let machine = Fake::start();
    machine.reaches(PORTAL, Some((1, "Cafe")));
    block_on(async {
        let (bus, session) = (connect(&machine).await, connect(&machine).await);
        let user = User::start(connect(&machine).await).await;
        let tells = async {
            network::tell(&bus, &session).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            assert_eq!(user.shown().await.title, "Sign in to Cafe");
            machine.reaches(PORTAL, Some((2, "Hotel")));
            let away = user.shown().await;
            assert_eq!((away.id, &*away.title), (1, ""));
            let hotel = user.shown().await;
            assert_eq!((hotel.id, &*hotel.title), (2, "Sign in to Hotel"));
            machine.reaches(1, None);
            let away = user.shown().await;
            assert_eq!((away.id, &*away.title), (2, ""));
        };
        or(test, tells).await;
    });
}

#[test]
fn a_sign_in_waits_for_somebody_who_shows_it() {
    let machine = Fake::start();
    machine.reaches(PORTAL, Some((1, "Cafe")));
    block_on(async {
        let (bus, session) = (connect(&machine).await, connect(&machine).await);
        let tells = async {
            network::tell(&bus, &session).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            a_moment().await;
            let user = User::start(connect(&machine).await).await;
            assert_eq!(user.shown().await.title, "Sign in to Cafe");
            user.press(1, "sign-in").await;
            assert_eq!(user.asked().await, "open http://check.example.org/ token");
            machine.reaches(FULL, Some((1, "Cafe")));
            assert_eq!(user.shown().await.title, "");
        };
        or(test, tells).await;
    });
}

#[test]
fn whoever_shows_the_network_hears_that_it_wants_a_sign_in() {
    let machine = Fake::start();
    machine.reaches(FULL, Some((1, "Home")));
    block_on(async {
        let (bus, session) = (connect(&machine).await, connect(&machine).await);
        let user = User::start(connect(&machine).await).await;
        let (hears, heard) = async_channel::unbounded();
        let follows = async {
            network::follow_sign_in(&bus, |now| hears.try_send(now).unwrap()).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            let next = async || soon("the sign-in", heard.recv()).await.unwrap();
            assert_eq!(next().await, None);
            machine.reaches(PORTAL, Some((2, "Cafe")));
            let cafe = next().await.unwrap();
            assert_eq!(cafe, SignIn { network: "Cafe".into(), page: "http://check.example.org/".into() });
            assert!(!format!("{cafe:?}").contains("Cafe"));
            network::open_sign_in(&session, &cafe, "token").await.unwrap();
            assert_eq!(user.asked().await, "open http://check.example.org/ token");
            // NetworkManager is asked to look, and the internet is there then.
            assert_eq!(next().await, None);
            assert_eq!(machine.asked(), ["check"]);
        };
        or(test, follows).await;
    });
}

/// A value of a profile, as text.
fn text(of: &Props, key: &str) -> String {
    let Some(value) = of.get(key) else { return String::new() };
    let bytes = value.try_clone().ok().and_then(|value| Vec::<u8>::try_from(value).ok());
    let words = value.try_clone().ok().and_then(|value| Vec::<String>::try_from(value).ok());
    let number = |value: &OwnedValue| u32::try_from(value).ok().map(|number| number.to_string());
    let bytes = bytes.map(|bytes| String::from_utf8(bytes).unwrap());
    let one = <&str>::try_from(value).ok().map(str::to_owned).or_else(|| number(value));
    one.or(bytes).or(words.map(|words| words.join(" "))).unwrap_or_else(|| format!("{:?}", **value))
}

#[test]
fn a_profile_of_each_method_is_read_as_it_was_saved_and_its_secret_is_only_with_networkmanager() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("USER", "me");
    }
    let made = |name: &str| {
        let path = home.path().join(name);
        std::fs::write(&path, "a certificate").unwrap();
        path
    };
    let (authority, certificate, key) = (made("authority.pem"), made("own.pem"), made("own.key"));
    let base = Enterprise {
        network: "Office".into(),
        identity: "me@example.org".into(),
        anonymous: "anonymous@example.org".into(),
        method: Method::Peap,
        authority: Authority::File(authority.clone()),
        server: "radius.example.org".into(),
        secret: Some("not in any file".to_owned().into()),
        keeps: Keeps::Keyring,
        hidden: false,
    };
    assert!(!format!("{base:?}").contains("not in any file") && !format!("{base:?}").contains("example.org"));
    let ttls = |inner| Method::Ttls(inner);
    let all = [
        base.clone(),
        Enterprise { method: ttls(Inner::Pap), authority: Authority::System, ..base.clone() },
        Enterprise { method: ttls(Inner::Mschapv2), keeps: Keeps::NetworkManager, hidden: true, ..base.clone() },
        Enterprise { method: Method::Tls { certificate, key: key.clone() }, ..base.clone() },
        Enterprise { authority: Authority::Unchecked, anonymous: String::new(), server: String::new(), ..base.clone() },
    ];
    let expected = [("peap", "mschapv2"), ("ttls", "pap"), ("ttls", "mschapv2"), ("tls", ""), ("peap", "mschapv2")];
    for (one, (eap, inner)) in all.iter().zip(expected) {
        let machine = Fake::start();
        block_on(async {
            let bus = connect(&machine).await;
            let path = network::save(&bus, one, Security::Wpa2Eap, None).await.unwrap();
            let read = network::read(&bus, &path).await.unwrap();
            assert!(read == Enterprise { secret: None, ..one.clone() }, "{eap} {inner}");
            let saved = machine.saved().remove(0);
            let of = &saved["802-1x"];
            assert_eq!((text(of, "eap"), text(of, "phase2-auth")), (eap.into(), inner.into()));
            let secret = if eap == "tls" { "private-key-password" } else { "password" };
            assert_eq!(text(of, secret), "not in any file");
            let flags = if one.keeps == Keeps::Keyring { "1" } else { "0" };
            assert_eq!(text(of, &format!("{secret}-flags")), flags);
            assert_eq!(text(&saved["connection"], "permissions"), "user:me:");
            assert_eq!(text(&saved["802-11-wireless-security"], "key-mgmt"), "wpa-eap");
            if let Authority::File(path) = &one.authority {
                assert_eq!(text(of, "ca-cert"), format!("file://{}\0", path.display()));
            } else {
                assert!(!of.contains_key("ca-cert"));
            }
            let profiles = network::profiles(&bus).await.unwrap();
            assert_eq!(profiles.iter().map(|it| (&it.path, &*it.network)).collect::<Vec<_>>(), [(&path, "Office")]);

            // What was not written stays, and so does the secret.
            let edited = Enterprise { identity: "you@example.org".into(), secret: None, ..one.clone() };
            assert_eq!(network::save(&bus, &edited, Security::Wpa2Eap, Some(&path)).await.unwrap(), path);
            assert!(network::read(&bus, &path).await.unwrap() == edited);
            let after = machine.saved().remove(0);
            assert_eq!(text(&after["802-1x"], secret), "not in any file");
            assert_eq!(text(&after["connection"], "uuid"), text(&saved["connection"], "uuid"));
        });
    }
    // All that is in the user's home is what the test has put there.
    let mut left: Vec<_> = std::fs::read_dir(home.path()).unwrap().map(|file| file.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["authority.pem", "own.key", "own.pem"]);
}

#[test]
fn a_profile_that_cannot_work_or_is_not_known_is_not_saved() {
    let machine = Fake::start();
    block_on(async {
        let bus = connect(&machine).await;
        let base = Enterprise {
            network: "Office".into(),
            identity: "me".into(),
            anonymous: String::new(),
            method: Method::Peap,
            authority: Authority::Unchecked,
            server: String::new(),
            secret: None,
            keeps: Keeps::Nobody,
            hidden: false,
        };
        let save = async |one: Enterprise| network::save(&bus, &one, Security::Wpa2Eap, None).await.unwrap_err();
        let nameless = save(Enterprise { network: String::new(), ..base.clone() }).await;
        assert!(matches!(nameless, EnterpriseError::Network));
        let nobody = save(Enterprise { identity: " ".into(), ..base.clone() }).await;
        assert!(matches!(nobody, EnterpriseError::Identity));
        let missing = PathBuf::from("/no/such/authority.pem");
        let lost = save(Enterprise { authority: Authority::File(missing.clone()), ..base.clone() }).await;
        assert!(matches!(lost, EnterpriseError::File(path) if path == missing));
        for server in ["", " ", "org", "*.example.org", ".example.org", "example..org", "example.org;"] {
            let anybody = Enterprise { authority: Authority::System, server: server.into(), ..base.clone() };
            assert!(matches!(save(anybody).await, EnterpriseError::Server), "{server:?}");
        }
        assert!(machine.saved().is_empty());

        machine.network("Home", 80, 0x100, true);
        assert!(network::profiles(&bus).await.unwrap().is_empty(), "one with a password only is none of these");
        let path = network::save(&bus, &base, Security::Wpa3SuiteB192, None).await.unwrap();
        let of = |all: Vec<_>| {
            all.into_iter().find(|all: &std::collections::HashMap<String, Props>| all.contains_key("802-1x"))
        };
        let saved = of(machine.saved()).unwrap();
        assert_eq!(text(&saved["802-11-wireless-security"], "key-mgmt"), "wpa-eap-suite-b-192");
        assert_eq!(text(&saved["802-1x"], "password-flags"), "2");
        assert_eq!(network::read(&bus, &path).await.unwrap().keeps, Keeps::Nobody);
    });
}

/// What the profile at this path may join.
fn mode(machine: &Fake, at: &OwnedObjectPath) -> (String, Option<Vec<String>>) {
    let all = machine.profile(at.as_str()).unwrap().remove("802-11-wireless-security").unwrap();
    let protocols = all.get("proto").map(|it| Vec::<String>::try_from(it.try_clone().unwrap()).unwrap());
    (text(&all, "key-mgmt"), protocols)
}

#[test]
fn a_hidden_network_with_wpa2_and_an_identity_is_not_joined_with_wpa() {
    let machine = Fake::start();
    machine.wifi();
    let point = machine.network("Office", 80, 0, false);
    machine.ages(&point, 0x200);
    block_on(async {
        let bus = connect(&machine).await;
        let office = Enterprise {
            network: "Office".into(),
            identity: "me".into(),
            anonymous: String::new(),
            method: Method::Peap,
            authority: Authority::Unchecked,
            server: String::new(),
            secret: Some("a password".to_owned().into()),
            keeps: Keeps::NetworkManager,
            hidden: true,
        };
        let any = ("wpa-eap".to_owned(), None);
        let newer = ("wpa-eap".to_owned(), Some(vec!["rsn".to_owned()]));
        let wifi = Wifi::new(&bus, None).await.unwrap();
        let wider = network::save(&bus, &office, Security::WpaEap, None).await.unwrap();
        assert_eq!(mode(&machine, &wider), any);
        let before = machine.profile(wider.as_str());
        let hidden = async || wifi.join_hidden("Office", Security::Wpa2Eap, None, |_| ()).await;
        assert_eq!(hidden().await, Err(JoinError::NeedsIdentity));
        assert!(machine.asked().is_empty());

        let made = network::save(&bus, &office, Security::Wpa2Eap, None).await.unwrap();
        assert_eq!(mode(&machine, &made), newer);
        assert_eq!(wifi.join_saved(&made, "Office", Security::Wpa2Eap, |_| ()).await, Err(JoinError::OutOfReach));
        assert_eq!((machine.runs(), machine.profile(wider.as_str())), (None, before));
        // The one that is for WPA still is.
        wifi.join_saved(&wider, "Office", Security::WpaEap, |_| ()).await.unwrap();
        assert_eq!(machine.runs().as_deref(), Some(wider.as_str()));

        machine.secure(&point, 0x200);
        hidden().await.unwrap();
        assert_eq!(machine.runs().as_deref(), Some(made.as_str()));
        assert_eq!(machine.saved().len(), 2);

        // Who changes what is saved does not change what it may join, unless the network has only WPA.
        for (at, is) in [(&wider, &any), (&made, &newer)] {
            network::save(&bus, &office, Security::Wpa2Eap, Some(at)).await.unwrap();
            assert_eq!(mode(&machine, at), *is);
        }
        network::save(&bus, &office, Security::WpaEap, Some(&made)).await.unwrap();
        assert_eq!(mode(&machine, &made), any);
    });
}

#[test]
fn what_a_network_was_tried_with_is_no_profile_and_is_forgotten_with_it() {
    let machine = Fake::start();
    machine.wifi();
    machine.network("Office", 80, 0x200, false);
    block_on(async {
        let bus = connect(&machine).await;
        let office = Enterprise {
            network: "Office".into(),
            identity: "me".into(),
            anonymous: String::new(),
            method: Method::Peap,
            authority: Authority::Unchecked,
            server: String::new(),
            secret: Some("a password".to_owned().into()),
            keeps: Keeps::NetworkManager,
            hidden: false,
        };
        let path = network::save(&bus, &office, Security::Wpa2Eap, None).await.unwrap();
        // It is saved as one that does not hide, so that is tried first.
        let wifi = Wifi::new(&bus, None).await.unwrap();
        wifi.join_hidden("Office", Security::Wpa2Eap, None, |_| ()).await.unwrap();
        assert!(machine.saved().iter().all(|all| text(&all["802-1x"], "password") == "a password"));
        assert_eq!(machine.saved().len(), 2);
        let profiles = network::profiles(&bus).await.unwrap();
        assert_eq!(profiles.iter().map(|it| &it.path).collect::<Vec<_>>(), [&path]);
        assert!(network::read(&bus, &path).await.unwrap().hidden);

        let heard = NetworkManager::connect(&bus, None).await.unwrap().snapshot().await.unwrap().networks.remove(0);
        forget(&bus, &heard).await.unwrap();
        assert_eq!((machine.saved().len(), machine.runs()), (0, None));
    });
}

fn hotspot() -> Hotspot {
    Hotspot { name: "My Laptop".into(), password: "a password".to_owned().into(), protection: Protection::Wpa2 }
}

#[test]
fn an_access_point_begins_counts_who_joins_and_ends() {
    let machine = Fake::start();
    machine.wifi();
    machine.wifi_can(0x40);
    block_on(async {
        let bus = connect(&machine).await;
        let joined = Arc::new(AtomicUsize::new(0));
        let (hears, heard) = async_channel::unbounded();
        let count = {
            let joined = joined.clone();
            move |interface: &str| {
                assert_eq!(interface, "wlan0");
                Ok(joined.load(Ordering::Relaxed))
            }
        };
        let follows = async {
            hotspot::follow(&bus, count, |now| hears.try_send(now).unwrap()).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            let next = async || soon("the access point", heard.recv()).await.unwrap();
            let runs =
                |clients| Some(Running { name: "My Laptop".into(), interface: "wlan0".into(), clients: Some(clients) });
            assert_eq!(next().await, None);
            assert!(hotspot::last(&bus).await.unwrap().is_none());
            hotspot::start(&bus, &hotspot(), PATIENCE).await.unwrap();
            assert_eq!(machine.asked(), ["join Dwerg Hotspot"]);
            assert_eq!(next().await, runs(0));
            joined.store(2, Ordering::Relaxed);
            assert_eq!(next().await, runs(2));
            let saved = machine.saved().remove(0);
            assert_eq!(text(&saved["802-11-wireless"], "mode"), "ap");
            assert_eq!(text(&saved["ipv4"], "method"), "shared");
            assert_eq!(text(&saved["802-11-wireless-security"], "key-mgmt"), "wpa-psk");

            hotspot::stop(&bus).await.unwrap();
            assert_eq!(machine.asked(), ["leave Dwerg Hotspot"]);
            machine.is_left();
            assert_eq!(next().await, None);
            hotspot::stop(&bus).await.unwrap();

            // The next time it is the same profile, and says what it was.
            assert!(hotspot::last(&bus).await.unwrap() == Some(hotspot()));
            hotspot::start(&bus, &Hotspot { protection: Protection::Wpa3, ..hotspot() }, PATIENCE).await.unwrap();
            let all = machine.saved();
            assert_eq!((all.len(), text(&all[0]["802-11-wireless-security"], "key-mgmt")), (1, "sae".into()));
            assert_eq!(text(&all[0]["connection"], "uuid"), text(&saved["connection"], "uuid"));
        };
        or(test, follows).await;
    });
}

#[test]
fn a_card_that_cannot_be_an_access_point_is_not_asked_to() {
    let machine = Fake::start();
    block_on(async {
        let bus = connect(&machine).await;
        assert!(matches!(hotspot::check(&bus).await, Err(HotspotError::NoWifi)));
        machine.wifi();
        machine.wifi_can(0x37);
        assert!(matches!(hotspot::check(&bus).await, Err(HotspotError::NoAccessPoint)));
        assert!(matches!(hotspot::start(&bus, &hotspot(), PATIENCE).await, Err(HotspotError::NoAccessPoint)));
        assert!(machine.asked().is_empty() && machine.saved().is_empty());
        machine.wifi_can(0x77);
        hotspot::check(&bus).await.unwrap();
        let start = async |one: Hotspot| hotspot::start(&bus, &one, PATIENCE).await.unwrap_err();
        assert!(matches!(start(Hotspot { name: String::new(), ..hotspot() }).await, HotspotError::Name));
        let short = Hotspot { password: "1234567".to_owned().into(), ..hotspot() };
        assert!(matches!(start(short).await, HotspotError::Password));
        machine.joins(Joins::Fails(18));
        assert!(matches!(start(hotspot()).await, HotspotError::Sharing));
        machine.joins(Joins::Fails(9));
        assert!(matches!(start(hotspot()).await, HotspotError::Failed(9)));
    });
}

#[test]
fn an_access_point_that_another_connection_takes_the_place_of_has_not_begun() {
    let machine = Fake::start();
    machine.wifi();
    machine.wifi_can(0x40);
    machine.joins(Joins::Hangs);
    block_on(async {
        let bus = connect(&machine).await;
        let hotspot = hotspot();
        let taken = async {
            while machine.asked().is_empty() {
                Timer::after(Duration::from_millis(5)).await;
            }
            a_moment().await;
            machine.is_taken();
            future::pending().await
        };
        let started = or(hotspot::start(&bus, &hotspot, PATIENCE), taken).await;
        assert!(matches!(started, Err(HotspotError::Failed(_))), "{started:?}");
    });
}

#[test]
fn an_access_point_that_is_late_does_not_begin_later() {
    let machine = Fake::start();
    machine.wifi();
    machine.wifi_can(0x40);
    machine.joins(Joins::Hangs);
    block_on(async {
        let bus = connect(&machine).await;
        let started = hotspot::start(&bus, &hotspot(), Duration::from_millis(300)).await;
        assert!(matches!(started, Err(HotspotError::Timeout)), "{started:?}");
        assert_eq!(machine.asked(), ["join Dwerg Hotspot", "leave Dwerg Hotspot"]);
    });
}
