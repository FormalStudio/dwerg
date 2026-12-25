//! The wallpaper, from its file to every output and workspace.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Image, golden};

use super::{SUPER, TWO, key, rest, view};
use crate::windows::ms;

const PLAIN: [u8; 4] = [36, 36, 41, 255];

/// Writes a picture, and has the desktop show it.
pub fn hang(desk: &Desk, name: &str, (width, height): (u32, u32), color: impl Fn(u32, u32) -> [u8; 4]) -> PathBuf {
    let path = desk.dir().join(name);
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| color(x, y)).collect();
    golden::write(&path, &Image { width, height, pixels }).unwrap();
    desk.control(&Command::Wallpaper { path: Some(path.clone()) });
    path
}

/// Moves time on in small steps, and gives the middle of an output in each, until it is the colour or time is up.
pub fn becomes(desk: &Desk, output: u32, at: (u32, u32), color: [u8; 4]) -> Vec<[u8; 4]> {
    let begin = Instant::now();
    let mut seen = Vec::new();
    while seen.last() != Some(&color) {
        assert!(begin.elapsed() < Duration::from_secs(30), "it is not there: {:?}", seen.last());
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

#[test]
fn a_file_that_is_no_picture_is_a_line_in_the_log() {
    const COLOR: [u8; 4] = [200, 160, 80, 255];
    let mut desk = Desk::start(&["320x200"]);
    hang(&desk, "first.png", (320, 200), |_, _| COLOR);
    becomes(&desk, 1, (160, 100), COLOR);
    let path = desk.dir().join("broken.png");
    std::fs::write(&path, b"\x89PNG\r\n\x1a\nno more").unwrap();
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

/// The compositor answers all the while, and never works on it for longer than a frame at 60 Hz allows.
#[test]
fn a_large_wallpaper_holds_nothing_up() {
    let desk = Desk::with(DeskOptions { outputs: vec!["2560x1440".into()], clock: ClockKind::Real, shell: vec![] });
    let noise = |x: u32, y: u32| [((x * 7) ^ (y * 13)) as u8, ((x * 3) ^ y) as u8, (x ^ (y * 5)) as u8, 255];
    let (width, height) = (5000, 3000);
    let pixels = (0..height).flat_map(|y| (0..width).flat_map(move |x| noise(x, y))).collect();
    let image = Image { width, height, pixels };
    let path = desk.dir().join("large.png");
    golden::write(&path, &image).unwrap();
    // What it had of a processor, since the time on a clock is also that of all else on the computer.
    let thread = format!("/proc/{0}/task/{0}/schedstat", desk.pid());
    let worked = || {
        let ran = std::fs::read_to_string(&thread).unwrap();
        Duration::from_nanos(ran.split_whitespace().next().unwrap().parse().unwrap())
    };
    let before = desk.report().frames.len();
    desk.control(&Command::Wallpaper { path: Some(path) });
    let mut waits = Vec::new();
    let begin = Instant::now();
    // The first frame after this is the one with the picture in it.
    while desk.report().frames.len() == before {
        assert!(begin.elapsed() < Duration::from_secs(30));
        let asked = worked();
        desk.control(&Command::Pointer { x: 10., y: 10. });
        waits.push(worked() - asked);
        std::thread::sleep(ms(1));
    }
    waits.sort_unstable();
    let late = waits[waits.len() * 99 / 100];
    println!("{} answers, 99 of 100 for {late:?}, the longest {:?}", waits.len(), waits.last());
    assert!(waits.len() > 50 && late < ms(8), "{} answers, {late:?}", waits.len());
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
    let mut seen = Vec::new();
    let begin = Instant::now();
    while desk.capture(1).at(640, 400) != [255; 4] {
        assert!(begin.elapsed() < Duration::from_secs(30));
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
