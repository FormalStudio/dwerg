//! Where the time of the last frames went, as `dwerg-session report` has it.

use std::time::Duration;

use dwerg_comp::{
    Timings,
    control::{Command, Level},
};
use dwerg_test::{Desk, ScriptedClient, Window};

/// A window that draws again whenever it may, for half a second, beside one that is typed into.
fn runs(output: &str, prepare: impl FnOnce(&ScriptedClient, &Window)) -> (Desk, Timings) {
    let desk = Desk::start(&[output]);
    let timings = draws(&desk, prepare);
    (desk, timings)
}

fn draws(desk: &Desk, prepare: impl FnOnce(&ScriptedClient, &Window)) -> Timings {
    let mut client = desk.connect();
    let window = client.window("SECRET-app", (200, 200), 0xff00_0000);
    window.toplevel.set_title("SECRET-title".into());
    prepare(&client, &window);
    desk.advance(Duration::from_secs(1));
    client.sync();
    let mut heard = 0;
    for step in 0..500 {
        if client.heard.frames != heard || step == 0 {
            heard = client.heard.frames;
            client.draw(&window.surface, (200, 200), 0xff00_0000 | (step * 7919));
        }
        desk.advance(Duration::from_millis(1));
        client.sync();
    }
    desk.report().timings.remove(0).1
}

#[test]
fn a_gpu_that_hangs_makes_one_gap_and_that_is_at_its_stage() {
    for output in ["640x480@120+takes=0.2x0.5+hangs=40", "640x480@120+vrr+takes=0.2x0.5+hangs=40"] {
        let (_, timings) = runs(output, |_, _| ());
        let [long, rest @ ..] = timings.gaps.as_slice() else { panic!("no frame was kept") };
        assert!(long.gpu > 30. && long.gpu < 31., "{output}: {long:?}");
        assert!(long.waited < 9. && long.thread < 1. && long.display < 9., "{output}: {long:?}");
        assert_eq!(rest.len(), 19);
        assert!(rest.iter().all(|gap| gap.milliseconds < 17. && gap.gpu < 1.), "{output}: {rest:?}");
        assert!(timings.frames > 40 && timings.gpu.most < 1. && timings.late.most < 0.01, "{output}: {timings:?}");
    }
}

#[test]
fn a_screen_that_stands_still_adds_nothing_and_its_rest_is_no_gap() {
    let (desk, before) = runs("640x480@120+takes=0.2x0.5", |_, _| ());
    desk.advance(Duration::from_secs(60));
    let mut client = desk.connect();
    client.window("late", (100, 100), 0xffff_ffff);
    desk.advance(Duration::from_secs(1));
    let after = desk.report().timings.remove(0).1;
    assert!(after.frames > before.frames);
    assert!(after.gaps[0].milliseconds < 60., "{:?}", after.gaps[0]);
}

#[test]
fn the_pictures_of_a_fullscreen_window_are_counted_apart() {
    let (_, plain) = runs("640x480@120", |_, _| ());
    assert_eq!(plain.fresh, 0);
    let (_, full) = runs("640x480@120", |_, window| window.toplevel.set_fullscreen(None));
    assert!(full.fresh > 40 && full.fresh <= full.frames, "{full:?}");
    // Also those of one that is in no list, as a game of X11 can want.
    let desk = Desk::start(&["640x480@120"]);
    let app = "SECRET-app".into();
    desk.control(&Command::Wish { app, place: None, level: Level::Normal, listed: false, focus: true });
    let full = draws(&desk, |_, window| window.toplevel.set_fullscreen(None));
    assert!(desk.report().windows.is_empty() && full.fresh > 40, "{full:?}");
}

#[test]
fn of_what_is_typed_only_the_delays_are_kept_and_no_name() {
    let (desk, before) = runs("640x480@120+takes=0.2x0.5", |_, _| ());
    assert_eq!(before.input.highest, 0.);
    let mut client = desk.connect();
    let window = client.window("SECRET-other", (200, 200), 0xff00_0000);
    desk.advance(Duration::from_secs(1));
    for (n, pressed) in [true, false].repeat(10).into_iter().enumerate() {
        desk.control(&Command::Key { code: 17, pressed });
        client.draw(&window.surface, (200, 200), 0xff00_0000 | (n as u32 * 7919 + 1));
        desk.advance(Duration::from_millis(20));
        client.sync();
    }
    let after = desk.report().timings.remove(0).1;
    assert!(after.input.median > 0. && after.input.median < 20., "{:?}", after.input);
    let written = serde_json::to_string(&after).unwrap();
    assert!(!written.contains("SECRET"), "{written}");
    // Nothing in the list of gaps says when a hand did something.
    let gap = serde_json::to_value(after.gaps[0]).unwrap();
    let names = ["display", "gpu", "late", "milliseconds", "scanout", "seconds_ago", "thread", "waited"];
    let mut written: Vec<_> = gap.as_object().unwrap().keys().map(String::as_str).collect();
    // As they stand in the struct, or by the alphabet, as other crates ask of `serde_json`.
    written.sort_unstable();
    assert_eq!(written, names);
}
