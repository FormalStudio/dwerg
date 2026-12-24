//! What the driver refuses, and what the report says of it.

use std::{os::fd::OwnedFd, time::Duration};

use dwerg_comp::control::Command;
use dwerg_test::budget;
use rustix::process::{Pid, PidfdFlags, PidfdGetfdFlags, pidfd_getfd, pidfd_open};
use smithay::reexports::drm::Device as _;

use crate::{
    seat::{Awake, Flips, Painter, Seat, until},
    vkms::{Card, Device, Plane},
};

/// The card as the compositor has it, with which its right to the displays can be taken away behind its back.
fn theirs(card: &Card) -> Device {
    let pid = Seat::pid().unwrap();
    let mut open = std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten();
    let is_card =
        |path: &std::path::Path| std::fs::read_link(path).is_ok_and(|to| to.as_os_str() == card.path().as_str());
    let number = open.find(|fd| is_card(&fd.path())).unwrap().file_name().to_str().unwrap().parse().unwrap();
    let process = pidfd_open(Pid::from_raw(pid as i32).unwrap(), PidfdFlags::empty()).unwrap();
    let fd: OwnedFd = pidfd_getfd(process, number, PidfdGetfdFlags::empty()).unwrap();
    Device::from(fd)
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn frames_go_on_after_the_driver_has_refused_some() {
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    let frames = || seat.displays()["displays"][&card.connectors()[0]]["frames"].as_u64().unwrap();
    let device = theirs(&card);
    for _ in 0..3 {
        device.release_master_lock().unwrap();
        // What was handed over before is still seen.
        std::thread::sleep(Duration::from_millis(100));
        let before = frames();
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(frames(), before, "nothing can be shown");
        device.acquire_master_lock().unwrap();
        until("frames are seen again", || (frames() > before + 20).then_some(()));
    }
    painter.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_stays_gives_up_its_planes_and_a_new_one_gets_a_lower_mode() {
    let card = Card::new(2, &[Plane::Overlay]);
    card.plug(1, false);
    let names = card.connectors();
    // Larger than anything the driver takes.
    let seat = Seat::start(&card, &format!("{}=9000x9000@10", names[1]));
    seat.lit(1);
    let move_pointer = |x: f64| seat.act(&Command::Pointer { x, y: 100. });
    let on_a_plane = |displays: usize| {
        let mut x = 100.;
        until("the pointer has a plane", || {
            x = if x > 300. { 100. } else { x + 10. };
            move_pointer(x);
            std::thread::sleep(Duration::from_millis(30));
            (card.planes() == displays + 1).then_some(())
        });
    };
    on_a_plane(1);
    card.plug(1, true);
    seat.lit(2);
    let report = seat.displays();
    let steps = report["steps"].as_array().unwrap();
    let of_new: Vec<_> = steps.iter().filter(|step| step["display"] == names[1].as_str()).collect();
    let what: Vec<_> = of_new.iter().map(|step| step["what"].as_str().unwrap()).collect();
    assert_eq!(what, ["probe", "room", "preparation", "link"], "{report:#}");
    assert_ne!(report["displays"][&names[1]]["mode"], "9000x9000@10.000");
    on_a_plane(2);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_report_has_each_step_of_a_change() {
    let card = Card::new(2, &[Plane::Cursor]);
    let names = card.connectors();
    let seat = Seat::start(&card, "");
    seat.lit(2);
    card.plug(1, false);
    seat.lit(1);
    std::thread::sleep(Duration::from_millis(300));
    card.plug(1, true);
    seat.lit(2);
    let report = seat.displays();
    assert_eq!(report["driver"], "vkms");
    assert_eq!(report["realtime"], true);
    let steps = report["steps"].as_array().unwrap();
    let of_second: Vec<_> = steps.iter().filter(|step| step["display"] == names[1].as_str()).collect();
    let what: Vec<_> = of_second.iter().map(|step| step["what"].as_str().unwrap()).collect();
    assert_eq!(what, ["probe", "preparation", "link", "probe", "loss", "preparation", "link"], "{report:#}");
    let loss = of_second[4]["milliseconds"].as_f64().unwrap();
    assert!((300. ..2000.).contains(&loss), "{loss}");
    assert_eq!(report["gaps"].as_array().unwrap().len(), 0, "{report:#}");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_pointer_without_a_plane_is_drawn_in_time() {
    let card = Card::new(1, &[]);
    let names = card.connectors();
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    let missed = Flips::missed(1, || {
        for step in 0..250 {
            seat.act(&Command::Pointer { x: 100. + f64::from(step), y: 200. });
            std::thread::sleep(Duration::from_millis(8));
        }
    });
    painter.end();
    let display = seat.displays()["displays"][&names[0]].clone();
    assert_eq!(display["pointer"].get("Plane"), None, "{display:#}");
    assert!(
        display["pointer"].as_object().unwrap().values().filter_map(|n| n.as_u64()).sum::<u64>() > 100,
        "{display:#}"
    );
    budget!("display", "missed-with-a-drawn-pointer", missed);
}
