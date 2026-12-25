//! Displays that are switched off while they stay plugged in.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Client, Role, budget};

use crate::{
    seat::{Awake, Flips, OTHER, OURS, Painter, Seat, frames, moves, run, switch, terminal, until},
    vkms::Card,
};

/// Whether each pipe is on, in their order, as the kernel says.
pub fn pipes(card: &Card) -> Vec<bool> {
    card.state().lines().filter_map(|line| line.trim().strip_prefix("active=")).map(|on| on == "1").collect()
}

fn wait_for(card: &Card, on: &[bool]) {
    until(&format!("the pipes that are on are {on:?}"), || (pipes(card) == on).then_some(()));
}

/// Waits a while, in which the pipes stay as they are.
fn stay(card: &Card, on: &[bool]) {
    for _ in 0..50 {
        assert_eq!(pipes(card), on);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_is_switched_off_has_no_pipe_and_the_other_goes_on() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let painters = [0, 1].map(|output| Painter::start(&seat, output));
    let _awake = Awake::start();
    moves(&seat, &[1, 2]);
    let missed = Flips::missed(1, || {
        for _ in 0..10 {
            seat.act(&Command::Power { output: 2, on: false });
            wait_for(&card, &[true, false]);
            assert_eq!(card.planes(), 1, "the kernel still has a picture for it");
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(seat.report().outputs.len(), 2, "its windows would move");
            seat.act(&Command::Power { output: 2, on: true });
            moves(&seat, &[2]);
        }
    });
    painters.into_iter().for_each(Painter::end);
    budget!("display", "missed-beside-a-hotplug", missed);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_still_picture_is_drawn_anew_when_a_display_is_on_again() {
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let mut shell = seat.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff20_4080);
    std::thread::sleep(Duration::from_millis(500));
    for _ in 0..3 {
        seat.act(&Command::Power { output: 1, on: false });
        wait_for(&card, &[false]);
        let before = frames(&seat, &card);
        shell.fill(&panel, 0xff80_4020);
        stay(&card, &[false]);
        assert_eq!(frames(&seat, &card), before, "a display that is off is given frames");
        seat.act(&Command::Power { output: 1, on: true });
        until("a frame is shown on it", || (frames(&seat, &card) > before).then_some(()));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_last_wish_counts() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=slow=100"], &[]);
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    for wait in 0..12 {
        for on in [false, true, false, wait % 2 == 0] {
            seat.act(&Command::Power { output: 1, on });
            std::thread::sleep(Duration::from_millis(wait * 17 % 60));
        }
        wait_for(&card, &[wait % 2 == 0]);
        // What it is in the middle of comes to its end.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(pipes(&card), [wait % 2 == 0]);
    }
    seat.act(&Command::Power { output: 1, on: true });
    moves(&seat, &[1]);
    painter.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_comes_while_the_screens_are_off_stays_dark() {
    let card = Card::new(2, &[]);
    card.plug(1, false);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Command::PowerNew(false));
    seat.act(&Command::Power { output: 1, on: false });
    wait_for(&card, &[false, false]);
    card.plug(1, true);
    seat.lit(2);
    stay(&card, &[false, false]);
    // As a monitor does that sleeps, and here there is no other one for a moment. It is still an output for as long.
    for (display, connected) in [(1, false), (0, false), (0, true), (1, true)] {
        card.plug(display, connected);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(seat.report().outputs.len(), 2);
    }
    stay(&card, &[false, false]);
    seat.act(&Command::PowerNew(true));
    for output in [1, 2] {
        seat.act(&Command::Power { output, on: true });
    }
    wait_for(&card, &[true, true]);
    let painters = [0, 1].map(|output| Painter::start(&seat, output));
    moves(&seat, &[1, 2]);
    painters.into_iter().for_each(Painter::end);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_stays_off_when_its_terminal_is_back() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let painter = Painter::start(&seat, 0);
    seat.act(&Command::Power { output: 2, on: false });
    wait_for(&card, &[true, false]);
    for _ in 0..3 {
        switch(OTHER);
        switch(OURS);
        moves(&seat, &[1]);
        stay(&card, &[true, false]);
    }
    // In the middle of whatever step it takes.
    for wait in 0..20 {
        seat.act(&Command::Power { output: 2, on: wait % 2 == 0 });
        run("chvt", &[&OTHER.to_string()]);
        std::thread::sleep(Duration::from_millis(wait * 7 % 40));
        run("chvt", &[&OURS.to_string()]);
        std::thread::sleep(Duration::from_millis(wait * 11 % 60));
    }
    until("the terminal is back", || (terminal() == OURS).then_some(()));
    wait_for(&card, &[true, false]);
    moves(&seat, &[1]);
    painter.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_the_driver_does_not_switch_off_goes_on() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=refuse=off"], &[]);
    seat.lit(1);
    let painter = Painter::start(&seat, 0);
    seat.act(&Command::Power { output: 1, on: false });
    std::thread::sleep(Duration::from_millis(500));
    moves(&seat, &[1]);
    assert_eq!(pipes(&card), [true]);
    painter.end();
}
