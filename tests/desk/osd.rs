//! The keys for the volume and the brightness, and what shows what they have done.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use dwerg_comp::control::{Command, Surface};
use dwerg_test::{Image, Report, Role, budget, golden, program};

use crate::{stage::*, windows::ms};

/// Codes of `linux/input-event-codes.h`.
const MUTE: u32 = 113;
const DOWN_KEY: u32 = 114;
const UP_KEY: u32 = 115;
const DARKER: u32 = 224;
const BRIGHTER: u32 = 225;
const MIC_MUTE: u32 = 248;
const SHIFT: u32 = 42;

const DARK: &str = "appearance.style = \"dark\"";
const LIGHT: &str = "appearance.style = \"light\"";
const WHITE: [u8; 4] = [255; 4];

/// The shell with two devices to hear sound from and one that it stays open with.
fn scene<'a>() -> Scene<'a> {
    Scene { machine: &["speakers=50", "headphones=80", "microphone=60", "osd=600"], ..Scene::default() }
}

fn osds(report: &Report) -> Vec<&Surface> {
    report.surfaces.iter().filter(|surface| surface.role == u32::from(Role::Osd)).collect()
}

/// Whether the one on the first output is open.
fn is_open(stage: &Stage) -> bool {
    osds(&stage.desk.report())[0].open
}

/// Where it is on the first output, in logical pixels.
fn rect(stage: &Stage) -> Rect {
    osds(&stage.desk.report())[0].rect.unwrap().map(|side| side.round() as i64)
}

/// The part of the first output that it is in, with some of what is round it.
fn part(stage: &Stage, scale: u32) -> (u32, u32, u32, u32) {
    let [x, y, width, height] = rect(stage).map(|side| side as u32 * scale);
    let round = 20 * scale;
    (x - round, y - round, width + 2 * round, height + 2 * round)
}

/// How long the white of the bar is, in pixels of an output with the scale 1.
fn bar(stage: &Stage, picture: &Image) -> u32 {
    let [x, y, ..] = rect(stage).map(|side| side as u32);
    (63..223).filter(|at| picture.at(x + at, y + 43) == WHITE).count() as u32
}

fn hold(stage: &Stage, code: u32, pressed: bool) {
    stage.desk.control(&Command::Key { code, pressed });
}

/// Presses a key and lets the bar come to rest.
fn press(stage: &Stage, code: u32) {
    stage.press(code);
    stage.desk.advance(ms(300));
}

fn light(folder: &Path, now: u32) {
    let light = folder.join("inside");
    std::fs::create_dir_all(&light).unwrap();
    for (file, text) in [("type", "raw"), ("max_brightness", "401"), ("brightness", &now.to_string())] {
        std::fs::write(light.join(file), text).unwrap();
    }
}

#[test]
fn it_is_where_gnomes_is_and_as_large() {
    let stage = scene().open();
    press(&stage, UP_KEY);
    near("the surface", rect(&stage), gnome("osd", ".osd-window")[0]);
    let before = stage.desk.capture(1);
    press(&stage, MUTE);
    let [x, y, width, height] = changed(&before, &stage.desk.capture(1));
    let [left, top, wide, high] = gnome("osd", ".level")[0];
    // The bar goes empty, and the icon is another one.
    assert!(x < left && y < top && y + height >= top + high, "{:?}", [x, y, width, height]);
    press(&stage, MUTE);
    for _ in 0..12 {
        press(&stage, UP_KEY);
    }
    let full = stage.desk.capture(1);
    let is_bar = |x: i64, y: i64| full.at(x as u32, y as u32) == WHITE;
    let middle = top + high / 2;
    assert!(is_bar(left + 1, middle) && is_bar(left + wide - 2, middle) && is_bar(left + 80, top + 1));
    let beside = [(left - 2, middle), (left + wide + 1, middle), (left + 80, top - 2), (left + 80, top + high + 1)];
    assert!(beside.into_iter().all(|(x, y)| !is_bar(x, y)));
}

#[test]
fn it_looks_right_in_both_schemes_at_both_scales() {
    for (scheme, settings) in [("dark", DARK), ("light", LIGHT)] {
        for scale in [1, 2] {
            let output = format!("{}x{}*{scale}", 1920 * scale, 1080 * scale);
            let stage = Scene { outputs: &[&output], settings, ..scene() }.open();
            press(&stage, UP_KEY);
            let picture = || stage.desk.capture(1).part(part(&stage, scale));
            let mut pictures = vec![picture()];
            for key in [MUTE, MIC_MUTE] {
                press(&stage, key);
                pictures.push(picture());
            }
            golden!("2F", &format!("osd-{scheme}-{scale}"), Image::row(&pictures));
        }
    }
}

#[test]
fn a_louder_maximum_a_single_device_and_a_language_from_the_right_look_right() {
    let loud = Scene {
        settings: "appearance.style = \"dark\"\nsound.maximum = 150",
        machine: &["speakers=97", "osd=600"],
        ..scene()
    };
    let stage = loud.open();
    let mut pictures = Vec::new();
    for _ in 0..4 {
        press(&stage, UP_KEY);
        pictures.push(stage.desk.capture(1).part(part(&stage, 1)));
    }
    let stage = Scene { language: "ar_EG.UTF-8", ..scene() }.open();
    press(&stage, DOWN_KEY);
    pictures.push(stage.desk.capture(1).part(part(&stage, 1)));
    let large = Scene { settings: "appearance.style = \"dark\"\nfonts.scale = 1.5", ..scene() }.open();
    press(&large, DOWN_KEY);
    golden!("2F", "osd-large", large.desk.capture(1).part(part(&large, 1)));
    golden!("2F", "osd-loud", Image::row(&pictures));
}

/// The bar goes along with every step of a held key, and in between the compositor moves it alone.
#[test]
fn a_held_key_moves_the_bar_on_every_frame() {
    let stage = Scene { machine: &["speakers=0", "osd=600"], ..scene() }.open();
    press(&stage, UP_KEY);
    hold(&stage, UP_KEY, true);
    stage.desk.advance(ms(600));
    let mut lengths = Vec::new();
    let cost = stage.desk.cost(|| {
        for _ in 0..15 {
            stage.desk.frame();
            lengths.push(bar_alone(&stage));
        }
    });
    hold(&stage, UP_KEY, false);
    assert!(lengths.windows(2).all(|pair| pair[1] > pair[0]), "it stands still or goes back: {lengths:?}");
    let steps = cost.commits.iter().filter(|((role, ..), _)| *role == u32::from(Role::Osd)).map(|(_, times)| times);
    // Thirty times a second for a quarter of a second.
    let steps = steps.sum::<u64>() as u32;
    assert!((6..=9).contains(&steps), "{steps} pictures");
}

/// [`bar`] of a device without a name, whose bar is in the middle.
fn bar_alone(stage: &Stage) -> u32 {
    let [x, y, ..] = rect(stage).map(|side| side as u32);
    let picture = stage.desk.capture(1);
    (63..223).filter(|at| picture.at(x + at, y + 31) == WHITE).count() as u32
}

#[test]
fn it_opens_on_the_next_frames_and_never_with_an_old_level() {
    let stage = Scene { machine: &["speakers=20", "headphones=80", "osd=3"], ..scene() }.open();
    press(&stage, UP_KEY);
    let first = bar(&stage, &stage.desk.capture(1));
    stage.desk.until("it has closed", |report| !osds(report)[0].open);
    stage.desk.advance(ms(500));
    let empty = stage.desk.capture(1);
    let [x, y, ..] = rect(&stage).map(|side| side as u32);
    // Between the icon and the edge of the surface, where there is nothing else.
    let edge = (x + 40, y + 5);
    let is_there = |picture: &Image| picture.at(edge.0, edge.1) != empty.at(edge.0, edge.1);
    let frames = stage.desk.latency(1, || stage.press(DOWN_KEY), is_there);
    budget!("2F", "osd-latency", frames);
    // As long as it was with the level before, which is where the bar must not be on any frame.
    let is_old = |picture: &Image| {
        let behind = |at: u32| picture.at(x + 63 + at, y + 43);
        behind(first - 3) != behind(first + 6)
    };
    for _ in 0..12 {
        let picture = stage.desk.capture(1);
        assert!(!is_old(&picture), "it shows the level from before the key");
        stage.desk.frame();
    }
    assert!(bar(&stage, &stage.desk.capture(1)) < first);
}

#[test]
fn it_goes_a_second_and_a_half_after_the_last_key() {
    let stage = Scene { machine: &["speakers=50"], ..scene() }.open();
    stage.press(UP_KEY);
    stage.desk.until("it opens", |report| osds(report)[0].open);
    std::thread::sleep(Duration::from_millis(900));
    stage.press(UP_KEY);
    let last = Instant::now();
    stage.desk.until("it closes", |report| !osds(report)[0].open);
    let after = last.elapsed();
    assert!(after >= Duration::from_millis(1450), "{after:?}");
}

/// It fades in with the bar in place. Then the bar goes to where it is sent and turns round halfway.
#[test]
fn its_motion_is_smooth_and_can_be_turned_round() {
    let stage = Scene { machine: &["speakers=70", "headphones=80", "osd=600"], ..scene() }.open();
    let place = {
        let [x, y, width, height] = rect(&stage).map(|side| side as u32);
        (x - 10, y - 10, width + 20, height + 20)
    };
    stage.after_a_refresh();
    stage.press(UP_KEY);
    let opens = stage.desk.strip(1, Some(place), &[20, 50, 80, 200]);
    stage.after_a_refresh();
    stage.press(MUTE);
    let empties = stage.desk.strip(1, Some(place), &[20, 50]);
    stage.press(MUTE);
    let turns = stage.desk.strip(1, Some(place), &[20, 50, 90, 400]);
    golden!("2F", "osd-motion", below(&[opens, empties, turns]));
}

/// A second step within one volume band has the same drawing at rest, as do all brightness
/// steps. With the pill already open this isolates the motion of the icon from the opening fade.
#[test]
fn the_waves_and_sun_move_on_repeated_steps_and_come_to_rest() {
    let folder = tempfile::tempdir().unwrap();
    light(folder.path(), 201);
    let of = format!("light={}", folder.path().display());
    let machine = ["speakers=50", &of, "osd=600"];
    for reduced in [false, true] {
        let settings = if reduced { "motion.reduced = true" } else { "" };
        let stage = Scene { outputs: &["1280x800+notch=200x32"], machine: &machine, settings, ..scene() }.open();
        for key in [UP_KEY, BRIGHTER] {
            press(&stage, key);
            let [x, y, ..] = rect(&stage).map(|p| p as u32);
            let icon = || stage.desk.capture(1).part((x + 14, y + 11, 42, 42));
            let before = icon();
            stage.after_a_refresh();
            stage.press(key);
            // The ink may dim, but no frame should grow past the settled outline.
            for _ in 0..4 {
                stage.desk.advance(ms(20));
                let frame = icon();
                assert!(frame.pixels.iter().zip(&before.pixels).all(|(&now, &rest)| now <= rest.saturating_add(1)));
                if key == BRIGHTER {
                    assert!(frame.part((15, 15, 12, 12)) == before.part((15, 15, 12, 12)));
                    // The upper-left ray crosses both boundaries of the old quarter grid.
                    let ray = |image: &Image| image.part((5, 5, 10, 10));
                    assert!(ray(&before).pixels.as_chunks::<4>().0.contains(&WHITE));
                    assert!(ray(&frame) == ray(&before), "the last ray must stay whole");
                }
            }
            let moving = icon();
            stage.desk.advance(ms(220));
            assert!(before == icon(), "the icon did not settle for {key}");
            assert_eq!(before == moving, reduced, "the icon for {key}, reduced motion {reduced}");
            if key == UP_KEY {
                let horn = |image: &Image| image.part((5, 5, 15, 32));
                assert!(horn(&before) == horn(&moving), "only the waves should move");
            }
        }
    }
}

/// Film strips below each other.
fn below(strips: &[Image]) -> Image {
    let width = strips.iter().map(|strip| strip.width).max().unwrap();
    let mut pixels = Vec::new();
    for strip in strips {
        for row in strip.pixels.chunks(strip.width as usize * 4) {
            pixels.extend_from_slice(row);
            pixels.resize(pixels.len() + (width - strip.width) as usize * 4, 0);
        }
    }
    Image { width, height: strips.iter().map(|strip| strip.height).sum(), pixels }
}

#[test]
fn sound_is_shown_on_every_display_and_brightness_on_the_one_it_is_of() {
    let folder = tempfile::tempdir().unwrap();
    light(folder.path(), 201);
    let of = format!("light={}", folder.path().display());
    let outputs = ["1280x800+notch=200x32", "1920x1080"];
    let machine = ["speakers=50", &of, "osd=600"];
    let open = |stage: &Stage| -> Vec<bool> { osds(&stage.desk.report()).iter().map(|osd| osd.open).collect() };
    let stage = Scene { outputs: &outputs, machine: &machine, ..scene() }.open();
    press(&stage, BRIGHTER);
    let inside = osds(&stage.desk.report()).iter().position(|osd| osd.output == 1).unwrap();
    assert_eq!(open(&stage), [inside == 0, inside == 1]);
    let now = || std::fs::read_to_string(folder.path().join("inside/brightness")).unwrap();
    // It is empty for a moment while it is written, as the kernel's own never is.
    let is = |to: u32| {
        stage.desk.until("the light follows", |_| now() == to.to_string());
    };
    is(221);
    press(&stage, UP_KEY);
    assert_eq!(open(&stage), [true, true]);
    // The light needs longer for one than there is between them, and every one counts.
    for _ in 0..5 {
        stage.press(DARKER);
    }
    is(121);
    for _ in 0..10 {
        stage.press(DARKER);
    }
    is(1);
    golden!("2F", "osd-brightness", {
        stage.press(BRIGHTER);
        stage.press(BRIGHTER);
        stage.desk.advance(ms(300));
        stage.desk.capture(1).part(part_on(&stage, 1))
    });
}

/// [`part`] on any output of scale 1.
fn part_on(stage: &Stage, output: u32) -> (u32, u32, u32, u32) {
    let report = stage.desk.report();
    let osd = osds(&report).into_iter().find(|osd| osd.output == output).unwrap();
    let [x, y, width, height] = osd.rect.unwrap().map(|side| side.round() as u32);
    (x - 20, y - 20, width + 40, height + 40)
}

/// The window in use is on the other display, whose brightness is not this machine's to change yet.
#[test]
fn with_shift_only_the_display_in_use_gets_brighter() {
    let folder = tempfile::tempdir().unwrap();
    light(folder.path(), 201);
    let of = format!("light={}", folder.path().display());
    let now = || std::fs::read_to_string(folder.path().join("inside/brightness")).unwrap();
    let machine = [&*of, "osd=600"];
    for (outputs, then) in
        [(["1280x800+notch=200x32", "1920x1080"], "221"), (["1920x1080", "1280x800+notch=200x32"], "201")]
    {
        let stage = Scene { outputs: &outputs, machine: &machine, ..scene() }.open();
        hold(&stage, SHIFT, true);
        press(&stage, BRIGHTER);
        hold(&stage, SHIFT, false);
        stage.settle();
        stage.desk.until("the light is as it should be", |_| now() == then);
        light(folder.path(), 201);
    }
}

/// A lock in a hurry has no motion that would hide it.
#[test]
fn nothing_of_it_stays_when_the_session_is_locked_at_once() {
    let stage = scene().open();
    press(&stage, UP_KEY);
    let place = part(&stage, 1);
    let folder = tempfile::tempdir().unwrap();
    let lock = [program("dwerg-lock"), folder.path().into()].map(|path| path.display().to_string());
    stage.desk.control(&Command::LockProgram(lock.into()));
    stage.desk.control(&Command::Lock(true));
    for _ in 0..4 {
        stage.desk.advance(ms(17));
        let seen = stage.desk.capture(1).part(place);
        assert!(seen.pixels.chunks(4).all(|pixel| pixel == [0, 0, 0, 255]), "something is left of it");
    }
}

/// The keys work on, but nobody is told what the devices are called.
#[test]
fn over_the_lock_the_next_key_is_shown_without_the_name_of_the_device() {
    for (name, settings, output, scale) in [
        ("dark-1x", DARK, "1920x1080", 1.),
        ("light-1x", LIGHT, "1920x1080", 1.),
        ("dark-one-and-a-half", DARK, "2880x1620*1.5", 1.5),
        ("dark-2x", DARK, "3840x2160*2", 2.),
        ("light-2x", LIGHT, "3840x2160*2", 2.),
    ] {
        let stage = Scene { outputs: &[output], settings, ..scene() }.open();
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("mode"), "works").unwrap();
        let lock = [program("dwerg-lock"), folder.path().into()].map(|path| path.display().to_string());
        stage.desk.control(&Command::LockProgram(lock.into()));
        press(&stage, UP_KEY);
        let place = rect(&stage).map(|side| (side as f64 * scale) as u32);
        let round = (20. * scale) as u32;
        let part = (place[0] - round, place[1] - round, place[2] + 2 * round, place[3] + 2 * round);
        stage.desk.control(&Command::AskLock);
        // The colour of that program.
        let is_lock = || stage.desk.capture(1).at(300, 200) == [0x2e, 0xc2, 0x7e, 255];
        stage.desk.until("the lock is seen", |report| report.locked.1 && is_lock());
        let empty = stage.desk.capture(1);
        assert!(!is_open(&stage));
        press(&stage, UP_KEY);
        stage.desk.until("it is over the lock", |_| is_open(&stage));
        stage.desk.advance(ms(400));
        let louder = stage.desk.capture(1);
        golden!("2F", &format!("osd-lock-{name}"), louder.part(part));
        press(&stage, MUTE);
        let muted = stage.desk.capture(1);
        assert!(muted != empty && muted != louder);
        stage.desk.control(&Command::Lock(false));
        stage.desk.until("it is unlocked", |report| !report.locked.0);
    }
}

#[test]
fn a_machine_without_sound_or_a_light_shows_nothing() {
    let stage = Scene { machine: &["osd=600"], ..scene() }.open();
    let before = stage.drawn();
    for key in [UP_KEY, DOWN_KEY, MUTE, MIC_MUTE, BRIGHTER, DARKER] {
        press(&stage, key);
    }
    assert!(!is_open(&stage));
    assert_eq!(stage.drawn(), before);
}

#[test]
fn steps_are_those_of_the_settings() {
    let settings = "appearance.style = \"dark\"\nsound.volume-step = 20\nsound.maximum = 100";
    let stage = Scene { settings, machine: &["speakers=30", "osd=600"], ..scene() }.open();
    let length = |stage: &Stage| bar_alone(stage) as f64 / 160.;
    let near = |stage: &Stage, share: f64| {
        let is = length(stage);
        assert!((is - share).abs() < 0.03, "{is}, not {share}");
    };
    press(&stage, UP_KEY);
    near(&stage, 0.5);
    hold(&stage, SHIFT, true);
    press(&stage, UP_KEY);
    press(&stage, UP_KEY);
    hold(&stage, SHIFT, false);
    near(&stage, 0.54);
    stage.edit_settings("= 20", "= 5");
    stage.settle();
    press(&stage, DOWN_KEY);
    near(&stage, 0.49);
}

/// The bar is at its end on the frame that shows the key.
#[test]
fn with_reduced_motion_the_bar_does_not_travel() {
    let settings = "appearance.style = \"dark\"\nmotion.reduced = true";
    let stage = Scene { settings, machine: &["speakers=80", "osd=600"], ..scene() }.open();
    press(&stage, UP_KEY);
    let long = bar_alone(&stage);
    stage.press(MUTE);
    let mut lengths = Vec::new();
    for _ in 0..12 {
        lengths.push(bar_alone(&stage));
        stage.desk.frame();
    }
    lengths.dedup();
    assert_eq!(lengths, [long, 0]);
}

#[test]
fn it_has_the_size_of_the_settings_and_a_place_on_a_display_that_came_later() {
    let stage = scene().open();
    press(&stage, UP_KEY);
    assert_eq!(rect(&stage)[2..], [248, 63]);
    stage.edit_settings("\"dark\"", "\"dark\"\nfonts.scale = 1.5");
    stage.settle();
    press(&stage, UP_KEY);
    assert_eq!(rect(&stage)[2..], [372, 94]);
    stage.desk.control(&Command::Swap { output: 1, by: "1280x800".into() });
    stage.settle();
    press(&stage, UP_KEY);
    let [x, y, width, height] = rect(&stage);
    assert_eq!(([x, y], [width, height]), ([(1280 - 372) / 2, 800 - 94 - 59], [372, 94]));
}

#[test]
fn the_icon_fits_beside_a_pill_as_wide_as_the_available_room() {
    let stage = Scene { outputs: &["768x1024"], settings: "fonts.scale = 3.0", ..scene() }.open();
    press(&stage, UP_KEY);
    let [x, y, width, _] = rect(&stage);
    assert_eq!(width, 744);
    let icon = stage.desk.capture(1).part((x as u32 + 57, y as u32 + 46, 96, 96));
    assert!(icon.pixels.as_chunks::<4>().0.iter().filter(|pixel| **pixel == WHITE).count() > 100);
}
