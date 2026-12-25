//! What the settings say of single displays, while another one stays.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::budget;

use crate::{
    power::pipes,
    seat::{Awake, Flips, OTHER, OURS, Painter, Seat, moves, switch, until},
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

/// How often a display was lit so far.
fn lit(seat: &Seat) -> usize {
    seat.displays()["steps"].as_array().unwrap().iter().filter(|step| step["what"] == "link").count()
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_mirror_goes_on_in_its_mode_and_comes_back_as_one() {
    let card = Card::new(2, &[]);
    let name = &card.connectors()[1];
    let seat = Seat::start(&card, "");
    seat.lit(2);
    seat.act(&Command::Hasten { times: 20 });
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    let before = lit(&seat);
    for _ in 0..5 {
        say(&seat, name, "use = 'mirror'");
        seat.lit(1);
        moves(&seat, &[1, 2]);
        say(&seat, name, "");
        seat.lit(2);
    }
    assert_eq!(lit(&seat), before, "no mode is set for it");
    say(&seat, name, "use = 'mirror'");
    seat.lit(1);
    card.plug(1, false);
    until("its pipe is off", || (pipes(&card).iter().filter(|on| **on).count() == 1).then_some(()));
    card.plug(1, true);
    moves(&seat, &[1, 2]);
    assert_eq!(seat.report().outputs.len(), 1);
    // Another terminal, and the lock on both.
    switch(OTHER);
    switch(OURS);
    moves(&seat, &[1, 2]);
    seat.act(&Command::LockProgram(vec!["true".into()]));
    seat.act(&Command::Lock(true));
    until("both show the lock", || (seat.report().locked == (true, true)).then_some(()));
    painter.end();
}

/// Tries a set of displays, and says whether it is in force, or could be.
fn is_tried(seat: &Seat, toml: &str, test: bool) -> bool {
    let before = seat.report().decided.len();
    seat.act(&Command::TryDisplays { toml: toml.into(), test });
    until("it is decided", || seat.report().decided.get(before).map(Result::is_ok))
}

/// The size of each display that is lit.
fn sizes(seat: &Seat) -> Vec<(i32, i32)> {
    let offers = seat.report().offers.into_iter();
    offers.filter_map(|offer| offer.modes.get(offer.mode?).map(|mode| (mode.0, mode.1))).collect()
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_set_that_is_refused_leaves_every_display_as_it_was() {
    let card = Card::new(2, &[]);
    let [one, two] = [0, 1].map(|at| format!("[[display]]\nconnector = '{}'\n", card.connectors()[at]));
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=refuse=800x600,doubt=640x480"], &[]);
    seat.lit(2);
    let best = sizes(&seat);
    assert_eq!(best.len(), 2);
    let before = lit(&seat);
    let other = format!("{one}mode = '1280x720'\n{two}");
    // The driver is asked, and nothing changes for that.
    assert!(is_tried(&seat, &format!("{other}mode = '800x600'"), true));
    assert!(!is_tried(&seat, &format!("{other}mode = '640x480'"), true));
    assert!(!is_tried(&seat, &format!("{other}mode = '640x480'"), false));
    assert_eq!((sizes(&seat), lit(&seat)), (best.clone(), before), "none was lit anew");
    // This one passes the test and is refused when it is set.
    assert!(!is_tried(&seat, &format!("{other}mode = '800x600'"), false));
    until("both are as before", || (sizes(&seat) == best).then_some(()));
    assert!(is_tried(&seat, &format!("{other}use = 'off'"), false));
    assert_eq!(sizes(&seat), [(1280, 720)]);
    assert_eq!(seat.report().offers.len(), 2, "the other one is still offered");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_was_never_lit_is_offered_and_can_be_tried() {
    let card = Card::new(2, &[]);
    let name = &card.connectors()[1];
    let off = format!("[[display]]\nconnector = '{name}'\nuse = 'off'");
    card.plug(1, false);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Command::Settings { toml: off.clone() });
    card.plug(1, true);
    let offers = until("both are offered", || Some(seat.report().offers).filter(|offers| offers.len() == 2));
    assert_eq!(offers.iter().filter(|offer| offer.mode.is_none() && offer.modes.len() > 1).count(), 1);
    assert!(is_tried(&seat, &off.replace("off", "extend"), false));
    seat.lit(2);
}
