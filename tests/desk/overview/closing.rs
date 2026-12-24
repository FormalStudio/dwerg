//! The run that ends M1: windows on two outputs of different scale, the overview, a finger that turns it round, a switch, and
//! a shell that dies.

use std::{ops::Range, time::Duration};

use dwerg_test::{Cost, DeskOptions, Motion, Report, budget, golden, program};

use super::*;
use crate::windows::{app, window_at};

const OUTPUTS: [u32; 2] = [1, 2];

fn drawn(report: &Report) -> bool {
    let panel = |output, picture| report.surfaces.iter().any(|s| s.output == output && s.picture == Some(picture));
    report.shell.is_some() && panel(1, (960, 32)) && panel(2, (1280, 64))
}

fn pictures(desk: &Desk) -> [dwerg_test::Image; 2] {
    desk.frame();
    OUTPUTS.map(|output| desk.capture(output))
}

/// One pass in each frame, no refresh without a step, and at most one commit of the shell. The previews have their small
/// pictures already.
fn is_cheap(cost: &Cost, moving: Range<Duration>) {
    let passes = cost.frames.iter().map(|frame| frame.passes).max().unwrap();
    budget!("desktop", "passes-in-motion", passes as u32);
    is_punctual(cost, moving);
}

fn is_punctual(cost: &Cost, moving: Range<Duration>) {
    let missed: u32 = OUTPUTS.iter().map(|output| cost.missed(*output, Motion::Compositor, moving.clone())).sum();
    budget!("desktop", "missed-in-motion", missed);
    budget!("desktop", "shell-commits-in-motion", cost.commits());
}

#[test]
fn the_overview_turns_round_a_switch_follows_and_the_shell_comes_back() {
    let desk = Desk::with(DeskOptions {
        outputs: vec!["960x600@60".into(), "1280x960@120*2".into()],
        clock: dwerg_comp::ClockKind::Virtual,
        shell: vec![program("examples/fixture").into()],
    });
    desk.until("the shell is there", drawn);
    // Violet at the top and blue at the bottom.
    let sky = |_, y: u32| [140 - (y / 10) as u8, 80 + (y / 20) as u8, 160 + (y / 20) as u8, 255];
    wallpaper::hang(&desk, "sky.png", (1280, 960), sky);
    wallpaper::becomes(&desk, 2, (100, 959), sky(0, 959));
    let mut app = app(&desk);
    let mut window = |name, place: (f64, f64), size, color| {
        // It is a window of the output in use.
        point(&desk, place.0, place.1);
        window_at(&desk, &mut app, name, place, size, color)
    };
    let _windows = [
        window("red", (60., 80.), (520, 360), RED),
        window("green", (420., 200.), (440, 320), GREEN),
        window("blue", (1060., 90.), (400, 300), BLUE),
    ];
    point(&desk, 480., 590.);
    rest(&desk);
    let desktop = pictures(&desk);
    golden!("desktop", "closing-desktop-1x", desktop[0]);
    golden!("desktop", "closing-desktop-2x", desktop[1]);

    // Super.
    let opens = desk.cost(|| {
        tap(&desk);
        rest(&desk);
    });
    is_punctual(&opens, ms(0)..ms(200));
    let extra = opens.passes() - opens.frames.len() as u32;
    budget!("desktop", "passes-for-a-preview", f64::from(extra) / 3.);
    let overview = pictures(&desk);
    golden!("desktop", "closing-overview-1x", overview[0]);
    golden!("desktop", "closing-overview-2x", overview[1]);

    // A finger takes it half way back, and turns round there.
    let turns = desk.cost(|| {
        fingers(&desk);
        desk.swipe_by((0., 166.), ms(160));
    });
    is_cheap(&turns, ms(32)..ms(160));
    let half = pictures(&desk);
    golden!("desktop", "closing-half-1x", half[0]);
    golden!("desktop", "closing-half-2x", half[1]);
    let turns = desk.cost(|| {
        desk.swipe_by((0., -166.), ms(160));
        // They stand still, or they would throw it on to the apps.
        desk.advance(ms(120));
        lift(&desk);
        rest(&desk);
    });
    is_cheap(&turns, ms(24)..ms(160));
    assert!(pictures(&desk) == overview, "it is where it was");

    // To another workspace and back, by key.
    let mut switch = |code: u32| {
        let cost = desk.cost(|| {
            key(&desk, SUPER, true);
            key(&desk, code, true);
            key(&desk, code, false);
            key(&desk, SUPER, false);
            rest(&desk);
        });
        let passes = cost.frames.iter().map(|frame| frame.passes).max().unwrap();
        budget!("desktop", "passes-in-motion", passes as u32);
        budget!("desktop", "shell-commits-in-motion", cost.commits());
        app.sync();
        pictures(&desk)
    };
    let away = switch(TWO);
    assert!(away[0].bounds(crate::windows::rgba(GREEN)).is_none() || away[0] != overview[0]);
    assert!(switch(TWO - 1) == overview, "and they are back");

    view(&desk, 0);
    rest(&desk);
    assert!(pictures(&desk) == desktop, "it closed");

    // The panels stay in the picture without a shell, and the overview opens without one.
    let old = desk.report().shell.unwrap();
    std::process::Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
    desk.until("the shell is gone", |report| report.shell != Some(old));
    assert!(pictures(&desk) == desktop, "nothing is missing");
    tap(&desk);
    rest(&desk);
    desk.until("the shell is back", |report| report.shell != Some(old) && drawn(report));
    rest(&desk);
    assert!(pictures(&desk) == overview, "with the new shell too");
    view(&desk, 0);
    rest(&desk);
    assert!(pictures(&desk) == desktop, "and closed again");
}
