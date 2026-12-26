//! The bar at the bottom, and one that hides.

use std::{thread::sleep, time::Duration};

use dwerg_comp::control::Command;
use dwerg_test::{Image, golden};

use super::{
    displays::{DARK, SECONDS, STILL, drawn, is_empty, maximized, open, places, say},
    drives::udisks::Disks,
    reader::Daemon,
};
use crate::stage::{ESCAPE, LEFT, Scene, Stage, crop};

/// The rows at the bottom of the first display.
fn below(stage: &Stage) -> Image {
    crop(&stage.desk.capture(1), 688, 32)
}

/// Pushes the pointer against an edge as a mouse does, by so many pixels.
fn push(stage: &Stage, x: f64, down: bool, pixels: u32) {
    let (y, by) = if down { (719., 10.) } else { (0., -10.) };
    stage.desk.control(&Command::Pointer { x, y });
    for _ in 0..pixels / 10 {
        stage.desk.control(&Command::PointerBy { x: 0., y: by });
        stage.desk.advance(Duration::from_millis(8));
    }
    stage.settle();
}

#[test]
fn at_the_bottom_the_bar_is_below_the_windows_and_the_dash_above_it() {
    let stage = open(DARK, "1280x720", STILL);
    let top = stage.bar(1, 32);
    let _windows = maximized(&stage);
    say(&stage, &format!("{DARK}bar.edge = \"bottom\""));
    stage.settle();
    assert_eq!(places(&stage), [[0., 688.], [0., 720.]]);
    assert!(below(&stage) == top, "the same bar");
    stage.overview(1);
    stage.settle();
    golden!("shell", "bar-bottom-overview", stage.desk.capture(1));
    stage.overview(0);
    say(&stage, DARK);
    stage.settle();
    assert_eq!(places(&stage), [[32., 688.], [0., 720.]]);
    assert!(stage.bar(1, 32) == top);
}

/// Without the bar the strip beside the notch stays free, and the bar has no notch to go around.
#[test]
fn at_the_bottom_of_a_display_with_a_notch_the_bar_is_one_piece() {
    let settings = format!("{DARK}bar.displays = \"all\"\n");
    let stage = open(&settings, "1280x720+notch=200x40", STILL);
    let _windows = maximized(&stage);
    say(&stage, &format!("{settings}bar.edge = \"bottom\""));
    stage.settle();
    assert_eq!(places(&stage), [[0., 688.], [40., 648.]]);
    // But for the workspaces, of which the first display has two.
    let rest = |bar: &Image| bar.part((64, 0, 1280 - 64, 32));
    let other = crop(&stage.desk.capture(2), 688, 32);
    assert!(rest(&other) == rest(&below(&stage)), "the same as without a notch");
}

/// What hangs from it opens upward, and holds a bar that hides.
#[test]
fn a_menu_of_a_bar_at_the_bottom_is_above_it_and_keeps_it() {
    let (_bus, address) = Daemon::start();
    let disks = Disks::start(&address);
    disks.stick();
    let settings = "appearance.style = \"dark\"\nbar.right = [\"drives\"]\n";
    let stage = Scene {
        outputs: &["1280x720"],
        settings,
        environment: &[&format!("DBUS_SYSTEM_BUS_ADDRESS={address}")],
        machine: &["drives=goes"],
        ..Scene::default()
    }
    .open();
    say(&stage, &format!("{settings}bar.edge = \"bottom\"\nbar.hide = \"always\""));
    stage.settle();
    let hidden = below(&stage);
    push(&stage, 1256., true, 100);
    assert!(below(&stage) != hidden);
    stage.click(LEFT);
    stage.settle();
    stage.point(640., 600.);
    stage.settle();
    golden!("shell", "bar-bottom-menu", stage.desk.capture(1));
    stage.key(ESCAPE);
    stage.settle();
    assert!(below(&stage) == hidden);
}

#[test]
fn a_hidden_bar_draws_nothing_and_comes_for_a_push_and_for_the_overview() {
    let settings = format!("{DARK}bar.hide = \"always\"\n");
    let stage = open(&settings, "1280x720", "");
    let _windows = maximized(&stage);
    assert_eq!(places(&stage), [[0., 720.], [0., 720.]]);
    let without = stage.bar(1, 32);
    let is_there = || stage.bar(1, 32) != without;

    // No picture says that the shell has them.
    let shell = |settings: &str| std::fs::write(stage.folder().join("settings.toml"), settings).unwrap();
    shell(&format!("{settings}{SECONDS}"));
    stage.settle();
    stage.desk.control(&Command::Reset);
    for _ in 0..25 {
        stage.desk.advance(Duration::from_millis(100));
        sleep(Duration::from_millis(100));
    }
    let report = stage.desk.report();
    assert_eq!(drawn(&report), [0, 0]);
    assert!(report.frames.iter().all(|frame| !frame.changed), "a frame of nothing");
    shell(&settings);

    push(&stage, 400., false, 90);
    assert!(!is_there());
    push(&stage, 400., false, 100);
    assert!(is_there());
    assert_eq!(places(&stage), [[0., 720.], [0., 720.]], "it is over the window");
    stage.point(500., 31.);
    stage.settle();
    assert!(is_there(), "the pointer is on it");
    stage.point(500., 32.);
    stage.settle();
    assert!(!is_there());

    stage.overview(1);
    stage.settle();
    let overview = stage.bar(1, 32);
    stage.overview(0);
    stage.settle();
    assert!(!is_there());
    say(&stage, DARK);
    stage.settle();
    assert_eq!(places(&stage), [[32., 688.], [0., 720.]]);
    assert!(is_there(), "it does not hide any more");
    stage.overview(1);
    stage.settle();
    // But for the clock, which goes on.
    let start = |bar: &Image| bar.part((0, 0, 500, 32));
    assert!(start(&stage.bar(1, 32)) == start(&overview), "the bar was in the overview");
}

#[test]
fn a_bar_hides_under_windows_only_while_one_is_there() {
    let settings = format!("{DARK}bar.hide = \"windows\"\n");
    let stage = open(&settings, "1280x720", STILL);
    let there = stage.bar(1, 32);
    assert!(!is_empty(&there));
    let windows = maximized(&stage);
    assert_eq!(places(&stage), [[0., 720.], [0., 720.]]);
    assert!(stage.bar(1, 32) != there);
    windows[0].toplevel.unset_maximized();
    stage.app.borrow_mut().sync();
    stage.settle();
    assert!(places(&stage)[0][0] >= 32., "{:?}", places(&stage));
    assert!(stage.bar(1, 32) == there);
}

/// The second is as high as 1002 2/3 pixels of an app, and the bar still ends where the display does.
#[test]
fn at_a_scale_with_a_fraction_the_bar_is_as_sharp_at_the_bottom_as_at_the_top() {
    let settings = format!("{DARK}bar.displays = \"all\"\n");
    let outputs = &["1920x1080@60*1.5", "2256x1504@60*1.5"];
    let stage = Scene { outputs, settings: &settings, windows: &[], ..Scene::default() }.open();
    say(&stage, &settings);
    stage.settle();
    let tops = [1, 2].map(|output| stage.bar(output, 48));
    assert!(tops.iter().all(|top| !is_empty(top)));
    say(&stage, &format!("{settings}bar.edge = \"bottom\""));
    stage.settle();
    for (output, height, top) in [(1, 1080, &tops[0]), (2, 1504, &tops[1])] {
        let picture = stage.desk.capture(output);
        assert!(crop(&picture, height - 48, 48) == *top, "the same pixels on display {output}");
        assert!(is_empty(&crop(&picture, 0, height - 48)), "nothing else on display {output}");
    }
}
