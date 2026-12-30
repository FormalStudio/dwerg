#![allow(clippy::unwrap_used, reason = "a missing reply fails the test")]
mod fake;
use async_io::block_on;
use dwerg_services::{
    machine::{
        bluetooth::{
            Device,
            details::{Change as DeviceChange, Details},
        },
        network::NetworkManager,
    },
    network::connection::{self, Assignment, Change, Ip, Target},
};
use fake::Fake;
use zbus::connection::Builder;

#[test]
fn aliases_trust_and_blocks_follow_bluez() {
    let fake = Fake::start();
    fake.bluetooth(true);
    fake.device(1, "Keyboard", "input-keyboard", true, None);
    block_on(async {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let device = Device {
            path: format!("{}/dev_AA_BB_CC_DD_EE_01", fake::ADAPTER),
            address: "AA:BB:CC:DD:EE:01".parse().unwrap(),
            ..Default::default()
        };
        for change in [
            DeviceChange::Alias("Desk".into()),
            DeviceChange::Trusted(true),
            DeviceChange::Blocked(true),
            DeviceChange::Blocked(false),
        ] {
            assert!(Details::change(&bus, &device, &change).await.unwrap().matches(&change));
        }
        fake.refuse();
        assert!(Details::change(&bus, &device, &DeviceChange::Trusted(false)).await.is_err());
        let details = Details::read(&bus, &device).await.unwrap();
        assert!(details.trusted && !details.blocked && details.alias == "Desk");
    });
}

#[test]
fn a_profile_edit_preserves_the_password_and_the_other_family() {
    let fake = Fake::start();
    fake.wifi();
    fake.wired(30);
    fake.wired_profile();
    fake.network("Guest", 81, 0x100, false);
    let path = fake.saves_with("Guest", &format!("fixture-{}", std::process::id()));
    fake.connected_profile(fake::WIFI);
    fake.connected_profile(fake::WIRED);
    block_on(async {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let snapshot = NetworkManager::connect(&bus, None).await.unwrap().snapshot().await.unwrap();
        let lan = Target::Wired(snapshot.devices.into_iter().find(|d| d.interface == "eth0").unwrap());
        let wired = connection::read(&bus, &lan).await.unwrap();
        assert_eq!(wired.speed, Some(1000.));
        assert_eq!(wired.v6.addresses, ["2001:db8::3/64"]);
        assert_eq!(wired.v4.dns, ["192.0.2.53"]);
        let profile = wired.profile.unwrap();
        assert!(profile.change(&bus, &Change::Private(true)).await.unwrap().private);
        let target = Target::Wifi(Box::new(snapshot.networks[0].clone()));
        let active = connection::read(&bus, &target).await.unwrap();
        assert_eq!(active.speed, Some(866.));
        assert_eq!(active.v4.router, "192.0.2.1");
        assert_eq!(active.v6.dns, ["2001:db8::53"]);
        let read = active.profile.unwrap();
        let v4 = Ip {
            method: Assignment::Manual,
            addresses: vec!["192.0.2.3/24".into()],
            router: "192.0.2.1".into(),
            dns: vec!["192.0.2.2".into()],
        };
        let v6 = Ip {
            method: Assignment::Manual,
            addresses: vec!["2001:db8::3/64".into()],
            router: "2001:db8::1".into(),
            dns: vec!["2001:db8::2".into()],
        };
        assert!(read.change(&bus, &Change::V4(v6.clone())).await.is_err());
        for change in [
            Change::Auto(false),
            Change::Metered(true),
            Change::Private(true),
            Change::V4(v4.clone()),
            Change::V6(v6.clone()),
        ] {
            read.change(&bus, &change).await.unwrap();
        }
        let now = read.refresh(&bus).await.unwrap();
        assert!(!now.auto && now.metered && now.private && now.v4 == v4 && now.v6 == v6);
        assert!(now.share(&bus).await.unwrap().unwrap().name == "Guest");
        let blank = now.change(&bus, &Change::V4(Ip::default())).await.unwrap();
        assert!(blank.v4 == Ip::default() && blank.v6 == v6);
        for method in [Assignment::Off, Assignment::Ignore, Assignment::LinkLocal, Assignment::Auto] {
            let ip = Ip { method, ..Ip::default() };
            assert!(now.change(&bus, &Change::V6(ip.clone())).await.unwrap().v6 == ip);
        }
        fake.refuse();
        assert!(now.change(&bus, &Change::Auto(true)).await.is_err());
        assert!(!now.refresh(&bus).await.unwrap().auto);
        assert!(now.forget(&bus).await.is_err() && fake.profile(&path).is_some());
    });
}
