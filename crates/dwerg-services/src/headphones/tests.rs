#![allow(clippy::unwrap_used, reason = "a missing bus fails the test")]
use super::*;
use async_io::{Timer, block_on};
use std::time::Duration;
use zbus::connection::Builder;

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

#[test]
fn a_new_session_waits_for_the_previous_controller_to_drop() {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    #[allow(clippy::disallowed_methods, reason = "private test bus")]
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
    let result = block_on(or(
        async {
            let open = || Builder::address(address.trim()).unwrap().build();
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
            true
        },
        async {
            Timer::after(Duration::from_secs(3)).await;
            false
        },
    ));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(result);
}
