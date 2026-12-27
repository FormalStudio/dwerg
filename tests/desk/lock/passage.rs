//! The desktop on its way behind the lock and back: what is seen of it, who has the keys, and what ends it.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Cost, Desk, Image, Role, budget, golden};

use super::{A, ENTER, RED, SUPER, is_black, key, process::Locked, tap};
use crate::{
    overview::wallpaper,
    windows::{app, click, client::App, ms, shell, window_at},
};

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
    locked.at_once("its process is there", |report| report.surfaces.iter().any(|s| s.role == u32::from(Role::Lock)));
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

/// The button of the quick settings, which has the motion of the key and changes nothing when it is pressed again.
#[test]
fn the_shell_locks_as_the_key_does() {
    let locked = Locked::open("works");
    let mut shell = shell(&locked.desk);
    let desktop = shell.shell.clone().unwrap().get_desktop(&shell.handle, ());
    desktop.lock();
    shell.sync();
    assert_eq!(locked.desk.report().locked, (true, false));
    let steps: Vec<_> = (0..60)
        .map(|step| {
            if step == 5 {
                desktop.lock();
                shell.sync();
            }
            red(&next(&locked, 1))
        })
        .collect();
    let seen = steps.iter().filter(|step| (1..200).contains(*step)).count();
    assert!(steps.is_sorted_by(|a, b| a >= b) && seen >= 4, "{steps:?}");
    assert!(locked.desk.report().locked.1 && locked.is_green());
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

/// A window whose workspace went to another display behind the lock comes in by the way of the unlock alone.
#[test]
fn a_display_that_goes_right_before_the_unlock_has_no_other_one_slide() {
    let films = [1000, 0].map(|before| {
        let locked = Locked::open("works");
        let toml = "appearance.wallpaper = \"#203040\"\n[[display]]\nmodel = 'Headless 3'\nprimary = true";
        locked.desk.control(&Command::Settings { toml: toml.into() });
        locked.desk.control(&Command::Connect { output: "640x480".into() });
        locked.desk.advance(ms(1000));
        assert_eq!([1, 3].map(|output| red(&locked.desk.capture(output)) > 0), [false, true]);
        leave(&locked);
        locked.at_once("its process is there", |report| !report.surfaces.is_empty());
        locked.desk.advance(ms(2000 - before));
        locked.desk.control(&Command::Disconnect { output: 3 });
        locked.desk.advance(ms(before));
        come(&locked);
        // A switch takes less.
        let film: Vec<_> = (0..20).map(|_| next(&locked, 1)).collect();
        locked.desk.advance(ms(1000));
        assert!(red(&locked.desk.capture(1)) > 0);
        film
    });
    let other = films[0].iter().zip(&films[1]).position(|(long, just)| long != just);
    assert_eq!(other, None, "the first frame that is another one");
}

/// A moving edge can clear the middle in one frame. Follow all the red that is still in view.
fn coverage(picture: &Image) -> u8 {
    let pixels = picture.pixels.as_chunks::<4>().0;
    let total: u64 = pixels.iter().step_by(16).map(|[r, g, ..]| u64::from(r.saturating_sub(*g))).sum();
    (total / pixels.len().div_ceil(16) as u64) as u8
}

#[test]
fn it_turns_round_where_it_is() {
    for wait in [80, 160, 240] {
        let locked = Locked::open("works");
        leave(&locked);
        locked.desk.advance(ms(wait));
        let mut before = coverage(&locked.desk.capture(1));
        come(&locked);
        for frame in 0..40 {
            let now = coverage(&next(&locked, 1));
            assert!(before.abs_diff(now) < 90, "{wait} ms, frame {frame}: from {before} to {now}");
            before = now;
        }
        assert_eq!(locked.desk.capture(1).at(320, 240), WINDOW);
        leave(&locked);
        locked.desk.advance(ms(1000));
        come(&locked);
        locked.desk.advance(ms(wait));
        before = coverage(&locked.desk.capture(1));
        leave(&locked);
        for frame in 0..40 {
            let now = coverage(&next(&locked, 1));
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

/// The window of a display goes fullscreen there. Without the display it would be that of the workspace it was opened on, the
/// first one's for both.
fn fullscreen(locked: &mut Locked, display: usize) {
    let window = locked.windows[display].clone();
    window.toplevel.set_fullscreen(Some(&locked.app.outputs[display]));
    locked.app.sync();
    locked.app.ack(&window.xdg);
    locked.app.paint(&window.surface, (640, 480), RED);
    window.surface.commit();
    locked.app.sync();
}

/// A session in which nothing moves: with reduced motion, or with a fullscreen window on each display.
fn still(reduced: bool) -> Locked {
    let mut locked = Locked::open("works");
    if reduced {
        locked.desk.control(&Command::Settings { toml: "windows.round-corners = false\nmotion.reduced = true".into() });
    } else {
        (0..2).for_each(|display| fullscreen(&mut locked, display));
    }
    locked.desk.advance(ms(1000));
    locked
}

#[test]
fn nothing_moves_in_front_of_a_fullscreen_window_or_with_reduced_motion() {
    for reduced in [false, true] {
        let locked = still(reduced);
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
fn five_windows_on_each_display_stay_in_budget() {
    let mut locked = Locked::open_on("works", ["640x480@60", "960x720@120*1.5"]);
    for left in [0., 640.] {
        for (x, y) in [(25., 35.), (370., 55.), (110., 130.), (290., 230.)] {
            let at = (left + x, y);
            let window = window_at(&locked.desk, &mut locked.app, "more", at, (230, 180), RED);
            locked.windows.push(window);
        }
    }
    locked.desk.advance(ms(1000));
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
            let late = frames.clone().filter(|frame| frame.seen_at > frame.shown_at).count() as u32;
            let lost = missed(&leaves, ms(250)) + missed(&comes, ms(350));
            budget!("arrival", "missed-frames", late + lost);
            budget!("arrival", "passes-in-a-frame", frames.map(|frame| frame.passes).max().unwrap() as u32);
        }
    }
}

/// No picture of a window is left behind the clock, whatever its app does on the way.
#[test]
fn a_window_that_does_something_leaves_with_the_others() {
    for what in ["goes fullscreen", "opens", "minimizes", "closes"] {
        let mut locked = Locked::open("silent");
        // Only the one used last is over the bar when it goes fullscreen.
        click(&locked.desk, 100., 100.);
        leave(&locked);
        locked.desk.advance(ms(40));
        let mut steps = vec![red(&locked.desk.capture(1))];
        let window = locked.windows[0].clone();
        match what {
            "goes fullscreen" => fullscreen(&mut locked, 0),
            "opens" => drop(window_at(&locked.desk, &mut locked.app, "new", (0., 0.), (640, 480), RED)),
            "minimizes" => window.toplevel.set_minimized(),
            _ => {
                window.toplevel.destroy();
                window.xdg.destroy();
                window.surface.destroy();
            }
        }
        locked.app.sync();
        // From 40 ms through the first refresh after the 320 ms exit.
        steps.extend((0..17).map(|_| red(&next(&locked, 1))));
        assert!(steps.is_sorted_by(|a, b| a >= b), "{what}: {steps:?}");
        assert_eq!(steps.last(), Some(&0), "{what}: {steps:?}");
    }
}

#[test]
fn a_window_that_goes_fullscreen_on_the_way_back_comes_with_the_others() {
    let mut locked = Locked::open("works");
    click(&locked.desk, 100., 100.);
    leave(&locked);
    locked.desk.advance(ms(1000));
    come(&locked);
    locked.desk.advance(ms(34));
    let mut before = coverage(&locked.desk.capture(1));
    fullscreen(&mut locked, 0);
    for frame in 0..40 {
        let now = coverage(&next(&locked, 1));
        assert!(before.abs_diff(now) < 90, "frame {frame}: from {before} to {now}");
        before = now;
    }
    locked.desk.advance(ms(1000));
    let picture = locked.desk.capture(1);
    assert!([(0, 0), (639, 0), (320, 240), (639, 479)].iter().all(|(x, y)| picture.at(*x, *y) == WINDOW));
}

/// How much of the field above the folds lies in stripes of one colour, a long run across a row.
fn in_bands(picture: &Image) -> usize {
    let field = picture.part((picture.width / 5, picture.height / 16, picture.width * 2 / 5, picture.height / 5));
    let (pixels, _) = field.pixels.as_chunks::<4>();
    let rows = pixels.chunks_exact(field.width as usize);
    let spans = rows.flat_map(|row| row.chunk_by(|a, b| a == b));
    let flat: usize = spans.map(<[_]>::len).filter(|length| *length >= 32).sum();
    flat * 100 / pixels.len()
}

#[test]
fn the_sky_above_the_folds_has_no_bands_at_the_lock() {
    for style in ["light", "dark"] {
        let desk = Desk::start(&["1920x1200*2"]);
        let app = app(&desk);
        let locked = Locked::with("silent", desk, app, Vec::new());
        let file = dwerg_test::root().join(format!("packaging/backgrounds/loom-{style}.webp"));
        locked.desk.control(&Command::Wallpaper { path: Some(file) });
        locked.at_once("the wallpaper is there", |report| {
            locked.desk.advance(ms(0));
            report.wallpapers > 0
        });
        locked.desk.advance(ms(1000));
        leave(&locked);
        locked.desk.advance(ms(500));
        let picture = locked.desk.capture(1);
        let bands = in_bands(&picture);
        assert!(bands < 10, "{style}: {bands}% of the sky in bands of at least 32 pixels");
        locked.desk.advance(ms(17));
        assert!(picture == locked.desk.capture(1));
    }
}

/// Another wallpaper is there from the next frame on, as is black without one.
#[test]
fn a_wallpaper_that_changes_on_the_way_is_the_one_behind_the_lock() {
    for comes in [true, false] {
        let locked = Locked::open("silent");
        let hang = || {
            wallpaper::hang(&locked.desk, "blue.png", (640, 480), |_, _| [0, 0, 200, 255]);
            // It comes in several steps, for which the clock has to be asked but need not go on.
            locked.at_once("it is there", |report| {
                locked.desk.advance(ms(0));
                report.wallpapers > 0
            });
        };
        if !comes {
            hang();
            locked.desk.advance(ms(1000));
        }
        leave(&locked);
        locked.desk.advance(ms(60));
        if comes {
            hang();
        } else {
            locked.desk.control(&Command::Wallpaper { path: None });
        }
        for way in ["on the way", "at the lock"] {
            locked.desk.advance(ms(230));
            for output in [1, 2] {
                let blue = locked.desk.capture(output).at(320, 240)[2];
                assert!(if comes { (90..170).contains(&blue) } else { blue < 10 }, "{way}, {comes}: {blue}");
            }
        }
    }
}

#[test]
fn a_display_with_another_scale_ends_the_motion() {
    let scaled = |locked: &Locked, scale: f64| {
        let toml = format!("windows.round-corners = false\n[[display]]\nmodel = 'Headless 1'\nscale = {scale:?}");
        locked.desk.control(&Command::Settings { toml });
    };
    let locked = Locked::open("works");
    leave(&locked);
    locked.desk.advance(ms(60));
    scaled(&locked, 2.);
    for output in [1, 2] {
        assert_eq!(red(&next(&locked, output)), 0);
    }
    locked.desk.advance(ms(1000));
    come(&locked);
    locked.desk.advance(ms(60));
    scaled(&locked, 1.);
    let picture = next(&locked, 1);
    assert!([(1, 1), (320, 240), (638, 478)].iter().all(|(x, y)| picture.at(*x, *y) == WINDOW));
}

#[test]
fn several_turns_without_a_rest_leave_nothing_behind() {
    let locked = Locked::open("works");
    let there = || {
        let report = locked.desk.report();
        (report.scene, report.pictures)
    };
    let pictures = || [1, 2].map(|output| locked.desk.capture(output));
    let before = (there(), pictures());
    let mut turns = Vec::new();
    for _ in 0..4 {
        leave(&locked);
        let shows = |report: &dwerg_test::Report| report.surfaces.iter().filter(|s| s.picture.is_some()).count() == 2;
        locked.at_once("its process shows something", shows);
        locked.desk.advance(ms(200));
        come(&locked);
        // What that lock showed is gone, and the windows are still on their way.
        locked.desk.advance(ms(160));
        turns.push(there());
    }
    assert!(turns.iter().all(|turn| *turn == turns[0] && *turn != before.0), "{turns:?}");
    locked.desk.advance(ms(2000));
    assert_eq!(there(), before.0);
    assert!(pictures() == before.1);
}

#[test]
fn where_nothing_moves_it_is_over_with_the_pictures() {
    for (reduced, lasts) in [(false, 150), (true, 200)] {
        let locked = still(reduced);
        let before = locked.desk.report().scene.1;
        leave(&locked);
        locked.desk.advance(ms(lasts - 20));
        assert!(!locked.desk.report().locked.1);
        // It begins with the next frame, and the first one of the lock has to be shown.
        locked.desk.advance(ms(80));
        assert!(locked.desk.report().locked.1, "{reduced}");
        locked.desk.advance(ms(1000));
        come(&locked);
        locked.desk.advance(ms(lasts - 20));
        assert!(locked.desk.report().scene.1 > before);
        locked.desk.advance(ms(80));
        assert_eq!(locked.desk.report().scene.1, before, "{reduced}");
    }
}

/// Frames on one display cannot make up for a missed refresh on the other.
fn missed(cost: &Cost, moving: Duration) -> u32 {
    let mut lost = 0;
    for (output, rate) in [(1, 60), (2, 120)] {
        let steps = cost.frames.iter().filter(|frame| frame.output == output && frame.changed);
        let shown: Vec<_> = steps.map(|frame| Duration::from_nanos(frame.shown_at)).collect();
        let first = *shown.first().expect("the output moved");
        let steps = shown.iter().filter(|at| **at - first < moving).count();
        let expected = (moving.as_secs_f64() * f64::from(rate)).round() as u32;
        lost += expected.saturating_sub(steps as u32);
    }
    lost
}

#[test]
fn the_windows_come_from_their_own_edges_in_stacking_order() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut bar = shell(&desk);
    let panel = bar.part(Role::Panel, "", Some(0), (0, 32));
    bar.fill(&panel, (640, 32), 0xff19_1b23);
    let mut app = app(&desk);
    let places = [((70., 90.), RED), ((400., 100.), 0xfffa_8445), ((240., 290.), 0xffef_4680)];
    let windows = places
        .into_iter()
        .map(|(place, color)| window_at(&desk, &mut app, "secret", place, (180, 140), color))
        .collect();
    let locked = Locked::with("works", desk, app, windows);
    wallpaper::hang(&locked.desk, "sky.png", (640, 480), |x, y| [20, 38 + (x / 8) as u8, 92 + (y / 4) as u8, 255]);
    locked.at_once("the wallpaper is there", |report| {
        locked.desk.advance(ms(0));
        report.wallpapers > 0
    });
    locked.desk.advance(ms(1000));
    let before = locked.desk.capture(1);
    leave(&locked);
    locked.desk.advance(ms(85));
    golden!("lock", "leaving", locked.desk.capture(1));
    locked.at_once("both lock pictures", |report| {
        report.surfaces.iter().filter(|s| s.role == u32::from(Role::Lock) && s.picture.is_some()).count() == 2
    });
    locked.desk.advance(ms(500));
    tap(&locked.desk, A);
    locked.desk.advance(ms(500));
    assert!(locked.is_green());
    let edges = |picture: &Image| {
        let seen = |x, y| {
            let [red, green, ..] = picture.at(x, y);
            red.saturating_sub(green) > 30
        };
        [(0..480).any(|y| seen(1, y)), (0..480).any(|y| seen(638, y)), (0..640).any(|x| seen(x, 478))]
    };
    assert_eq!(edges(&locked.desk.capture(1)), [false; 3]);
    come(&locked);
    locked.desk.advance(ms(153));
    let first = locked.desk.capture(1);
    assert_eq!(edges(&first), [true, true, false]);
    locked.desk.advance(ms(80));
    let next = locked.desk.capture(1);
    assert!(edges(&next)[2]);
    golden!("lock", "coming", Image::row(&[first, next]));
    leave(&locked);
    locked.desk.advance(ms(85));
    golden!("lock", "turning", locked.desk.capture(1));
    locked.until("only the lock", |report| report.locked.1 && locked.is_green());
    come(&locked);
    locked.desk.advance(ms(1200));
    assert!(before == locked.desk.capture(1));
}

#[test]
fn the_layout_comes_back_without_asking_a_window_for_another_size() {
    for (layout, count) in [("free", 0), ("free", 1), ("dwindle", 5), ("scrolling", 6)] {
        let (desk, app, windows) = crate::tiling::arranged(layout, count);
        let mut locked = Locked::with("works", desk, app, windows);
        locked.desk.advance(ms(1000));
        let before = locked.desk.capture(1);
        let sizes =
            |locked: &Locked| locked.windows.iter().map(|w| crate::tiling::sizes(&locked.app, w)).collect::<Vec<_>>();
        let heard = sizes(&locked);
        leave(&locked);
        locked.until("only the lock", |report| report.locked.1 && locked.is_green());
        locked.desk.advance(ms(500));
        assert!(locked.is_green());
        come(&locked);
        locked.desk.advance(ms(1500));
        locked.app.sync();
        assert!(before == locked.desk.capture(1), "{layout}, {count} windows");
        for (before, after) in heard.iter().zip(sizes(&locked)) {
            let size = before.last().unwrap();
            assert!(after[before.len()..].iter().all(|sent| sent == size), "{layout}: {after:?}");
        }
    }
}

/// The kernel can take its time with the first picture of a display, as with the first of two on a dock.
#[test]
fn a_display_that_is_lit_only_after_the_motion_has_a_picture_of_the_lock() {
    for mirrors in [false, true] {
        let locked = Locked::open("works");
        if mirrors {
            let toml = "[[display]]\nmodel = 'Headless 3'\nuse = 'mirror'".into();
            locked.desk.control(&Command::Settings { toml });
        }
        let told = || locked.desk.report().first_pictures;
        locked.desk.control(&Command::Come { output: "640x480".into() });
        locked.desk.advance(ms(600));
        let before = told().len();
        assert!(before > 0, "{mirrors}");
        leave(&locked);
        locked.desk.advance(ms(100));
        let on_the_way = told().len();
        assert!(on_the_way > before, "{mirrors}: the first one was of the session");
        locked.desk.advance(ms(1000));
        assert!(told().len() > on_the_way && told().iter().all(|told| *told == (3, true)), "{mirrors}: {:?}", told());
        locked.desk.control(&Command::Lit { output: 3 });
        assert_eq!(locked.desk.capture(3).bounds(WINDOW), None, "{mirrors}");
        come(&locked);
        locked.desk.advance(ms(1000));
        assert_eq!(locked.desk.capture(3).at(320, 240) == WINDOW, mirrors);
    }
}

pub(super) fn log_out(desk: &Desk) -> App {
    let mut bar = shell(desk);
    let model = bar.shell.as_ref().unwrap().get_desktop(&bar.handle, ());
    model.end_session(dwerg_protocol::client::dwerg_desktop_v1::End::LogOut);
    bar.sync();
    bar
}

/// The 5 Hz display has drawn the last picture long before its next presentation.
#[test]
fn logout_waits_for_the_slower_display_and_keeps_its_picture_when_apps_go() {
    let mut locked = Locked::open_on("works", ["640x480@120", "640x480@5"]);
    locked.desk.advance(ms(1000));
    keys(&mut locked.app);
    let bar = log_out(&locked.desk);
    assert!(locked.desk.report().locked.0);
    tap(&locked.desk, A);
    assert_eq!(keys(&mut locked.app), 0);
    locked.at_once("both clocks", |r| r.surfaces.iter().filter(|s| s.picture.is_some()).count() >= 2);
    let begin = locked.desk.report().now;
    let report = locked.desk.until("the clock has reached both displays", |r| r.holding_session);
    assert!((320_000_000..600_000_000).contains(&(report.now - begin)));
    let last = report.frames.iter().rev().find(|frame| frame.output == 2 && frame.changed).unwrap();
    assert!(last.seen_at <= report.now, "{last:?}");
    assert!(locked.is_green());
    let before = [1, 2].map(|output| locked.desk.capture(output));
    drop((bar, locked.windows, locked.app));
    locked.desk.advance(ms(2000));
    assert_eq!(before, [1, 2].map(|output| locked.desk.capture(output)));
}

#[test]
fn logout_waits_at_most_six_hundred_milliseconds_even_when_asked_twice() {
    let mut locked = Locked::open("half");
    let mut bar = log_out(&locked.desk);
    locked.desk.advance(ms(300));
    let model = bar.shell.as_ref().unwrap().get_desktop(&bar.handle, ());
    model.end_session(dwerg_protocol::client::dwerg_desktop_v1::End::Restart);
    bar.sync();
    locked.desk.advance(ms(299));
    assert!(!locked.desk.report().holding_session);
    locked.desk.advance(ms(1));
    assert!(locked.desk.report().holding_session);
    locked.desk.advance(ms(9999));
    assert!(locked.desk.is_alive());
    locked.desk.advance(ms(1));
    let start = std::time::Instant::now();
    while locked.desk.is_alive() {
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(ms(10));
    }
}

#[test]
fn displays_that_go_off_before_a_log_out_is_refused_leave_the_session_locked() {
    for saver in [false, true] {
        for (waits, stays) in [(100, false), (2000, true)] {
            let locked = Locked::open("works");
            let settings =
                if saver { "power.screensaver = 10\nlock.on-screensaver = true" } else { "power.screen-off = 10" };
            locked.desk.control(&Command::Settings { toml: settings.into() });
            tap(&locked.desk, A);
            locked.desk.advance(ms(8500));
            let _bar = log_out(&locked.desk);
            locked.desk.advance(ms(700));
            assert!(locked.desk.report().holding_session);
            locked.desk.advance(ms(waits));
            assert_eq!(locked.desk.report().outputs[0].on, saver || !stays);
            locked.desk.control(&Command::EndRefused);
            assert_eq!(locked.desk.report().locked.0, stays);
        }
    }
}

/// Also on its way it is at its own edge, with nothing between the two.
#[test]
fn a_bar_that_hides_goes_and_comes_with_the_desktop_only_while_it_is_seen() {
    const BAR: [u8; 4] = [0x19, 0x1b, 0x23, 255];
    for (edge, last) in [("top", 0), ("bottom", 479)] {
        let desk = Desk::start(&["640x480", "640x480"]);
        let mut bar = shell(&desk);
        let panel = bar.part(Role::Panel, "", Some(0), (0, 32));
        bar.fill(&panel, (640, 32), 0xff19_1b23);
        let mut app = app(&desk);
        let windows = vec![window_at(&desk, &mut app, "secret", (0., 0.), (640, 480), RED)];
        let locked = Locked::with("works", desk, app, windows);
        let toml = format!("bar.hide = \"always\"\nbar.edge = \"{edge}\"");
        locked.desk.control(&Command::Settings { toml });
        locked.desk.advance(ms(1000));
        let rows = |picture: &Image| {
            let rows = (0..480).filter(|y| picture.at(320, *y) == BAR).count();
            assert!(rows == 0 || picture.at(320, last) == BAR, "{edge}: {rows} rows away from it");
            rows
        };
        let way = |there: usize| {
            leave(&locked);
            let mut goes = Vec::new();
            while !locked.desk.report().locked.1 {
                goes.push(rows(&next(&locked, 1)));
            }
            locked.until("only the lock", |report| report.locked.1 && locked.is_green());
            come(&locked);
            let comes: Vec<_> = (0..90).map(|_| rows(&next(&locked, 1))).collect();
            assert_eq!((goes[0], comes[89]), (there, there), "{edge}: {goes:?} {comes:?}");
            [goes, comes]
        };
        assert_eq!(way(0).concat().into_iter().max(), Some(0), "{edge}: it was hidden");

        locked.desk.control(&Command::Pointer { x: 320., y: f64::from(last) });
        for _ in 0..12 {
            let y = if last == 0 { -10. } else { 10. };
            locked.desk.control(&Command::PointerBy { x: 0., y });
            locked.desk.advance(ms(8));
        }
        locked.desk.advance(ms(500));
        for steps in way(32) {
            assert!(steps.iter().any(|rows| (1..32).contains(rows)), "{edge}: {steps:?}");
        }
    }
}

/// The GPU has just rested, so a frame of the monitor and one of the panel take longer together than a refresh of the monitor.
#[test]
fn a_variable_panel_comes_back_with_the_monitor_when_frames_are_slow() {
    let locked = Locked::open_on("works", ["640x480@120+vrr+steps+takes=0.5x4", "640x480@144+takes=0.5x3.5"]);
    leave(&locked);
    locked.desk.advance(ms(2000));
    locked.desk.control(&Command::Reset);
    come(&locked);
    locked.desk.advance(ms(1500));
    let report = locked.desk.report();
    for (output, most) in [(1, 30), (2, 22)] {
        let seen: Vec<_> =
            report.frames.iter().filter(|f| f.output == output && f.changed).map(|f| f.shown_at).collect();
        // The last one takes away what moved, after a while in which nothing is seen of that.
        let gap = seen.windows(2).take(40).map(|pair| (pair[1] - pair[0]) / 1_000_000).max();
        assert!(seen.len() > 25 && gap <= Some(most), "display {output}: {} frames, {gap:?} ms", seen.len());
    }
}
