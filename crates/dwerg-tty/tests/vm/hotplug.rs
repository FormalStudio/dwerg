//! Displays that come and go, beside one that stays.

use std::time::Duration;

use dwerg_test::budget;

use crate::{
    seat::{Awake, Flips, Painter, Seat},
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
fn a_thousand_hotplugs_leave_no_framebuffer() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let mut counts = Vec::new();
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
        }
    }
    eprintln!("{counts:?} framebuffers, every hundred times");
    // Those of two displays: four buffers of its own for each, at most, and the console's.
    assert!(counts.iter().all(|count| *count <= 9), "{counts:?}");
}
