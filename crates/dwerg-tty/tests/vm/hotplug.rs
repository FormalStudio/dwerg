//! Displays that come and go, beside one that stays.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Client, Role, budget};
use smithay::reexports::drm::control::Device as _;

use crate::{
    seat::{Awake, Flips, Painter, Seat, frames, run, until},
    vkms::Card,
};

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_comes_and_goes_takes_no_frame_from_the_one_that_stays() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    seat.act(&Command::Hasten { times: 20 });
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    std::thread::sleep(Duration::from_millis(500));
    let missed = Flips::missed(1, || {
        for _ in 0..10 {
            card.plug(1, false);
            seat.until_lit(1);
            std::thread::sleep(Duration::from_millis(50));
            card.plug(1, true);
            seat.until_lit(2);
            std::thread::sleep(Duration::from_millis(50));
        }
        let gaps = &seat.displays()["displays"][&card.connectors()[0]]["timings"]["gaps"];
        eprintln!("the longest times without a new picture, by the compositor's record: {gaps:#}");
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
    seat.act(&Command::Hasten { times: 100 });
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

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn two_thousand_changes_at_any_distance_end_with_all_displays_and_take_no_frame() {
    let card = Card::new(3, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(3);
    // It takes longer than the displays stay on without a hand.
    seat.act(&Command::Settings { toml: "power.screen-off = 0".into() });
    seat.act(&Command::Hasten { times: 10 });
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    std::thread::sleep(Duration::from_millis(500));
    let mut random = 5_u64;
    let mut below = |most: u64| {
        random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (random >> 33) % most
    };
    let mut plugged = [true; 2];
    let (mut done, mut counts) = (0, Vec::new());
    // It is counted in three runs at least.
    let missed = Flips::missed(1, || {
        for _ in 0..if done < 2000 { 670 } else { 100 } {
            done += 1;
            let display = below(2) as usize;
            plugged[display] = !plugged[display];
            card.plug(display + 1, plugged[display]);
            std::thread::sleep(Duration::from_millis(below(300)));
            if done % 200 == 0 {
                for (i, plugged) in plugged.iter_mut().enumerate().filter(|(_, plugged)| !**plugged) {
                    card.plug(i + 1, true);
                    *plugged = true;
                }
                seat.until_lit(3);
                counts.push(card.framebuffers());
            }
        }
    });
    painter.end();
    eprintln!("{counts:?} framebuffers, every two hundred changes, and {missed} of the first display's frames missed");
    // Four buffers of its own for each display, at most, and the console's.
    assert!(counts.iter().all(|count| *count <= 13), "{counts:?}");
    budget!("display", "missed-beside-a-hotplug", missed);
}

/// The kernel finds that the link of the display does not hold, and the mode is set again.
fn fail_the_link(seat: &Seat, card: &Card) {
    let bad = seat.file("bad-link");
    std::fs::write(&bad, "").unwrap();
    run("udevadm", &["trigger", "--action=change", &format!("/sys/class/drm/card{}", card.number)]);
    until("the mode is set again", || (!bad.exists()).then_some(()));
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
