//! What the settings say of single displays, while another one stays.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::budget;

use crate::{
    power::pipes,
    seat::{Awake, Flips, Painter, Seat, until},
    vkms::Card,
};

fn say(seat: &Seat, name: &str, what: &str) {
    seat.act(&Command::Settings { toml: format!("[[display]]\nconnector = '{name}'\n{what}") });
}

/// Waits until a display is lit in a mode of this size.
fn is_in(seat: &Seat, name: &str, size: &str) {
    until(&format!("{name} is in {size}"), || {
        let said = seat.displays();
        let mode = said["displays"][name]["mode"].as_str()?.to_owned();
        (mode.starts_with(size) && seat.report().outputs.len() == 2).then_some(())
    });
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_gets_another_mode_and_takes_no_frame_from_the_one_that_stays() {
    let card = Card::new(2, &[]);
    let name = &card.connectors()[1];
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    std::thread::sleep(Duration::from_millis(500));
    let missed = Flips::missed(1, || {
        for size in ["800x600", "1024x768", "640x480"] {
            seat.act(&Command::Reset);
            say(&seat, name, &format!("mode = '{size}'"));
            is_in(&seat, name, size);
            std::thread::sleep(Duration::from_millis(300));
        }
    });
    painter.end();
    budget!("display", "missed-beside-a-hotplug", missed);
    say(&seat, name, "");
    is_in(&seat, name, "1024x768");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_mode_of_the_settings_that_the_driver_refuses_gives_way_to_the_best() {
    let card = Card::new(2, &[]);
    let name = &card.connectors()[1];
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=refuse=800x600"], &[]);
    seat.lit(2);
    say(&seat, name, "mode = '800x600'");
    let refused = |seat: &Seat| {
        let said = seat.displays();
        let steps = said["steps"].as_array().unwrap();
        steps.iter().filter(|step| step["error"].as_str().is_some_and(|error| error.contains("800x600"))).count()
    };
    until("it is refused", || (refused(&seat) > 0).then_some(()));
    is_in(&seat, name, "1024x768");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(refused(&seat), 1, "it is not tried again");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_is_not_used_has_no_pipe_unless_it_is_the_only_one() {
    let card = Card::new(2, &[]);
    let name = &card.connectors()[1];
    let seat = Seat::start(&card, "");
    seat.lit(2);
    say(&seat, name, "use = 'off'");
    seat.lit(1);
    until("its pipe is off", || (pipes(&card).iter().filter(|on| **on).count() == 1).then_some(()));
    card.plug(0, false);
    until("the other one is lit", || {
        let outputs = seat.report().outputs;
        (outputs.len() == 1 && outputs[0].number == 2).then_some(())
    });
    card.plug(0, true);
    until("and dark again", || {
        let outputs = seat.report().outputs;
        (outputs.len() == 1 && outputs[0].number == 1).then_some(())
    });
    say(&seat, name, "");
    seat.lit(2);
}
