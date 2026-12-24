//! The displays are somebody else's for a while, or gone with their card.

use std::{fs, time::Duration};

use dwerg_comp::scanout::Scanout;

use crate::{
    seat::{Awake, Buffers, Game, OTHER, OURS, Painter, Seat, run, shows_text, terminal, until},
    vkms::{Card, Plane},
};

/// Waits until each of these displays shows new frames.
fn moves(seat: &Seat, outputs: &[u32]) {
    until(&format!("{outputs:?} change"), || {
        seat.act(&dwerg_comp::control::Command::Reset);
        std::thread::sleep(Duration::from_millis(100));
        let report = seat.report();
        let frames =
            |output: &u32| report.frames.iter().filter(|frame| frame.output == *output && frame.changed).count();
        outputs.iter().all(|output| frames(output) >= 3).then_some(())
    });
}

fn switch(to: u32) {
    run("chvt", &[&to.to_string()]);
    until("the other terminal can be seen", || (terminal() == to).then_some(()));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn another_terminal_takes_the_displays_and_gives_them_back() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let [first, second] = [0, 1].map(|output| Painter::start(&seat, output));
    let _awake = Awake::start();
    moves(&seat, &[1, 2]);
    for _ in 0..10 {
        switch(OTHER);
        assert!(shows_text(OTHER));
        switch(OURS);
        moves(&seat, &[1, 2]);
    }
    // In the middle of whatever step it takes.
    for wait in 0..20 {
        run("chvt", &[&OTHER.to_string()]);
        std::thread::sleep(Duration::from_millis(wait * 7 % 40));
        run("chvt", &[&OURS.to_string()]);
        std::thread::sleep(Duration::from_millis(wait * 11 % 60));
    }
    moves(&seat, &[1, 2]);
    second.end();
    switch(OTHER);
    card.plug(1, false);
    switch(OURS);
    seat.lit(1);
    moves(&seat, &[1]);
    switch(OTHER);
    card.plug(1, true);
    switch(OURS);
    seat.lit(2);
    first.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_game_is_scanned_out_again_when_its_terminal_is_back() {
    let card = Card::new(1, &[Plane::Cursor]);
    let seat = Seat::start(&card, &format!("{}=1280x720@60", card.connectors()[0]));
    seat.lit(1);
    let game = Game::start(&seat, &card, (1280, 720), Buffers::Whole);
    let shown = || {
        until("the game is scanned out", || {
            seat.act(&dwerg_comp::control::Command::Reset);
            std::thread::sleep(Duration::from_millis(200));
            let frames = seat.report().frames;
            (frames.len() > 5 && frames.iter().all(|frame| frame.scanout == Scanout::Shown)).then_some(())
        });
    };
    shown();
    for _ in 0..3 {
        switch(OTHER);
        switch(OURS);
        shown();
    }
    game.end();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_displays_are_lit_after_a_sleep() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let painters = [0, 1].map(|output| Painter::start(&seat, output));
    moves(&seat, &[1, 2]);
    // The kernel puts all devices to sleep, waits five seconds, and wakes them again.
    fs::write("/sys/power/pm_test", "devices").unwrap();
    let slept = fs::write("/sys/power/state", "freeze");
    fs::write("/sys/power/pm_test", "none").unwrap();
    slept.unwrap();
    seat.lit(2);
    moves(&seat, &[1, 2]);
    painters.into_iter().for_each(Painter::end);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn without_its_card_it_goes_on_without_displays() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let mut app = seat.connect_as(dwerg_test::Client::Sandboxed);
    app.window("app", (300, 200), 0xff20_4080);
    card.lose();
    seat.lit(0);
    app.window("another", (300, 200), 0xff80_4020);
    assert_eq!(seat.report().outputs.len(), 0);
    let time = || {
        let stat = fs::read_to_string(format!("/proc/{}/stat", Seat::pid().unwrap())).unwrap();
        // User and system time, in hundredths of a second.
        let fields = stat.rsplit(')').next().unwrap().split_whitespace().skip(11).take(2);
        fields.map(|ticks| ticks.parse::<u64>().unwrap()).sum::<u64>()
    };
    let before = time();
    std::thread::sleep(Duration::from_secs(1));
    assert!(time() - before <= 2, "it does not rest without a card");
    seat.end("TERM");
}
