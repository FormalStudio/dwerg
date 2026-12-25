//! Displays that come and go, beside one that stays.

use std::time::Duration;

use dwerg_test::{Client, Role, budget};
use smithay::reexports::drm::control::Device as _;

use crate::{
    seat::{Awake, Flips, Painter, Seat, run, until},
    vkms::Card,
};

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_comes_and_goes_takes_no_frame_from_the_one_that_stays() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    std::thread::sleep(Duration::from_millis(500));
    let missed = Flips::missed(1, || {
        for _ in 0..10 {
            card.plug(1, false);
            seat.lit(1);
            std::thread::sleep(Duration::from_millis(50));
            card.plug(1, true);
            seat.lit(2);
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    painter.end();
    budget!("display", "missed-beside-a-hotplug", missed);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_thousand_hotplugs_leave_nothing_in_the_kernel() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let device = card.open();
    // The kernel gives a new object the lowest number that is free.
    let free = || {
        let blob = device.create_property_blob(&0_u32).unwrap().into();
        device.destroy_property_blob(blob).unwrap();
        blob
    };
    let (mut counts, mut numbers) = (Vec::new(), Vec::new());
    for n in 0..1000 {
        card.plug(1, false);
        // Not every time is what comes next waited for, so that a cable is also pulled in the middle of a step.
        if n % 4 != 0 {
            seat.lit(1);
        }
        card.plug(1, true);
        if n % 3 != 0 {
            seat.lit(2);
        }
        if n % 100 == 99 {
            seat.lit(2);
            counts.push(card.framebuffers());
            numbers.push(free());
        }
    }
    eprintln!("{counts:?} framebuffers and {numbers:?} the lowest free number, every hundred times");
    // Those of two displays: four buffers of its own for each, at most, and the console's.
    assert!(counts.iter().all(|count| *count <= 9), "{counts:?}");
    assert!(numbers.iter().all(|number| *number <= numbers[0] + 20), "{numbers:?}");
}

/// The kernel finds that the link of the display does not hold, and the mode is set again.
fn fail_the_link(seat: &Seat, card: &Card) {
    let bad = seat.file("bad-link");
    std::fs::write(&bad, "").unwrap();
    run("udevadm", &["trigger", "--action=change", &format!("/sys/class/drm/card{}", card.number)]);
    until("the mode is set again", || (!bad.exists()).then_some(()));
}

fn frames(seat: &Seat, card: &Card) -> u64 {
    seat.displays()["displays"][&card.connectors()[0]]["frames"].as_u64().unwrap()
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn what_moves_goes_on_after_a_link_has_failed() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=link=bad-link"], &[]);
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    for time in 1..=5 {
        std::thread::sleep(Duration::from_millis(300));
        fail_the_link(&seat, &card);
        std::thread::sleep(Duration::from_millis(500));
        let before = frames(&seat, &card);
        std::thread::sleep(Duration::from_millis(500));
        let more = frames(&seat, &card) - before;
        assert!(more > 5, "{more} frames in half a second, after the link has failed {time} times");
    }
    painter.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_still_picture_is_back_after_a_link_has_failed() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=link=bad-link"], &[]);
    seat.lit(1);
    let mut shell = seat.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff20_4080);
    std::thread::sleep(Duration::from_millis(500));
    for _ in 0..3 {
        let before = frames(&seat, &card);
        fail_the_link(&seat, &card);
        // Until then the display shows what its mode was set with, which is black.
        until("a frame is shown after it", || (frames(&seat, &card) > before).then_some(()));
        std::thread::sleep(Duration::from_millis(300));
    }
}
