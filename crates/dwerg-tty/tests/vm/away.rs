//! The displays are somebody else's for a while, or gone with their card.

use std::{
    fs,
    time::{Duration, Instant},
};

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

pub fn switch(to: u32) {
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
fn without_its_card_the_session_ends_after_a_while() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    let mut app = seat.connect_as(dwerg_test::Client::Sandboxed);
    app.window("app", (300, 200), 0xff20_4080);
    let lost = Instant::now();
    card.lose();
    seat.lit(0);
    app.window("another", (300, 200), 0xff80_4020);
    assert_eq!(seat.report().outputs.len(), 0);
    until("it has ended", || Seat::pid().is_none().then_some(()));
    assert!(lost.elapsed() > Duration::from_secs(8), "{:?}", lost.elapsed());
    let log = until("the end is in the log", || {
        let log = Seat::log();
        let (_, end) = log.rsplit_once("so the session ends")?;
        end.contains("Deactivated").then(|| end.to_owned())
    });
    assert!(log.contains("Deactivated successfully"), "{log}");
}

/// Which of these comes next is by chance, and the same with the same seed.
struct Chance(u64);

impl Chance {
    fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % end
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_stays_is_an_output_through_any_row_of_switches() {
    let card = Card::new(2, &[]);
    // Long enough that a switch often comes in the middle of a step.
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=slow=40"], &[]);
    let first = seat.lit(2).outputs[0].number;
    let painter = Painter::start(&seat, 0);
    let _awake = Awake::start();
    let seed = std::process::id().into();
    let mut chance = Chance(seed);
    let mut plugged = true;
    for step in 0..400 {
        match chance.below(5) {
            0 | 1 => drop(run("chvt", &[&OTHER.to_string()])),
            2 | 3 => drop(run("chvt", &[&OURS.to_string()])),
            _ => {
                plugged = !plugged;
                card.plug(1, plugged);
            }
        }
        for _ in 0..chance.below(4) {
            let outputs = seat.report().outputs;
            let stays = outputs.iter().any(|output| output.number == first);
            assert!(stays, "seed {seed}, step {step}: {outputs:?}");
            std::thread::sleep(Duration::from_millis(chance.below(40)));
        }
    }
    switch(OURS);
    seat.lit(1 + usize::from(plugged));
    moves(&seat, &[first]);
    painter.end();
}
