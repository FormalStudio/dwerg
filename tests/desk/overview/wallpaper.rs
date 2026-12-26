//! The wallpaper, from its file to every output and workspace.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, golden};
use rustix::{
    fs::{CWD, FileType, Mode, mknodat},
    process::{Pid, Resource, Rlimit, prlimit},
};

use super::{SUPER, TWO, key, rest, view};
use crate::{costs::has_read, windows::ms};

const PLAIN: [u8; 4] = [36, 36, 41, 255];
/// More steps than a wallpaper takes to come in.
const FADE: usize = 60;

/// Writes a picture, and has the desktop show it.
pub fn hang(desk: &Desk, name: &str, (width, height): (u32, u32), color: impl Fn(u32, u32) -> [u8; 4]) -> PathBuf {
    let path = desk.dir().join(name);
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| color(x, y)).collect();
    golden::write(&path, &Image { width, height, pixels }).unwrap();
    desk.control(&Command::Wallpaper { path: Some(path.clone()) });
    path
}

/// Moves time on in small steps, and gives a pixel of an output in each, until it is the colour.
///
/// Only the worker, which makes the picture, takes real time. Once the fade has begun it has to end by the desk's clock,
/// since each step of it takes as long as the machine has other work.
pub fn becomes(desk: &Desk, output: u32, at: (u32, u32), color: [u8; 4]) -> Vec<[u8; 4]> {
    // An output that has shown nothing yet is empty, and its first frame is no fade.
    desk.frame();
    let (before, begin) = (desk.capture(output).at(at.0, at.1), Instant::now());
    let mut seen = Vec::new();
    let mut steps = 0;
    while seen.last() != Some(&color) {
        if seen.last().is_none_or(|now| *now == before) {
            assert!(begin.elapsed() < Duration::from_secs(30), "it does not come");
        } else {
            steps += 1;
            assert!(steps < FADE, "it does not get there: {:?}", seen.last());
        }
        desk.advance(ms(16));
        seen.push(desk.capture(output).at(at.0, at.1));
    }
    seen
}

#[test]
fn a_wallpaper_fades_in_over_what_was_there_and_never_flashes() {
    let desk = Desk::start(&["320x200"]);
    desk.frame();
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
    assert!(near(desk.capture(1).at(160, 100), PLAIN));
    for (name, color) in [("first.png", [200, 160, 80, 255]), ("second.png", [40, 90, 220, 255])] {
        let before = desk.capture(1).at(160, 100);
        hang(&desk, name, (320, 200), |_, _| color);
        let seen = becomes(&desk, 1, (160, 100), color);
        let between = seen.iter().filter(|now| **now != before && **now != color).count();
        assert!(between > 10, "{between} steps");
        for part in 0..3 {
            let way = |now: &[u8; 4]| (i32::from(now[part]) - i32::from(before[part])).abs();
            // Blending rounds each part of a colour by itself.
            assert!(seen.windows(2).all(|two| way(&two[1]) >= way(&two[0]) - 1), "{seen:?}");
        }
    }
    desk.control(&Command::Wallpaper { path: None });
    rest(&desk);
    assert!(near(desk.capture(1).at(160, 100), PLAIN));
}

/// Each pixel of the file is one of the larger display, and the smaller one has the middle of it in its own shape.
#[test]
fn every_output_has_it_sharp_and_in_its_own_shape() {
    let desk = Desk::start(&["320x320", "640x400@60*2"]);
    let color = |x: u32, y: u32| if (x + y).is_multiple_of(2) { [250, 0, 0, 255] } else { [0, 0, 250, 255] };
    hang(&desk, "checks.png", (640, 400), color);
    becomes(&desk, 2, (100, 100), color(100, 100));
    rest(&desk);
    let picture = desk.capture(2);
    assert!((0..400).all(|y| (0..640).all(|x| picture.at(x, y) == color(x, y))));

    let color = |x: u32, _| if (120..520).contains(&x) { [0, 200, 0, 255] } else { [250, 250, 250, 255] };
    hang(&desk, "edges.png", (640, 400), color);
    becomes(&desk, 1, (160, 160), [0, 200, 0, 255]);
    rest(&desk);
    let picture = desk.capture(1);
    assert_eq!([picture.at(2, 0), picture.at(317, 319)], [[0, 200, 0, 255]; 2]);
}

#[test]
fn a_new_workspace_and_a_new_display_have_it() {
    const COLOR: [u8; 4] = [200, 160, 80, 255];
    let desk = Desk::start(&["320x200"]);
    hang(&desk, "first.png", (320, 200), |_, _| COLOR);
    becomes(&desk, 1, (160, 100), COLOR);
    let _window = {
        let mut app = crate::windows::app(&desk);
        let window = app.window((40, 40), super::RED);
        (app, window)
    };
    key(&desk, SUPER, true);
    key(&desk, TWO, true);
    key(&desk, TWO, false);
    key(&desk, SUPER, false);
    // From the first moment on, also at the edge that comes in.
    for _ in 0..40 {
        desk.advance(ms(16));
        let row: Vec<_> = (0..320).map(|x| desk.capture(1).at(x, 190)).collect();
        // Between two desktops there is a gap of 100.
        assert!(row.iter().filter(|color| **color != COLOR).count() <= 101, "{row:?}");
    }
    desk.control(&Command::Connect { output: "400x300".into() });
    becomes(&desk, 2, (200, 150), COLOR);
    // In the overview it is the picture on the workspace.
    view(&desk, 1);
    rest(&desk);
    assert_eq!(desk.capture(2).at(200, 150), COLOR);
}

/// The second display has twice the pixels, and is not as high. A third one makes the whole wider, and takes that with it.
#[test]
fn one_picture_goes_over_all_displays() {
    let [red, green, blue, white] = [[200, 0, 0, 255], [0, 200, 0, 255], [0, 0, 200, 255], [255, 255, 255, 255]];
    let desk = Desk::start(&["800x600", "1600x1000@60*2"]);
    desk.control(&Command::Settings { toml: "[appearance]\nwallpaper-fit = \"span\"".into() });
    hang(&desk, "bands.png", (1600, 600), |x, _| [red, green, blue, white][x as usize / 400]);
    let is = |output: u32, x: u32, colors: [[u8; 4]; 2]| {
        let picture = desk.capture(output);
        // Nearer to where two meet, the filter goes beyond both.
        assert_eq!([picture.at(x - 8, 300), picture.at(x + 8, 300)], colors, "{output}: {x}");
    };
    let two = || {
        becomes(&desk, 1, (440, 300), green);
        becomes(&desk, 2, (840, 300), white);
        rest(&desk);
        is(1, 400, [red, green]);
        is(2, 800, [blue, white]);
    };
    two();
    desk.control(&Command::Connect { output: "400x300".into() });
    becomes(&desk, 1, (440, 300), red);
    becomes(&desk, 2, (840, 300), blue);
    becomes(&desk, 3, (200, 150), white);
    rest(&desk);
    is(1, 500, [red, green]);
    is(2, 400, [green, blue]);
    is(2, 1400, [blue, white]);
    desk.control(&Command::Disconnect { output: 3 });
    two();
}

/// The clock stands still while the worker makes the picture, so the wait for it cannot end first.
#[test]
fn a_display_on_its_way_is_lit_with_its_part_of_one_picture() {
    let [red, green] = [[200, 0, 0, 255], [0, 200, 0, 255]];
    let desk = Desk::start(&["800x600"]);
    desk.control(&Command::Settings { toml: "[appearance]\nwallpaper-fit = \"span\"".into() });
    hang(&desk, "halves.png", (1600, 600), |x, _| if x < 800 { red } else { green });
    becomes(&desk, 1, (700, 300), green);
    rest(&desk);
    let all = desk.report().sent[1] + 800 * 600 * 4;
    desk.control(&Command::Come { output: "800x600".into() });
    let begin = Instant::now();
    while desk.report().sent[1] < all {
        assert!(begin.elapsed() < Duration::from_secs(60), "it does not come");
        desk.advance(ms(0));
    }
    desk.advance(ms(60));
    assert_eq!([desk.capture(1).at(700, 300), desk.capture(2).at(100, 300)], [green, green]);
    desk.control(&Command::Lit { output: 2 });
    becomes(&desk, 1, (700, 300), red);
    assert_eq!(desk.capture(2).at(100, 300), green);
}

/// This display is 853 and a third logical pixels wide.
#[test]
fn one_picture_over_all_displays_reaches_the_last_pixel() {
    let desk = Desk::start(&["1280x800@60*1.5"]);
    desk.control(&Command::Settings { toml: "[appearance]\nwallpaper-fit = \"span\"".into() });
    hang(&desk, "white.png", (64, 64), |_, _| [255; 4]);
    becomes(&desk, 1, (640, 400), [255; 4]);
    rest(&desk);
    let picture = desk.capture(1);
    assert_eq!([picture.at(1279, 400), picture.at(640, 799), picture.at(1279, 799)], [[255; 4]; 3]);
}

/// Has the worker wait for a wallpaper, and gives what lets it have this file in its place.
pub fn hold(desk: &Desk, path: PathBuf) -> impl FnOnce() {
    let pipe = desk.dir().join("held");
    mknodat(CWD, &pipe, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    desk.control(&Command::Wallpaper { path: Some(pipe.clone()) });
    move || {
        // This waits until the worker has it open too.
        let held = fs::File::options().write(true).open(&pipe).unwrap();
        fs::rename(path, &pipe).unwrap();
        drop(held);
    }
}

/// The kernel ends a process that writes more to a file than it may.
#[test]
fn an_end_while_a_wallpaper_is_written_leaves_no_half_of_one() {
    let cache = tempfile::tempdir().unwrap();
    let files = |kept: bool| {
        let names = fs::read_dir(cache.path()).unwrap().map(|entry| entry.unwrap().path());
        names.filter(|path| path.extension().is_some_and(|name| name == "png") == kept).collect::<Vec<_>>()
    };
    let noise = |x: u32, y: u32| {
        let [r, g, b, _] = (y * 4000 + x).wrapping_mul(0x9e37_79b1).to_be_bytes();
        [r, g, b, 255]
    };
    let mut desk = Desk::with_cache(&["640x400"], cache.path());
    let most = Rlimit { current: Some(100_000), maximum: Some(100_000) };
    prlimit(Pid::from_raw(desk.pid() as i32), Resource::Fsize, most).unwrap();
    hang(&desk, "noise.png", (640, 400), noise);
    let begin = Instant::now();
    while desk.is_alive() {
        assert!(begin.elapsed() < Duration::from_secs(60), "it does not end");
        std::thread::sleep(ms(5));
    }
    assert_eq!((files(true).len(), files(false).len()), (0, 1), "it ended in the middle");

    let desk = Desk::with_cache(&["640x400"], cache.path());
    hang(&desk, "noise.png", (640, 400), noise);
    let begin = Instant::now();
    while files(true).is_empty() {
        assert!(begin.elapsed() < Duration::from_secs(60), "it is not kept");
        std::thread::sleep(ms(5));
    }
    golden::read(&files(true)[0]).unwrap();
}

/// The display is gone before the worker has made the picture for it: a pipe in the file's place holds it up until then.
#[test]
fn a_picture_for_a_display_that_is_gone_is_let_go() {
    const COLOR: [u8; 4] = [200, 160, 80, 255];
    let desk = Desk::start(&["320x200"]);
    let path = hang(&desk, "first.png", (640, 400), |_, _| COLOR);
    becomes(&desk, 1, (160, 100), COLOR);
    rest(&desk);
    let (aside, pipe) = (desk.dir().join("aside.png"), desk.dir().join("pipe"));
    mknodat(CWD, &pipe, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    fs::rename(&path, &aside).unwrap();
    fs::rename(&pipe, &path).unwrap();
    let all = desk.report().sent[1] + 1280 * 800 * 4;
    desk.control(&Command::Connect { output: "1280x800".into() });
    desk.advance(ms(1));
    // This waits until the worker has it open too.
    let held = fs::File::options().write(true).open(&path).unwrap();
    desk.control(&Command::Disconnect { output: 2 });
    fs::rename(&aside, &path).unwrap();
    drop(held);
    // The clock stands still, or the end of a fade would let go of it as well.
    let begin = Instant::now();
    while desk.report().sent[1] < all {
        assert!(begin.elapsed() < Duration::from_secs(60), "it does not come");
        desk.advance(ms(0));
    }
    assert_eq!(desk.report().wallpapers, 1);
}

#[test]
fn the_colour_behind_the_picture_is_the_users() {
    const COLOR: [u8; 4] = [200, 160, 80, 255];
    let desk = Desk::start(&["320x200"]);
    desk.frame();
    let set = |rest: &str| desk.control(&Command::Settings { toml: format!("[appearance]\n{rest}") });
    // Where there is no picture, also on a display that comes later.
    set("background-colour = \"#204060\"");
    becomes(&desk, 1, (160, 100), [32, 64, 96, 255]);
    desk.control(&Command::Connect { output: "400x300".into() });
    desk.frame();
    assert_eq!(desk.capture(2).at(200, 150), [32, 64, 96, 255]);
    // Beside one, at once with the change.
    hang(&desk, "small.png", (80, 80), |_, _| COLOR);
    set("background-colour = \"#204060\"\nwallpaper-fit = \"centre\"");
    becomes(&desk, 1, (160, 100), COLOR);
    rest(&desk);
    assert_eq!(desk.capture(1).at(10, 100), [32, 64, 96, 255]);
    set("background-colour = \"#603010\"\nwallpaper-fit = \"centre\"");
    becomes(&desk, 1, (10, 100), [96, 48, 16, 255]);
    assert_eq!(desk.capture(1).at(160, 100), COLOR);
}

/// The same picture fades from one place to the other.
#[test]
fn another_way_to_place_it_is_seen_at_once() {
    const COLOR: [u8; 4] = [200, 160, 80, 255];
    let desk = Desk::start(&["320x200"]);
    hang(&desk, "small.png", (80, 80), |_, _| COLOR);
    becomes(&desk, 1, (4, 4), COLOR);
    for (fit, left, top) in [("centre", 120, 60), ("fit", 60, 0)] {
        desk.control(&Command::Settings { toml: format!("[appearance]\nwallpaper-fit = \"{fit}\"") });
        becomes(&desk, 1, (left - 1, 100), PLAIN);
        rest(&desk);
        let picture = desk.capture(1);
        assert_eq!(
            [picture.at(left, 100), picture.at(319 - left, 199 - top), picture.at(320 - left, 100)],
            [COLOR, COLOR, PLAIN]
        );
    }
    desk.control(&Command::Settings { toml: "[appearance]\nwallpaper-fit = \"tile\"".into() });
    becomes(&desk, 1, (4, 4), COLOR);
}

#[test]
fn a_file_that_is_no_picture_is_a_line_in_the_log() {
    const COLOR: [u8; 4] = [200, 160, 80, 255];
    let mut desk = Desk::start(&["320x200"]);
    hang(&desk, "first.png", (320, 200), |_, _| COLOR);
    becomes(&desk, 1, (160, 100), COLOR);
    let path = desk.dir().join("broken.png");
    fs::write(&path, b"\x89PNG\r\n\x1a\nno more").unwrap();
    for path in [path, desk.dir().join("nowhere.jpg")] {
        desk.control(&Command::Wallpaper { path: Some(path.clone()) });
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let begin = Instant::now();
        while !desk.log().contains(&name) {
            assert!(begin.elapsed() < Duration::from_secs(30), "no word of {name}");
            desk.advance(ms(16));
        }
        rest(&desk);
        assert_eq!(desk.log().matches(&name).count(), 1);
        assert_eq!(desk.capture(1).at(160, 100), COLOR);
    }
    assert!(desk.is_alive());
}

/// It is read and scaled by another thread than the one that answers everybody, and goes to the GPU in parts.
#[test]
fn a_large_wallpaper_holds_nothing_up() {
    const SIZE: usize = 2560 * 1440 * 4;
    // A virtual clock would do all that is due at one moment in one turn.
    let desk = Desk::with(DeskOptions { outputs: vec!["2560x1440".into()], clock: ClockKind::Real, shell: vec![] });
    // Its file is millions of bytes, beside which all else that the first thread reads is nothing.
    let noise = |x: u32, y: u32| {
        let mixed = (y * 3000 + x).wrapping_mul(0x9e37_79b1);
        let [r, g, b, _] = (mixed ^ (mixed >> 15)).wrapping_mul(0x85eb_ca77).to_be_bytes();
        [r, g, b, 255]
    };
    let compositor = desk.pid();
    // The first thread of a process has its number.
    let read = || [None, Some(compositor)].map(|thread| has_read(compositor, thread));
    let before = read();
    let path = hang(&desk, "large.png", (3000, 2000), noise);
    let sent = desk.until("the wallpaper is at the GPU", |report| report.sent[1] >= SIZE).sent;
    let after = read();
    let file = path.metadata().unwrap().len();
    let [all, main] = [0, 1].map(|i| after[i] - before[i]);
    println!("{all} bytes of {file} were read, {main} of them by the first thread, and {sent:?} were sent");
    assert!(all >= file && main < file / 10);
    assert!(sent[0] <= 1 << 20 && sent[1] == SIZE);
}

/// What text on a colour is held against, as WCAG has it.
fn contrast_with_white(color: [u8; 4]) -> f64 {
    let part = |i: usize| {
        let v = f64::from(color[i]) / 255.;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055_f64).powf(2.4) }
    };
    1.05 / (0.2126 * part(0) + 0.7152 * part(1) + 0.0722 * part(2) + 0.05)
}

#[test]
fn white_text_beside_the_workspaces_is_readable_over_any_wallpaper_and_all_the_way() {
    const WHITE: [u8; 4] = [255; 4];
    let desk = Desk::start(&["1280x800"]);
    hang(&desk, "white.png", (1280, 800), |_, _| WHITE);
    becomes(&desk, 1, (640, 400), WHITE);
    view(&desk, 1);
    let mut last = 0;
    // Where the dash is, from when the workspace has left that.
    for _ in 0..40 {
        desk.advance(ms(16));
        let color = desk.capture(1).at(640, 780);
        if color != WHITE && color[0] < 200 {
            assert!(contrast_with_white(color) > 4.5, "{color:?}");
            last = color[0];
        }
    }
    assert!((85..=92).contains(&last), "the wallpaper is seen: {last}");
}

/// A sharp edge in the picture is a soft one behind the workspaces, and none without blur.
#[test]
fn the_wallpaper_behind_the_workspaces_is_blurred_once_and_as_strong_as_the_settings_say() {
    let desk = Desk::start(&["1280x800"]);
    let half = |x: u32, _| if x < 640 { [0, 0, 0, 255] } else { [255, 255, 255, 255] };
    hang(&desk, "halves.png", (1280, 800), half);
    becomes(&desk, 1, (1000, 400), half(1000, 0));
    let open = desk.cost(|| {
        view(&desk, 1);
        rest(&desk);
    });
    golden!("desktop", "backdrop", desk.capture(1));
    let row = |desk: &Desk| (600..680).map(|x| desk.capture(1).at(x, 780)[0]).collect::<Vec<_>>();
    let soft = row(&desk);
    assert!(soft.windows(2).all(|two| two[1] >= two[0] && two[1] - two[0] <= 3), "{soft:?}");
    assert!(soft[79] - soft[0] > 60, "{soft:?}");
    view(&desk, 0);
    // Long enough for everything that nobody uses to be let go.
    desk.advance(ms(15_000));
    let again = desk.cost(|| {
        view(&desk, 1);
        rest(&desk);
    });
    let passes = [&open, &again].map(|cost| cost.passes() - cost.frames.len() as u32);
    // Both have a small copy of the wallpaper for the workspace beside this one, which is let go in between.
    assert_eq!(passes[0] - passes[1], 7, "blurred once: {passes:?}");

    desk.control(&Command::Settings { toml: "[appearance]\nblur = 0.5".into() });
    rest(&desk);
    let less = row(&desk);
    assert!((30..45).contains(&(less[79] - less[0])), "{less:?}");
    desk.control(&Command::Settings { toml: "[appearance]\nblur = 0".into() });
    rest(&desk);
    assert_eq!(row(&desk), [24; 80]);
}

/// While the overview is open, one fades to the other and the picture never gets darker or lighter than both.
#[test]
fn another_wallpaper_fades_in_behind_the_open_overview() {
    let desk = Desk::start(&["1280x800"]);
    hang(&desk, "grey.png", (1280, 800), |_, _| [100, 100, 100, 255]);
    becomes(&desk, 1, (640, 400), [100, 100, 100, 255]);
    view(&desk, 1);
    rest(&desk);
    let behind = |desk: &Desk| desk.capture(1).at(640, 790)[0];
    let before = behind(&desk);
    hang(&desk, "white.png", (1280, 800), |_, _| [255; 4]);
    let begin = Instant::now();
    while desk.capture(1).at(640, 400) == [100, 100, 100, 255] {
        assert!(begin.elapsed() < Duration::from_secs(30), "it does not come");
        desk.advance(ms(16));
    }
    let mut seen = vec![behind(&desk)];
    while desk.capture(1).at(640, 400) != [255; 4] {
        assert!(seen.len() < FADE, "it does not get there: {seen:?}");
        desk.advance(ms(16));
        seen.push(behind(&desk));
    }
    rest(&desk);
    let after = behind(&desk);
    assert!(after > before + 30, "{before} {after}");
    assert!(seen.is_sorted() && seen.iter().all(|now| (before..=after).contains(now)), "{seen:?}");
}

/// Next to it the shadow is darkest. What is lighter there is a line of the backdrop inside the workspace.
#[test]
fn the_wallpaper_of_a_workspace_reaches_its_edges_at_every_size() {
    for output in ["1280x960@60*2", "1280x800", "1366x768", "1920x1200*1.5", "1000x700*1.25"] {
        let desk = Desk::start(&[output]);
        hang(&desk, "white.png", (1000, 800), |_, _| [255; 4]);
        becomes(&desk, 1, (500, 400), [255; 4]);
        view(&desk, 1);
        rest(&desk);
        let picture = desk.capture(1);
        let (width, height) = (picture.width, picture.height);
        let row: Vec<_> = (0..width).map(|x| picture.at(x, height / 2)[0]).collect();
        let column: Vec<_> = (0..height).map(|y| picture.at(width / 2, y)[0]).collect();
        for line in [&row, &column] {
            let begin = line.iter().position(|v| *v == 255).unwrap();
            let end = begin + line[begin..].iter().position(|v| *v != 255).unwrap();
            assert!(line[begin - 1] <= line[begin - 5], "{output}: {begin}");
            assert!(line[end] <= line[end + 4], "{output}: {:?}", &line[end..end + 5]);
        }
    }
}

/// When memory runs out, what can be made again is given back first, and the picture is the same after that.
#[test]
fn a_frame_that_finds_no_memory_gives_back_what_can_be_made_again() {
    let shows = |options: &str| {
        let desk = Desk::start(&[&format!("1280x800{options}")]);
        hang(&desk, "halves.png", (1280, 800), |x, _| if x < 640 { [0, 0, 0, 255] } else { [255; 4] });
        becomes(&desk, 1, (1000, 400), [255; 4]);
        view(&desk, 1);
        rest(&desk);
        view(&desk, 0);
        desk.advance(ms(15_000));
        let before = desk.report().frames.len();
        let again = desk.cost(|| {
            view(&desk, 1);
            rest(&desk);
        });
        (before, again.passes() - again.frames.len() as u32, desk.capture(1))
    };
    let (before, passes, picture) = shows("");
    let (_, more, same) = shows(&format!("+fails={}x1", before + 1));
    assert_eq!(more - passes, 6, "drawn small, halved, and two passes down and two up: it is blurred once more");
    assert!(picture.pixels == same.pixels);
}
