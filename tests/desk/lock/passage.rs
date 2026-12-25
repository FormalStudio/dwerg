//! The desktop on its way behind the lock and back: what is seen of it, who has the keys, and what ends it.

use dwerg_comp::control::Command;
use dwerg_test::{Image, budget};

use super::{A, ENTER, RED, SUPER, is_black, key, process::Locked, tap};
use crate::windows::{client::App, ms};

/// `KEY_L` of `linux/input-event-codes.h`.
const L: u32 = 38;
const WINDOW: [u8; 4] = [0xe0, 0x1b, 0x24, 255];

/// The user locks the session.
fn leave(locked: &Locked) {
    key(&locked.desk, SUPER, true);
    tap(&locked.desk, L);
    key(&locked.desk, SUPER, false);
    assert_eq!(locked.desk.report().locked, (true, false));
}

/// How much of the red window is seen in the middle, of 224. The lock's green has less red than this, and the ground none.
fn red(picture: &Image) -> u8 {
    let [red, green, ..] = picture.at(320, 240);
    red.saturating_sub(green)
}

/// The next frame of a display with 60.
fn next(locked: &Locked, output: u32) -> Image {
    locked.desk.advance(ms(17));
    locked.desk.capture(output)
}

fn keys(app: &mut App) -> usize {
    app.sync();
    let keys = app.told(&app.keyboard).into_iter().filter(|event| event.starts_with("Key ")).count();
    app.forget();
    keys
}

/// Unlocks it once its process hears keys.
fn come(locked: &Locked) {
    locked.at_once("its process is there", |report| !report.surfaces.is_empty());
    tap(&locked.desk, ENTER);
    locked.at_once("it is unlocked", |report| !report.locked.0);
}

#[test]
fn the_desktop_leaves_and_only_then_the_lock_is_shown() {
    let locked = Locked::open("works");
    leave(&locked);
    let mut steps = Vec::new();
    for _ in 0..60 {
        let pictures = [1, 2].map(|output| next(&locked, output));
        let report = locked.desk.report();
        if report.locked.1 {
            assert!(pictures.iter().all(|picture| red(picture) == 0), "a window is in a frame that counts as the lock");
        }
        steps.push(red(&pictures[0]));
    }
    assert!(locked.desk.report().locked.1 && locked.is_green());
    let seen = steps.iter().filter(|step| (1..200).contains(*step)).count();
    assert!(steps.is_sorted_by(|a, b| a >= b) && seen >= 4, "{steps:?}");
}

/// What the lock shows comes while the desktop still goes, and is gone before the desktop is there.
#[test]
fn the_locks_picture_fades_in_after_the_bar_began_to_go_and_out_at_once() {
    let locked = Locked::open("works");
    leave(&locked);
    locked.at_once("its process is there", |report| !report.surfaces.is_empty());
    let green = |picture: &Image| {
        let [red, green, ..] = picture.at(320, 240);
        green.saturating_sub(red)
    };
    let comes: Vec<_> = (0..20).map(|_| green(&next(&locked, 1))).collect();
    assert!(comes[..5].iter().all(|step| *step == 0), "{comes:?}");
    assert!(comes.is_sorted() && comes.iter().filter(|step| (1..140).contains(*step)).count() >= 4, "{comes:?}");
    assert!(comes[19] > 140, "{comes:?}");
    come(&locked);
    let goes: Vec<_> = (0..10).map(|_| green(&next(&locked, 1))).collect();
    assert!(goes.is_sorted_by(|a, b| a >= b) && goes[2] > 0 && goes[9] == 0, "{goes:?}");
}

#[test]
fn keys_are_the_locks_from_its_first_frame_and_the_apps_from_that_of_the_unlock() {
    let mut locked = Locked::open("works");
    keys(&mut locked.app);
    leave(&locked);
    // Super came before it was locked, and is let go of for the app.
    keys(&mut locked.app);
    tap(&locked.desk, A);
    locked.desk.advance(ms(100));
    tap(&locked.desk, A);
    assert_eq!(keys(&mut locked.app), 0);
    locked.desk.advance(ms(1000));
    come(&locked);
    keys(&mut locked.app);
    tap(&locked.desk, A);
    assert_eq!(keys(&mut locked.app), 2);
}

#[test]
fn the_desktop_comes_back_as_it_was() {
    let locked = Locked::open("works");
    let before = [1, 2].map(|output| locked.desk.capture(output));
    leave(&locked);
    locked.desk.advance(ms(1000));
    come(&locked);
    let first = red(&next(&locked, 1));
    assert!(first < 60, "it begins at the lock: {first}");
    locked.desk.advance(ms(1500));
    assert!([1, 2].map(|output| locked.desk.capture(output)) == before);
}

#[test]
fn it_turns_round_where_it_is() {
    for wait in [40, 80, 160] {
        let locked = Locked::open("works");
        leave(&locked);
        locked.desk.advance(ms(wait));
        let mut before = red(&locked.desk.capture(1));
        come(&locked);
        for frame in 0..40 {
            let now = red(&next(&locked, 1));
            assert!(before.abs_diff(now) < 90, "{wait} ms, frame {frame}: from {before} to {now}");
            before = now;
        }
        assert_eq!(locked.desk.capture(1).at(320, 240), WINDOW);
        leave(&locked);
        locked.desk.advance(ms(1000));
        come(&locked);
        locked.desk.advance(ms(wait));
        before = red(&locked.desk.capture(1));
        leave(&locked);
        for frame in 0..40 {
            let now = red(&next(&locked, 1));
            assert!(before.abs_diff(now) < 90, "back, {wait} ms, frame {frame}: from {before} to {now}");
            before = now;
        }
        locked.until("the lock is there", |report| report.locked.1 && locked.is_green());
    }
}

#[test]
fn a_sleep_and_another_program_have_the_lock_at_once() {
    for command in [Command::Sleeps(true), Command::AskLock] {
        for ends in [false, true] {
            let locked = Locked::open("works");
            leave(&locked);
            locked.desk.advance(ms(60));
            if ends {
                locked.desk.advance(ms(300));
            }
            locked.desk.control(&command);
            for output in [1, 2] {
                assert_eq!(red(&next(&locked, output)), 0, "{command:?}");
            }
            assert!(locked.desk.report().locked.1, "{command:?}");
        }
    }
}

#[test]
fn a_display_that_comes_while_the_desktop_leaves_never_shows_it() {
    let locked = Locked::open("works");
    leave(&locked);
    locked.desk.advance(ms(40));
    locked.desk.control(&Command::Connect { output: "640x480".into() });
    for _ in 0..10 {
        assert!(is_black(&next(&locked, 3)));
    }
    locked.until("it is locked", |report| report.locked.1);
}

#[test]
fn nothing_moves_in_front_of_a_fullscreen_window_or_with_reduced_motion() {
    for reduced in [false, true] {
        let mut locked = Locked::open("works");
        if reduced {
            locked.desk.control(&Command::Settings { toml: "[motion]\nreduced = true".into() });
        } else {
            let window = locked.windows[0].clone();
            window.toplevel.set_fullscreen(None);
            locked.app.sync();
            locked.app.ack(&window.xdg);
            locked.app.paint(&window.surface, (640, 480), RED);
            window.surface.commit();
            locked.app.sync();
        }
        locked.desk.advance(ms(1000));
        leave(&locked);
        for way in ["leaves", "comes"] {
            let mut steps = 0;
            for _ in 0..13 {
                let picture = next(&locked, 1);
                let red = |x, y| picture.at(x, y)[0];
                let edges = [red(4, 240), red(635, 240), red(320, 475)];
                assert!(edges.iter().all(|edge| edge.abs_diff(red(320, 240)) <= 1), "{way}, {reduced}: {edges:?}");
                steps += usize::from((0x40..0xd0).contains(&red(320, 240)));
            }
            assert!(steps >= 3, "{way}, {reduced}: {steps}");
            if way == "leaves" {
                locked.desk.advance(ms(1000));
                come(&locked);
            }
        }
    }
}

#[test]
fn a_frame_of_it_costs_one_pass_more_than_the_overview() {
    let locked = Locked::open("works");
    // The first one makes what is kept.
    for round in 0..2 {
        let leaves = locked.desk.cost(|| {
            leave(&locked);
            locked.desk.advance(ms(320));
        });
        locked.desk.advance(ms(1000));
        let comes = locked.desk.cost(|| {
            come(&locked);
            locked.desk.advance(ms(700));
        });
        locked.desk.advance(ms(1000));
        if round == 1 {
            let frames = leaves.frames.iter().chain(&comes.frames);
            budget!("arrival", "passes-in-a-frame", frames.map(|frame| frame.passes).max().unwrap() as u32);
        }
    }
}
