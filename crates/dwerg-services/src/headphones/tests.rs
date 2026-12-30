#![allow(clippy::unwrap_used, reason = "a missing bus fails the test")]
use super::*;
use async_io::{Timer, block_on};
use std::time::Duration;
use zbus::connection::Builder;

mod replay;

#[test]
fn the_packaged_monitor_leaves_fast_pair_and_telephony_to_their_owners() {
    let service = include_str!("../../../../packaging/system/bluetooth.conf");
    let commands = service.lines().filter_map(|line| line.strip_prefix("ExecStart=")).collect::<Vec<_>>();
    let plugins = "fastpair,hfp,asha,vcp,mcp,csip,tmap,gmap,bap,bass,micp,rap,admin";
    let start = format!("/usr/lib/bluetooth/bluetoothd --experimental --noplugin={plugins}");
    assert_eq!(commands, ["", &start]);
}

#[test]
fn disconnected_and_unpaired_devices_start_no_accessory_channel() {
    use crate::machine::bluetooth::Device;
    let device = Device {
        paired: true,
        connected: true,
        path: "/dev1".into(),
        address: "01:02:03:04:05:06".parse().unwrap(),
        ..Default::default()
    };
    let list = Bluetooth {
        devices: vec![
            Device { path: "/dev2".into(), paired: false, ..device.clone() },
            Device { path: "/dev3".into(), connected: false, ..device.clone() },
            device,
        ],
        ..Default::default()
    };
    assert_eq!(connected(&list), Devices::from([("/dev1".into(), "01:02:03:04:05:06".into())]));
}

pub(super) fn private_bus(test: impl AsyncFnOnce(&str)) {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    #[allow(clippy::disallowed_methods, reason = "private test bus")]
    let child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    struct Guard(std::process::Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Guard(child);
    let mut address = String::new();
    BufReader::new(child.0.stdout.take().unwrap()).read_line(&mut address).unwrap();
    block_on(or(test(address.trim()), async {
        Timer::after(Duration::from_secs(8)).await;
        panic!("no response on the private bus");
    }));
}

#[test]
fn a_new_session_waits_for_the_previous_controller_to_drop() {
    private_bus(async |address| {
        let open = || Builder::address(address).unwrap().build();
        let first = open().await.unwrap();
        claim(&first).await.unwrap();
        let second = open().await.unwrap();
        let next = claim(&second);
        futures_lite::pin!(next);
        assert!(
            or(
                async {
                    next.as_mut().await.unwrap();
                    false
                },
                async {
                    Timer::after(Duration::from_millis(50)).await;
                    true
                }
            )
            .await
        );
        drop(first);
        next.await.unwrap();
    });
}

#[test]
fn settings_hears_the_active_desktop_and_uses_its_channel_across_handover() {
    use crate::machine::{Ask, Machine, Told};

    private_bus(async |address| {
        let open = || Builder::address(address).unwrap().build();
        let switches = tempfile::tempdir().unwrap();
        let settings = Machine::new(switches.path().into(), Some(open().await.unwrap()));
        let (tx, rx) = async_channel::unbounded();
        let available = std::cell::Cell::new(false);
        let listen = settings.follow(|told| {
            if let Told::HeadphoneMonitor(active) = &told {
                available.set(*active);
            }
            if let Told::Headphones(items) = told {
                tx.try_send(items).unwrap();
            }
        });
        let check = async {
            assert!(rx.recv().await.unwrap().is_empty());
            for percent in [77, 44] {
                let owner = open().await.unwrap();
                let server = bridge::Server::start(&owner).await.unwrap();
                let control = Control::default();
                let (commands, modes) = async_channel::bounded(1);
                let (retry, again) = async_channel::bounded(1);
                let (send, changes) = async_channel::bounded(1);
                let path = "/org/bluez/hci0/dev_1".to_owned();
                let advanced = Advanced { adaptive: Some(12), ..Advanced::default() };
                control.commands.borrow_mut().insert(path.clone(), (commands, advanced));
                control.retries.borrow_mut().insert(path.clone(), retry);
                let run = async {
                    let mut device = Headset {
                        model: "airpods_pro_2".into(),
                        advanced,
                        path: path.clone(),
                        left: Some(Level { percent, charging: false }),
                        mode: Some(Noise::Off),
                        modes: vec![Noise::Off, Noise::Cancelling],
                        ..Default::default()
                    };
                    send.send((vec![device.clone()], true)).await.unwrap();
                    let devices = loop {
                        let found = rx.recv().await.unwrap();
                        if !found.is_empty() {
                            break found;
                        }
                    };
                    assert_eq!(devices, [device.clone()]);
                    assert!(available.get());
                    assert!(settings.run(Ask::Noise(path.clone(), Noise::Adaptive)).await.is_err());
                    settings.run(Ask::Noise(path.clone(), Noise::Cancelling)).await.unwrap();
                    assert_eq!(modes.recv().await.unwrap(), Command::Noise(Noise::Cancelling));
                    for setting in [Setting::Adaptive(101), Setting::OneBud(true)] {
                        assert!(settings.run(Ask::HeadphoneSetting(path.clone(), setting)).await.is_err());
                    }
                    let level = Setting::Adaptive(80);
                    settings.run(Ask::HeadphoneSetting(path.clone(), level)).await.unwrap();
                    assert_eq!(modes.recv().await.unwrap(), Command::Setting(level));
                    // Even before Settings receives the pending state, a second write cannot
                    // replace this one.
                    assert!(settings.run(Ask::HeadphoneSetting(path.clone(), level)).await.is_err());
                    settings.run(Ask::RetryHeadphones).await.unwrap();
                    again.recv().await.unwrap();
                    device.mode = Some(Noise::Cancelling);
                    send.send((vec![device.clone()], true)).await.unwrap();
                    loop {
                        if rx.recv().await.unwrap() == [device.clone()] {
                            break;
                        }
                    }
                };
                or(run, server.serve(&owner, &control, changes)).await;
                drop(owner);
                assert!(rx.recv().await.unwrap().is_empty());
                assert!(!available.get());
                assert!(settings.run(Ask::Noise(path, Noise::Off)).await.is_err());
            }
        };
        or(check, listen).await;
    });
}
