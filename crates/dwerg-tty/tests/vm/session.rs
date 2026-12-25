//! The first frame, and the console afterwards.

use std::time::Duration;

use dwerg_test::budget;

use crate::{
    seat::{Awake, Flips, OTHER, OURS, Painter, Seat, run, shows_text, terminal, until},
    vkms::{Card, Plane},
};

/// The console is seen again, and it is text.
fn console_is_back() {
    until("the terminal shows text again", || shows_text(OURS).then_some(()));
    run("chvt", &[&OTHER.to_string()]);
    until("another terminal can be seen", || (terminal() == OTHER).then_some(()));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_is_lit_and_a_clean_end_gives_the_console_back() {
    let card = Card::new(1, &[Plane::Overlay, Plane::Cursor]);
    let seat = Seat::start(&card, "");
    let report = seat.lit(1);
    assert_eq!(report.outputs[0].period / 10_000, 1_666);
    assert!(!shows_text(OURS), "the compositor has the terminal");
    assert!(card.state().contains("active=1"), "{}", card.state());
    seat.end("TERM");
    console_is_back();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_crash_and_a_kill_give_the_console_back() {
    let card = Card::new(1, &[]);
    for signal in ["ABRT", "KILL"] {
        let seat = Seat::start(&card, "");
        seat.lit(1);
        seat.end(signal);
        console_is_back();
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn two_displays_keep_their_rates_together() {
    let card = Card::new(2, &[]);
    let names = card.connectors();
    let seat = Seat::start(&card, &format!("{}=1920x1080@144", names[1]));
    let report = seat.lit(2);
    let painters = [0, 1].map(|output| Painter::start(&seat, output));
    let _awake = Awake::start();
    // What a frame costs is learned from the first ones.
    std::thread::sleep(Duration::from_secs(1));
    let missed = Flips::missed(2, || std::thread::sleep(Duration::from_secs(2)));
    painters.into_iter().for_each(Painter::end);
    let rates: Vec<_> = report.outputs.iter().map(|output| (1e9 / output.period as f64).round()).collect();
    assert_eq!(rates, [60., 144.]);
    let said = seat.displays();
    for name in &names {
        let timings = &said["displays"][name]["timings"];
        assert!(timings["frames"].as_u64().unwrap() > 100, "{timings:#}");
        let median = |stage: &str| timings[stage]["median"].as_f64().unwrap();
        let stages = ["waited", "thread", "gpu", "display"].map(median);
        // A client that draws at its callbacks has a new picture right after each refresh.
        assert!(stages.iter().sum::<f64>() < 20. && stages[1] > 0. && stages[3] > 0., "{timings:#}");
        assert_eq!(timings["gaps"].as_array().unwrap().len(), 20);
    }
    budget!("display", "missed-refreshes", missed);
}
