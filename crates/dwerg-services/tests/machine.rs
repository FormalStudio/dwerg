//! The machine's services against stand-ins of the test's own, on a bus of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    cell::RefCell,
    io::Write,
    os::unix::fs::FileExt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_io::{Timer, block_on};
use dwerg_services::machine::{
    Ask, Known, Machine, Told,
    network::{ConnectionState, Failure, WifiNetwork},
    power::{Battery, Flow, Keys, Profile},
    session::{Able, Blocker, End},
};
use futures_lite::future;
use zbus::connection::Builder;

mod fake;
use fake::{Fake, Joins, NO_ADDRESS, NO_SECRETS, SILENT};

/// What the shell knows while it follows the services.
struct Follows<'a>(&'a RefCell<Known>);

impl Follows<'_> {
    /// Waits until it has come to this.
    async fn until(&self, is: impl Fn(&Known) -> bool) -> Known {
        while !is(&self.0.borrow()) {
            Timer::after(Duration::from_millis(5)).await;
        }
        self.0.borrow().clone()
    }

    async fn network(&self, name: &str) -> WifiNetwork {
        let find = |known: &Known| known.network.iter().flat_map(|it| &it.networks).find(|it| it.ssid == name).cloned();
        find(&self.until(|known| find(known).is_some()).await).unwrap()
    }

    /// Until this wireless network is in this state.
    async fn is(&self, name: &str, state: ConnectionState) {
        let is = |it: &WifiNetwork| it.ssid == name && it.state == state;
        self.until(|known| known.network.iter().flat_map(|it| &it.networks).any(is)).await;
    }
}

/// Follows a machine until `test` is done with it.
fn follow(fake: &Fake, test: impl AsyncFnOnce(&Machine, Follows)) {
    block_on(async {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let machine = Machine::new(fake.switches(), Some(bus));
        let known = RefCell::new(Known::default());
        let hears = async {
            machine.follow(|told| known.borrow_mut().hear(told)).await;
            panic!("the bus has ended");
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it did not come to that: {:?}", known.borrow());
        };
        future::or(test(&machine, Follows(&known)), future::or(hears, late)).await;
    });
}

#[test]
fn a_machine_without_anything_has_nothing() {
    let fake = Fake::start();
    follow(&fake, async |_, follows| {
        let known = follows.until(|known| known.network.is_some()).await;
        assert_eq!((known.battery, known.keys, &known.tunnels, known.radios.any()), (None, None, &vec![], false));
        assert!(!known.bluetooth.exists && known.profiles.is_none());
        assert_eq!(known.network.map(|network| (network.devices.len(), network.networks.len())), Some((0, 0)));
    });
}

#[test]
fn a_battery_says_how_long_it_lasts_to_the_minute() {
    let fake = Fake::start();
    fake.battery(79.6, 2, 130);
    follow(&fake, async |_, follows| {
        let minutes = |minutes: u64| Some(Duration::from_secs(minutes * 60));
        let is = async |charge, flow| {
            follows.until(|known| known.battery == Some(Battery { charge, flow })).await;
        };
        is(80, Flow::Out(minutes(130))).await;
        fake.battery(80., 1, 45);
        is(80, Flow::In(minutes(45))).await;
        fake.battery(80., 5, 0);
        is(80, Flow::Rests).await;
        fake.battery(100., 4, 0);
        is(100, Flow::Full).await;
    });
}

#[test]
fn the_keys_are_as_bright_as_they_are_made() {
    let fake = Fake::start();
    fake.keys(3, 22);
    follow(&fake, async |machine, follows| {
        let is = async |now| {
            follows.until(|known| known.keys == Some(Keys { now, most: 22 })).await;
        };
        is(3).await;
        machine.run(Ask::Keys(9)).await.unwrap();
        is(9).await;
        assert_eq!(fake.next(), "keys 9");
        // A key that the firmware takes for itself.
        fake.keys(0, 22);
        is(0).await;
    });
    let steps = |now, most| [true, false].map(|up| Keys { now, most }.step(up));
    assert_eq!((steps(1, 2), steps(0, 2), steps(98, 100)), ([2, 0], [1, 0], [100, 93]));
}

#[test]
fn the_power_profile_is_the_one_that_is_chosen() {
    let fake = Fake::start();
    fake.profiles("balanced", &["power-saver", "balanced"]);
    follow(&fake, async |machine, follows| {
        let active = |known: &Known| known.profiles.as_ref().map(|profiles| profiles.active);
        let known = follows.until(|known| active(known) == Some(Profile::Balanced)).await;
        assert_eq!(known.profiles.unwrap().available, [Profile::PowerSaver, Profile::Balanced]);
        machine.run(Ask::Profile(Profile::PowerSaver)).await.unwrap();
        follows.until(|known| active(known) == Some(Profile::PowerSaver)).await;
        assert_eq!(fake.next(), "ActiveProfile power-saver");
    });
}

#[test]
fn a_network_is_joined_with_its_password_and_left() {
    let fake = Fake::start();
    fake.wifi();
    fake.network("Harbour", 80, 0x100, false);
    follow(&fake, async |machine, follows| {
        let harbour = follows.network("Harbour").await;
        assert!(harbour.security.is_secured() && !harbour.known);
        assert_eq!(machine.run(Ask::Join(harbour.clone(), None)).await, Err(Failure::Password));
        assert_eq!(fake.asked(), Vec::<String>::new());
        fake.joins(Joins::Fails(NO_SECRETS));
        let wrong = Ask::Join(harbour.clone(), Some("not the word".to_owned().into()));
        assert_eq!(machine.run(wrong).await, Err(Failure::WrongPassword));
        assert_eq!(fake.next(), "join Harbour not the word");
        follows.is("Harbour", ConnectionState::Disconnected).await;
        fake.joins(Joins::Works);
        assert_eq!(machine.run(Ask::Join(harbour, Some("lighthouse".to_owned().into()))).await, Ok(None));
        assert_eq!(fake.next(), "join Harbour lighthouse");
        follows.is("Harbour", ConnectionState::Connected).await;
        let harbour = follows.network("Harbour").await;
        assert!(harbour.known, "what was joined is kept");
        machine.run(Ask::Leave(harbour)).await.unwrap();
        assert_eq!(fake.next(), "leave Harbour");
        follows.is("Harbour", ConnectionState::Disconnected).await;
    });
}

#[test]
fn a_network_that_needs_no_password_is_not_asked_for_one() {
    let fake = Fake::start();
    fake.wifi();
    fake.network("Ferry", 40, 0, false);
    fake.network("Home", 60, 0x100, true);
    fake.network("Office", 60, 0x200, false);
    follow(&fake, async |machine, follows| {
        for name in ["Ferry", "Home"] {
            assert_eq!(machine.run(Ask::Join(follows.network(name).await, None)).await, Ok(None), "{name}");
            assert_eq!(fake.next(), format!("join {name}"));
            follows.is(name, ConnectionState::Connected).await;
        }
        let office = follows.network("Office").await;
        assert_eq!(machine.run(Ask::Join(office.clone(), None)).await, Err(Failure::Enterprise));
        fake.joins(Joins::Fails(NO_ADDRESS));
        let home = follows.network("Home").await;
        assert_eq!(machine.run(Ask::Join(home, None)).await, Err(Failure::Other));
        assert_eq!(fake.asked(), ["join Home"]);
    });
}

#[test]
fn the_wireless_network_is_turned_off_and_looks_for_others() {
    let fake = Fake::start();
    fake.wifi();
    follow(&fake, async |machine, follows| {
        let is_on = |known: &Known| known.network.as_ref().map(|network| network.wifi_enabled);
        follows.until(|known| is_on(known) == Some(true)).await;
        machine.run(Ask::Scan).await.unwrap();
        machine.run(Ask::Wifi(false)).await.unwrap();
        follows.until(|known| is_on(known) == Some(false)).await;
        assert_eq!([fake.next(), fake.next()], ["scan", "WirelessEnabled false"]);
    });
}

#[test]
fn a_cable_and_a_private_network_are_used_and_not() {
    let fake = Fake::start();
    fake.wired(30);
    fake.tunnel("Work");
    fake.tunnel("Archive");
    // A wireless network is no tunnel.
    fake.network("Home", 60, 0x100, true);
    follow(&fake, async |machine, follows| {
        let known = follows.until(|known| known.tunnels.len() == 2 && known.network.is_some()).await;
        let names: Vec<_> = known.tunnels.iter().map(|tunnel| &*tunnel.name).collect();
        assert_eq!(names, ["Archive", "Work"]);
        let work = |known: &Known| known.tunnels[1].state;
        machine.run(Ask::Tunnel(known.tunnels[1].clone(), true)).await.unwrap();
        let known = follows.until(|known| work(known) == ConnectionState::Connected).await;
        machine.run(Ask::Tunnel(known.tunnels[1].clone(), false)).await.unwrap();
        follows.until(|known| work(known) == ConnectionState::Disconnected).await;
        assert_eq!([fake.next(), fake.next()], ["join Work", "leave Work"]);
        let cable = |known: &Known| known.network.as_ref().map(|network| network.devices[0].state);
        machine.run(Ask::Wired("eth0".into(), true)).await.unwrap();
        follows.until(|known| cable(known) == Some(ConnectionState::Connected)).await;
        machine.run(Ask::Wired("eth0".into(), false)).await.unwrap();
        follows.until(|known| cable(known) == Some(ConnectionState::Disconnected)).await;
    });
}

#[test]
fn bluetooth_shows_what_is_paired_and_connects_it() {
    let fake = Fake::start();
    fake.bluetooth(false);
    fake.device(1, "Mouse", "input-mouse", false, None);
    fake.device(2, "Earbuds", "audio-headset", false, Some(60));
    follow(&fake, async |machine, follows| {
        let known = follows.until(|known| known.bluetooth.devices.len() == 2).await;
        assert!(known.bluetooth.exists && !known.bluetooth.is_on);
        assert_eq!(known.bluetooth.devices[0].label(), "Earbuds");
        machine.run(Ask::Bluetooth(true)).await.unwrap();
        follows.until(|known| known.bluetooth.is_on && !known.bluetooth.turns).await;
        let mouse = known.bluetooth.devices[1].clone();
        machine.run(Ask::Device(mouse.clone(), true)).await.unwrap();
        let known = follows.until(|known| known.bluetooth.devices[0].connected).await;
        assert_eq!(known.bluetooth.devices[0].label(), "Mouse", "those in use are first");
        machine.run(Ask::Device(mouse, false)).await.unwrap();
        follows.until(|known| !known.bluetooth.devices.iter().any(|device| device.connected)).await;
        assert_eq!([fake.next(), fake.next(), fake.next()], ["Powered true", "connect Mouse", "disconnect Mouse"]);
        // Nobody shows how near it is, which changes all the time.
        assert!(known.bluetooth.devices.iter().all(|device| device.rssi.is_none()));
    });
}

#[test]
fn airplane_mode_is_every_radio_off() {
    let fake = Fake::start();
    fake.radio(0, 1, false, false);
    fake.radio(1, 2, true, false);
    follow(&fake, async |_, follows| {
        let known = follows.until(|known| known.radios.any()).await;
        assert!(!known.radios.are_off(), "one of them sends");
        fake.radio(0, 1, true, false);
        let known = follows.until(|known| known.radios.are_off()).await;
        assert!(!known.radios.are_held_off());
        fake.radio(0, 1, false, true);
        fake.radio(1, 2, false, true);
        follows.until(|known| known.radios.are_held_off()).await;
    });
}

#[test]
fn the_kernel_is_asked_for_all_radios_at_once() {
    let file = tempfile::NamedTempFile::new().unwrap();
    // One that is written to as the kernel's is, from its beginning each time.
    file.as_file().write_all(&[9; 8]).unwrap();
    let fake = Fake::start();
    block_on(async {
        let bus = Builder::address(&*fake.address).unwrap().build().await.unwrap();
        let machine = Machine::new(file.path().into(), Some(bus));
        machine.run(Ask::Airplane(true)).await.unwrap();
        assert_eq!(std::fs::read(file.path()).unwrap(), [0, 0, 0, 0, 0, 3, 1, 0]);
        machine.run(Ask::Airplane(false)).await.unwrap();
        assert_eq!(std::fs::read(file.path()).unwrap(), [0, 0, 0, 0, 0, 3, 0, 0]);
        // An adapter that the kernel holds off does not come on by itself. There is none here to ask after that.
        machine.run(Ask::Bluetooth(true)).await.ok();
        let released = [0, 0, 0, 0, 2, 3, 0, 0];
        assert_eq!(std::fs::read(file.path()).unwrap(), released);
        file.as_file().write_all_at(&[9; 8], 0).unwrap();
        machine.run(Ask::Bluetooth(false)).await.ok();
        assert_eq!(std::fs::read(file.path()).unwrap(), [9; 8]);
    });
}

#[test]
fn the_end_of_the_day_names_who_holds_it_up() {
    let fake = Fake::start();
    let updates = ["shutdown", "Software", "installs updates", "block"];
    let waits = ["sleep:shutdown", "Modem", "says goodbye", "delay"];
    fake.ends(
        ["yes", "challenge", "na"],
        &[updates, waits, ["handle-lid-switch", "Desktop", "does it itself", "block"]],
    );
    follow(&fake, async |machine, _| {
        let mut known = Known::default();
        machine.run(Ask::Able).await.unwrap().into_iter().for_each(|told| known.hear(told));
        assert_eq!(known.able, Able { suspend: Some(vec![]), restart: true, power_off: false });
        machine.run(Ask::Suspend).await.unwrap();
        assert_eq!(fake.next(), "suspend");
        let updates = Blocker { who: "Software".into(), why: "installs updates".into() };
        assert_eq!(machine.blockers(End::LogOut).await, []);
        assert_eq!(machine.blockers(End::PowerOff).await, std::slice::from_ref(&updates));
        // One app twice with the same, one with something else, and one that only keeps the machine awake.
        let letter = ("org.gnome.TextEditor", "a letter is not saved", 1);
        fake.busy(Some(&[letter, letter, ("disc", "writes a disc", 1 | 4), ("player", "a film", 8)]));
        let blocker = |who: &str, why: &str| Blocker { who: who.into(), why: why.into() };
        let apps = [blocker(letter.0, letter.1), blocker("disc", "writes a disc")];
        assert_eq!(machine.blockers(End::LogOut).await, apps);
        assert_eq!(machine.blockers(End::Restart).await, [&apps[..], std::slice::from_ref(&updates)].concat());
        // One that does not say who it is would lose something all the same.
        fake.busy(Some(&[(SILENT, "", 1)]));
        assert_eq!(machine.blockers(End::LogOut).await, [Blocker::default()]);
        fake.busy(Some(&[letter, (SILENT, "", 1)]));
        assert_eq!(machine.blockers(End::LogOut).await, [apps[0].clone(), Blocker::default()]);
        // Nobody waits for good for one that does not answer, and the others are heard all the same.
        fake.busy(None);
        let begin = Instant::now();
        assert_eq!(machine.blockers(End::Restart).await, [updates]);
        assert!(begin.elapsed() < Duration::from_secs(10), "{:?}", begin.elapsed());
    });
}

#[test]
fn a_machine_that_can_not_sleep_does_not_offer_it_and_one_that_is_held_awake_says_by_whom() {
    let fake = Fake::start();
    let copy = ["sleep", "Files", "copies a folder", "block"];
    follow(&fake, async |machine, _| {
        for (can, suspend) in
            [("yes", Some(vec![Blocker { who: "Files".into(), why: "copies a folder".into() }])), ("na", None)]
        {
            fake.ends([can, "no", "yes"], &[copy]);
            let able = Able { suspend, restart: false, power_off: true };
            assert!(machine.run(Ask::Able).await.unwrap() == Some(Told::Able(able)), "{can}");
        }
    });
}

/// What is written into a log.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_log_says_nothing_of_where_somebody_is() {
    let written = Written::default();
    let log = written.clone();
    tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || log.clone()).init();
    let fake = Fake::start();
    fake.wifi();
    fake.network("Harbour", 80, 0x100, false);
    fake.bluetooth(true);
    fake.device(1, "Earbuds", "audio-headset", false, None);
    follow(&fake, async |machine, follows| {
        let harbour = follows.network("Harbour").await;
        fake.joins(Joins::Fails(NO_ADDRESS));
        let ask = Ask::Join(harbour.clone(), Some("lighthouse".to_owned().into()));
        assert_eq!(machine.run(ask).await, Err(Failure::Other));
        let known = follows.until(|known| !known.bluetooth.devices.is_empty()).await;
        let device = known.bluetooth.devices[0].clone();
        machine.run(Ask::Device(device, true)).await.unwrap();
    });
    let written = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
    let ours = || written.lines().filter(|line| line.contains("dwerg") || line.contains("fs_"));
    assert!(ours().any(|line| line.contains("not joined")), "{written}");
    for private in ["Harbour", "lighthouse", "Earbuds", "AA:BB", "AA_BB"] {
        assert!(!ours().any(|line| line.contains(private)), "{private}");
    }
}

#[test]
fn what_is_not_done_is_taken_back_and_the_rest_is_on_its_way_still() {
    let fake = Fake::start();
    fake.bluetooth(true);
    fake.profiles("balanced", &["balanced", "performance"]);
    follow(&fake, async |_, follows| {
        let is_known = |known: &Known| known.network.is_some() && known.bluetooth.is_on && known.profiles.is_some();
        let told = follows.until(is_known).await;
        let asks = [Ask::Wifi(false), Ask::Bluetooth(false), Ask::Profile(Profile::Performance), Ask::Airplane(true)];
        let mut known = told.clone();
        asks.iter().for_each(|ask| known.expect(ask));
        let before = known.clone();
        known.give_up(&Ask::Scan, &told);
        assert_eq!(known, before);
        for (number, ask) in asks.iter().enumerate() {
            known.give_up(ask, &told);
            let mut rest = told.clone();
            asks[number + 1..].iter().for_each(|ask| rest.expect(ask));
            assert_eq!(known, rest);
        }
    });
}
