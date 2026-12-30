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

/// Shows notifications, and says in their order what it was told: the number it takes the place of, the title and the text,
/// and the buttons.
struct Notices(async_channel::Sender<(u32, String, Vec<String>)>, u32);

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Notices {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    fn notify(
        &mut self,
        _app: &str,
        replaces: u32,
        _icon: &str,
        title: &str,
        body: &str,
        actions: Vec<String>,
        _hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        _timeout: i32,
    ) -> u32 {
        self.0.try_send((replaces, format!("{title}: {body}"), actions)).unwrap();
        self.1 += u32::from(replaces == 0);
        if replaces == 0 { self.1 } else { replaces }
    }

    fn close_notification(&self, id: u32) {
        self.0.try_send((id, "closed".into(), Vec::new())).unwrap();
    }

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        action: &str,
    ) -> zbus::Result<()>;
}

struct Files(async_channel::Sender<String>);

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl Files {
    fn show_folders(&self, folders: Vec<String>, _token: &str) {
        self.0.try_send(folders.join(" ")).unwrap();
    }
}

#[test]
fn a_drive_that_comes_is_told_of_and_so_is_when_it_can_be_taken_out() {
    let bus = Bus::start();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address) };
    let disks = Disks::start(&bus.address);
    disks.safe();
    let (says, told) = async_channel::unbounded();
    let (shows, shown) = async_channel::unbounded();
    let path = "/org/freedesktop/Notifications";
    let user = block_on(async {
        let user = bus.connect().await;
        user.object_server().at(path, Notices(says, 0)).await.unwrap();
        user.object_server().at("/org/freedesktop/FileManager1", Files(shows)).await.unwrap();
        user.request_name("org.freedesktop.Notifications").await.unwrap();
        user.request_name("org.freedesktop.FileManager1").await.unwrap();
        user
    });
    let press = async |id: u32, action: &str| {
        let emitter = zbus::object_server::SignalEmitter::new(&user, path).unwrap();
        Notices::action_invoked(&emitter, id, action).await.unwrap();
    };
    let next = async || {
        let late = async {
            Timer::after(Duration::from_secs(20)).await;
            panic!("nothing is told");
        };
        let (id, text, actions) = or(async { told.recv().await.unwrap() }, late).await;
        (id, text, actions.join(" "))
    };
    let is = |said: (u32, String, String), id: u32, text: &str, actions: &str| {
        assert_eq!(said, (id, text.to_owned(), actions.to_owned()));
    };
    let test = async {
        // The one that was there is no news.
        Timer::after(Duration::from_millis(500)).await;
        disks.stick();
        is(next().await, 0, "Drive Connected: Acme Stick", "open Open eject Eject");
        disks.keep_busy(true);
        press(1, "eject").await;
        is(next().await, 1, "Drive in Use: Close its files and try again.", "eject Eject");
        disks.keep_busy(false);
        press(1, "eject").await;
        is(next().await, 1, "Safe to Remove: Acme Stick", "");
        // All of it is written by then, and it is ejected after that.
        while !disks.heard().iter().any(|did| did == "eject Stick") {
            Timer::after(Duration::from_millis(5)).await;
        }

        disks.new_one();
        is(next().await, 0, "Drive Connected: Acme New", "open Open eject Eject");
        press(2, "open").await;
        assert_eq!(shown.recv().await.unwrap(), "file:///run/media/me/New");
        assert_eq!(disks.heard(), ["mount"]);
        // Pulled out while it is mounted, it is not safe, and there is nothing left to open.
        disks.pull_out_the_new_one();
        is(next().await, 2, "closed", "");
        disks.system();
        Timer::after(Duration::from_millis(500)).await;
        assert!(told.is_empty(), "what the system runs from is not told of: {:?}", told.try_recv());
    };
    let service = block_on(Drives::connect()).unwrap();
    let tell = async {
        dwerg_services::drives::tell(&service, &user).await.unwrap();
        panic!("the bus went");
    };
    block_on(or(test, tell));
}
