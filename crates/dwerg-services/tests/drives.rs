//! The drives that can be taken out, with a UDisks of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod players;
mod udisks;

use std::{cell::RefCell, time::Duration};

use async_io::{Timer, block_on};
use dwerg_services::drives::{Drive, Drives, is_busy};
use futures_lite::future::or;
use players::Bus;
use udisks::Disks;

#[test]
fn a_drive_is_there_while_something_of_it_is_mounted_and_lets_go_in_order() {
    let bus = Bus::start();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address) };
    let service = block_on(Drives::connect()).unwrap();
    let told = RefCell::new(Vec::<Vec<Drive>>::new());
    let until = async |what: &str, so: &dyn Fn(&[Drive]) -> bool| {
        for _ in 0..1000 {
            if told.borrow().last().is_some_and(|drives| so(drives)) {
                return told.borrow().last().unwrap().clone();
            }
            Timer::after(Duration::from_millis(20)).await;
        }
        panic!("{what}: {:?}", told.borrow());
    };
    let test = async {
        until("without UDisks there is none", &<[Drive]>::is_empty).await;
        let disks = Disks::start(&bus.address);
        disks.stick();
        let is_whole = |drives: &[Drive]| drives.len() == 1 && drives[0].volumes.len() == 2;
        let stick = until("the stick", &is_whole).await.remove(0);
        let volumes: Vec<_> = stick.volumes.iter().map(|v| (&*v.name, v.folder.to_str().unwrap())).collect();
        assert_eq!((&*stick.name, stick.can_eject), ("Acme Stick", true));
        assert_eq!(volumes, [("6F1C-22", "/run/media/me/6F1C-22"), ("Work", "/run/media/me/Work")]);

        disks.keep_busy(true);
        assert!(is_busy(&service.eject(&stick).await.unwrap_err()));
        assert_eq!(disks.heard(), [""; 0]);
        disks.keep_busy(false);
        service.eject(&stick).await.unwrap();
        assert_eq!(disks.heard(), ["unmount /run/media/me/6F1C-22", "unmount /run/media/me/Work", "eject Stick"]);
        until("it went", &<[Drive]>::is_empty).await;

        disks.safe();
        let safe = until("the one with a password", &|drives| !drives.is_empty()).await.remove(0);
        assert_eq!((&*safe.name, &*safe.volumes[0].name), ("Acme Safe", "Secrets"));
        service.eject(&safe).await.unwrap();
        assert_eq!(disks.heard(), ["unmount /run/media/me/Secrets", "lock", "off Safe"]);
        until("it went as well", &<[Drive]>::is_empty).await;

        let (disks, count) = (disks, told.borrow().len());
        drop(disks);
        Timer::after(Duration::from_millis(200)).await;
        assert_eq!(told.borrow().len(), count, "nothing new is not told");
    };
    let follow = async {
        service.follow(|drives| told.borrow_mut().push(drives)).await.unwrap();
        panic!("the bus went");
    };
    block_on(or(follow, test));
}

#[test]
fn a_drive_the_system_uses_too_has_the_users_part_and_is_not_ejected() {
    let bus = Bus::start();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address) };
    let disks = Disks::start(&bus.address);
    disks.system();
    disks.twice();
    let service = block_on(Drives::connect()).unwrap();
    let (tell, told) = async_channel::unbounded();
    let follow = async {
        service.follow(|drives| tell.try_send(drives).unwrap()).await.unwrap();
        panic!("the bus went");
    };
    let drives = block_on(or(follow, async { told.recv().await.unwrap() }));
    let has: Vec<_> = drives
        .iter()
        .map(|drive| (&*drive.name, drive.volumes.iter().map(|v| &*v.name).collect::<Vec<_>>(), drive.can_eject))
        .collect();
    assert_eq!(has, [("Acme System", vec!["Data"], false), ("Acme Twice", vec!["Site"], false)]);
}
