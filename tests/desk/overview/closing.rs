//! The run that ends M1: windows on two outputs of different scale, the overview, a finger that turns it round, a switch, and
//! a shell that dies.

use std::time::Duration;

use dwerg_test::{Cost, Report, budget, golden};

use super::*;
use crate::{
    dash::APPS,
    stage::{Scene, Stage},
    windows::{app, window_at},
};

const OUTPUTS: [u32; 2] = [1, 2];

fn drawn(report: &Report) -> bool {
    let panel = |output, picture| report.surfaces.iter().any(|s| s.output == output && s.picture == Some(picture));
    report.shell.is_some() && panel(1, (960, 32)) && panel(2, (1280, 64))
}

fn pictures(stage: &Stage) -> [dwerg_test::Image; 2] {
    rest(&stage.desk);
    stage.rest(drawn);
    let desk = &stage.desk;
    OUTPUTS.map(|output| desk.capture(output))
}

/// One pass in each frame, no refresh without a step from the first one on, and at most one commit of each surface of the
/// shell. The previews have their small pictures already.
fn is_cheap(cost: &Cost, moving: Duration) {
    let passes = cost.frames.iter().map(|frame| frame.passes).max().unwrap();
    budget!("desktop", "passes-in-motion", passes as u32);
    is_punctual(cost, moving);
}

fn is_punctual(cost: &Cost, moving: Duration) {
    for (output, rate) in [(1, 60), (2, 120)] {
        let steps = cost.frames.iter().filter(|frame| frame.output == output && frame.changed);
        let shown: Vec<_> = steps.map(|frame| Duration::from_nanos(frame.shown_at)).collect();
        let steps = shown.iter().filter(|at| **at - shown[0] < moving).count();
        let refreshes = (moving.as_secs_f64() * f64::from(rate)).round() as usize;
        budget!("desktop", "missed-in-motion", refreshes.saturating_sub(steps) as u32);
    }
    most_commits(cost);
}

fn most_commits(cost: &Cost) {
    eprintln!("commits by role, name and output: {:?}", cost.commits);
    budget!("desktop", "shell-commits-in-motion", cost.commits.values().max().copied().unwrap_or(0) as u32);
}

#[test]
fn the_overview_turns_round_a_switch_follows_and_the_shell_comes_back() {
    let stage = Scene {
        outputs: &["960x600@60", "1280x960@120*2"],
        apps: &APPS,
        windows: &[],
        settings: "appearance.style = \"dark\"\ndock.pinned = [\"org.example.Notes\"]",
        ..Scene::default()
    }
    .open();
    let desk = &stage.desk;
    desk.until("the shell is there", drawn);
    desk.control(&Command::Settings { toml: "bar.displays = \"all\"".into() });
    // Violet at the top and blue at the bottom.
    let sky = |_, y: u32| [140 - (y / 10) as u8, 80 + (y / 20) as u8, 160 + (y / 20) as u8, 255];
    wallpaper::hang(desk, "sky.png", (1280, 960), sky);
    wallpaper::becomes(desk, 2, (100, 959), sky(0, 959));
    let mut app = app(desk);
    let mut window = |name, place: (f64, f64), size, color| {
        // It is a window of the output in use.
        point(desk, place.0, place.1);
        window_at(desk, &mut app, name, place, size, color)
    };
    let _windows = [
        window("red", (60., 80.), (520, 360), RED),
        window("blue", (1060., 90.), (400, 300), BLUE),
        // The one in use is on the output that the switch is on, or it would be another one after that.
        window("green", (420., 200.), (440, 320), GREEN),
    ];
    point(desk, 10., 590.);
    let desktop = pictures(&stage);
    golden!("desktop", "closing-desktop-1x", desktop[0]);
    golden!("desktop", "closing-desktop-2x", desktop[1]);

    // The shell loads its icons once, for the first opening of a session.
    for to in [1, 0] {
        view(desk, to);
        pictures(&stage);
    }
    // Super.
    let opens = desk.cost(|| {
        tap(desk);
        desk.advance(ms(220));
    });
    is_punctual(&opens, ms(200));
    let extra = opens.passes() - opens.frames.len() as u32;
    budget!("desktop", "passes-for-an-opening", f64::from(extra));
    let overview = pictures(&stage);
    golden!("desktop", "closing-overview-1x", overview[0]);
    golden!("desktop", "closing-overview-2x", overview[1]);

    // A finger takes it half way back, and turns round there.
    let turns = desk.cost(|| {
        fingers(desk);
        desk.swipe_by((0., 166.), ms(160));
    });
    is_cheap(&turns, ms(128));
    let half = pictures(&stage);
    golden!("desktop", "closing-half-1x", half[0]);
    golden!("desktop", "closing-half-2x", half[1]);
    let turns = desk.cost(|| {
        desk.swipe_by((0., -150.), ms(160));
        // The first 16 pixels only said which way. They stand still, or they would throw it on to the apps.
        desk.advance(ms(120));
        lift(desk);
    });
    is_cheap(&turns, ms(136));
    assert!(pictures(&stage) == overview, "it is where it was");

    // To another workspace and back, by key.
    let mut switch = |code: u32| {
        let cost = desk.cost(|| {
            key(desk, SUPER, true);
            key(desk, code, true);
            key(desk, code, false);
            key(desk, SUPER, false);
            desk.advance(ms(200));
        });
        let passes = cost.frames.iter().map(|frame| frame.passes).max().unwrap();
        budget!("desktop", "passes-in-motion", passes as u32);
        most_commits(&cost);
        app.sync();
        pictures(&stage)
    };
    let away = switch(TWO);
    assert!(away[0].bounds(crate::windows::rgba(GREEN)).is_none() || away[0] != overview[0]);
    assert!(switch(TWO - 1) == overview, "and they are back");

    view(desk, 0);
    assert!(pictures(&stage) == desktop, "it closed");

    // The panels stay in the picture without a shell, and the overview opens without one.
    let old = desk.report().shell.unwrap();
    std::process::Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
    desk.until("the shell is gone", |report| report.shell != Some(old));
    desk.frame();
    assert!(OUTPUTS.map(|output| desk.capture(output)) == desktop, "nothing is missing");
    tap(desk);
    rest(desk);
    desk.until("the shell is back", |report| report.shell != Some(old) && drawn(report));
    assert!(pictures(&stage) == overview, "with the new shell too");
    view(desk, 0);
    assert!(pictures(&stage) == desktop, "and closed again");
}
