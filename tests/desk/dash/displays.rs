//! The dash on several displays, also on those that come and go.

use std::{fs, os::unix::fs::PermissionsExt};

use dwerg_comp::control::Command;
use dwerg_test::{Role, Window, golden};
use tempfile::TempDir;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

use super::{ACROSS, APPS, let_go, pinned, pins};
use crate::{
    guests::nested::Nested,
    stage::*,
    windows::{self, client::App, ms, rgba},
};

const SIZE: &str = "960x640";
/// The middles of the second pinned app and of the one that runs, after three pinned ones, on a display of that size.
const SECOND: f64 = 407.5;
const RUNS: f64 = 551.5;
/// A wallpaper that only the workspaces in the overview have the colour of. What is behind them is darker.
const PAPER: u32 = 0xff20_a040;
const PAPERED: &str = "appearance.wallpaper = \"#20a040\"\n";
const COLUMN: &str =
    "workspaces.displays = \"together\"\nworkspaces.count = 2\nworkspaces.free-direction = \"vertical\"";
const SHIFT: u32 = 42;

impl Stage {
    /// The displays that there are, each of which has one dash, in the middle and 12 above the edge.
    fn with_a_dash(&self, sizes: &[(f64, f64)]) -> Vec<u32> {
        let report = self.desk.report();
        let numbers: Vec<_> = report.outputs.iter().map(|output| output.number).collect();
        assert_eq!(numbers.len(), sizes.len(), "{numbers:?}");
        let dashes: Vec<_> = report.surfaces.iter().filter(|s| s.role == u32::from(Role::Dash)).collect();
        for (number, (width, height)) in numbers.iter().zip(sizes) {
            let there: Vec<_> = dashes.iter().filter(|dash| dash.output == *number).collect();
            assert_eq!(there.len(), 1, "dashes on display {number}");
            let [x, y, wide, high] = there[0].rect.expect("a dash with a picture");
            assert!((x + wide / 2. - width / 2.).abs() <= 1. && wide > 200., "display {number}: {x}, {wide}");
            assert_eq!(y + high, height - 12., "display {number}");
        }
        assert_eq!(dashes.len(), numbers.len(), "one is left of a display that is gone");
        numbers
    }

    fn say(&self, toml: &str) {
        self.desk.control(&Command::Settings { toml: format!("{PAPERED}{toml}") });
        self.settle();
    }

    fn high(&self, output: u32) -> [f64; 2] {
        let report = self.desk.report();
        let dash = report.surfaces.iter().find(|s| s.role == u32::from(Role::Dash) && s.output == output).unwrap();
        let [_, top, _, height] = dash.rect.unwrap();
        [top, height]
    }

    /// No workspace on a display reaches under its dash, as it is drawn there.
    fn is_clear(&self, output: u32) {
        let scale = self.desk.report().outputs.iter().find(|o| o.number == output).unwrap().scale;
        let [_, top, _, height] = self.desk.capture(output).bounds(rgba(PAPER)).expect("a workspace");
        let [dash, _] = self.high(output);
        assert!(
            height / scale > 100. && (top + height) / scale < dash,
            "{top}, {height} at {scale}, the dash at {dash}"
        );
    }

    fn all_alike(&self, count: usize) -> Vec<u32> {
        let numbers = self.with_a_dash(&vec![(960., 640.); count]);
        let first = self.foot(numbers[0], 100);
        for number in &numbers[1..] {
            assert!(self.foot(*number, 100) == first, "the dash of display {number} looks different");
        }
        numbers
    }

    /// A window on the display with the pointer.
    fn opens(&self, name: &str) -> Window {
        let mut app = self.app.borrow_mut();
        let window = app.window(&format!("org.example.{name}"), (400, 300), 0xff80_8080);
        app.sync();
        window
    }

    /// The display of the window with the focus.
    fn used_on(&self) -> u32 {
        let report = self.desk.report();
        let (window, ..) = report.windows.last().unwrap();
        report.on.iter().find(|(id, ..)| id == window).unwrap().2
    }

    /// The workspace above or below the active one, as it is drawn: left, top, width and height on the display.
    fn beside(&self, output: u32) -> Option<[f64; 4]> {
        let image = self.desk.capture(output);
        let middle = image.width / 2;
        let is_paper = |x: u32, y: u32| image.at(x, y) == rgba(PAPER);
        let sides = |y: u32| {
            let left = (0..middle).rev().take_while(|x| is_paper(*x, y)).count() as u32;
            (middle - left, left + (middle..image.width).take_while(|x| is_paper(*x, y)).count() as u32)
        };
        let is_narrow = |y: &u32| is_paper(middle, *y) && sides(*y).1 < image.width / 5;
        let rows: Vec<_> = (0..image.height).filter(is_narrow).collect();
        let (top, bottom) = (*rows.first()?, *rows.last()? + 1);
        let (left, width) = sides((top + bottom) / 2);
        Some([left, top, width, bottom - top].map(f64::from))
    }

    /// What an app was started with, once it was.
    fn token_of(&self, name: &str) -> String {
        self.starts(name);
        fs::read_to_string(self.folder().join(name)).unwrap()
    }

    /// The display that a window opens on whose app was given a token.
    fn opens_with(&self, token: &str, app: &mut App) -> u32 {
        let before = self.desk.report().on;
        let window = app.bare_window();
        window.toplevel.set_app_id("org.example.Videos".into());
        app.bind::<XdgActivationV1>().activate(token.into(), &window.surface);
        app.paint(&window.surface, (400, 300), 0xff80_8080);
        window.surface.commit();
        app.sync();
        let now = self.desk.report().on;
        now.iter().find(|(id, ..)| before.iter().all(|(known, ..)| known != id)).expect("a new window").2
    }
}

/// Programs for the apps of a scene, which then leave the token that they were started with.
fn tokens() -> (TempDir, String) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("touch");
    let text = r#"printf %s "$XDG_ACTIVATION_TOKEN" > "$1.part"; mv "$1.part" "$1""#;
    fs::write(&file, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("PATH={}:/usr/bin:/bin", folder.path().display());
    (folder, path)
}

fn scene<'a>(outputs: &'a [&'a str], settings: &'a str) -> Scene<'a> {
    Scene { outputs, settings, apps: &APPS, ..Scene::default() }
}

#[test]
fn every_display_has_the_dash_in_the_overview() {
    let settings = pinned(3, "");
    let stage = scene(&[SIZE, SIZE, SIZE], &settings).open();
    let closed = [1, 2, 3].map(|output| stage.foot(output, 100));
    stage.overview(1);
    assert_eq!(stage.all_alike(3), [1, 2, 3]);
    assert!([1, 2, 3].iter().zip(&closed).all(|(output, closed)| stage.foot(*output, 100) != *closed));
    stage.overview(2);
    stage.all_alike(3);
    stage.overview(0);
    assert!([1, 2, 3].map(|output| stage.foot(output, 100)) == closed, "none is left on the desktop");
}

#[test]
fn a_dash_is_as_large_as_its_display_has_room_for() {
    let settings = pinned(6, "");
    let stage = scene(&["1920x1080", "800x600", "2560x1440@60*2"], &settings).open();
    stage.overview(1);
    stage.with_a_dash(&[(1920., 1080.), (800., 600.), (1280., 720.)]);
    let [large, small] = [1, 2].map(|output| stage.high(output)[1]);
    assert!(large > small, "{large} and {small}");
}

#[test]
fn displays_get_and_lose_their_dash_while_the_shell_runs() {
    let settings = pinned(3, "");
    let stage = scene(&[SIZE], &settings).open();
    let comes = || {
        stage.desk.control(&Command::Connect { output: SIZE.into() });
        stage.settle();
    };
    let goes = |output: u32| {
        stage.desk.control(&Command::Disconnect { output });
        stage.settle();
    };
    comes();
    stage.overview(1);
    assert_eq!(stage.all_alike(2), [1, 2]);
    // The overview is open from here on.
    comes();
    assert_eq!(stage.all_alike(3), [1, 2, 3]);
    goes(1);
    assert_eq!(stage.all_alike(2), [2, 3], "the first one is gone");
    goes(3);
    assert_eq!(stage.all_alike(1), [2]);
    comes();
    let [_, last] = stage.all_alike(2)[..] else { panic!("two displays") };
    goes(2);
    assert_eq!(stage.all_alike(1), [last]);
}

#[test]
fn a_click_on_the_dash_acts_on_its_display() {
    let settings = pinned(3, "");
    let stage = Scene { windows: &[], ..scene(&[SIZE, SIZE], &settings) }.open();
    let _first = stage.opens("Notes");
    stage.point(960. + 320., 300.);
    let _second = stage.opens("Notes");
    assert_eq!(stage.used_on(), 2);
    for on in [1, 2, 1] {
        stage.overview(1);
        stage.point(f64::from(on - 1) * 960. + RUNS, ACROSS);
        stage.click(LEFT);
        assert_eq!(stage.used_on(), on, "it goes to the window that is there");
    }

    let closed = stage.foot(2, 100);
    stage.overview(1);
    stage.point(960. + SECOND, ACROSS);
    stage.click(LEFT);
    stage.starts("Videos");
    assert!(stage.foot(2, 100) == closed, "the overview is closed");
    let _video = stage.opens("Videos");
    assert!(stage.in_front("Videos"));
    assert_eq!(stage.used_on(), 2, "what it starts opens there");

    // The other display has no window of that app, so its dash goes to the one that there is.
    stage.overview(1);
    stage.point(SECOND, ACROSS);
    stage.click(LEFT);
    assert!(stage.in_front("Videos"));
    assert_eq!(stage.used_on(), 2);
}

#[test]
fn the_menu_opens_over_the_dash_that_was_pressed() {
    let settings = pinned(3, "");
    let stage = scene(&[SIZE, SIZE], &settings).open();
    stage.overview(1);
    stage.point(960. + SECOND, 300.);
    let before = [1, 2].map(|output| stage.desk.capture(output));
    stage.desk.control(&Command::Pointer { x: 960. + SECOND, y: ACROSS });
    stage.click(RIGHT_BUTTON);
    assert!(stage.desk.capture(1) == before[0], "nothing opens on the other display");
    let [left, top, width, _] = changed(&before[1], &stage.desk.capture(2));
    assert!(top < 500 && left < SECOND as i64 && left + width > SECOND as i64, "{left}, {top}, {width}");
}

#[test]
fn the_overview_of_a_second_display() {
    for look in ["light", "dark"] {
        let settings = pinned(3, "").replace("dark", look);
        let stage = Scene { windows: &[], ..scene(&[SIZE, SIZE], &settings) }.open();
        stage.point(960. + 320., 300.);
        let _window = stage.opens("Notes");
        stage.overview(1);
        golden!("shell", &format!("dash-second-display-{look}"), stage.desk.capture(2));
    }
}

#[test]
fn a_low_display_has_its_workspace_above_the_dash() {
    let settings = pinned(3, "");
    for low in ["640x360", "1280x720@60*2"] {
        let stage = scene(&[SIZE, low], &settings).open();
        stage.say("");
        stage.overview(1);
        stage.with_a_dash(&[(960., 640.), (640., 360.)]);
        stage.is_clear(1);
        stage.is_clear(2);
    }
    // Icons as large as they can be on a display that has just the height for them.
    let settings = pinned(3, "").replace("dock.pinned", "dock.icon-size = 96\ndock.pinned");
    let stage = scene(&["1600x900", "1600x900"], &settings).open();
    stage.overview(1);
    stage.say("dock.icon-size = 96");
    assert_eq!([1, 2].map(|output| stage.high(output)[1]), [132.; 2]);
    stage.is_clear(1);
    stage.is_clear(2);
}

#[test]
fn the_next_workspace_of_a_column_can_be_pressed_and_dropped_on_above_the_dash() {
    let settings = pinned(3, "");
    for output in [1, 2] {
        let stage = Scene { windows: &[], ..scene(&[SIZE, SIZE], &settings) }.open();
        stage.say(COLUMN);
        let left = f64::from(output - 1) * 960.;
        stage.point(left + 320., 300.);
        let _window = stage.opens("Notes");
        let [was] = stage.desk.report().on[..] else { panic!("one window") };
        assert_eq!(was.2, output);
        stage.overview(1);
        let [x, y, width, height] = stage.previews().pop().unwrap().map(|side| side as f64);
        stage.settle();
        let next = |below: bool| {
            [1, 2].map(|output| {
                stage.is_clear(output);
                let card = stage.beside(output).expect("another workspace");
                let [dash, _] = stage.high(output);
                assert!(card[3] > 25. && card[1] + card[3] < dash, "{card:?} on {output}, the dash at {dash}");
                assert_eq!(card[1] > 320., below, "{card:?} on {output}");
                (f64::from(output - 1) * 960. + card[0] + card[2] / 2., card[1] + card[3] / 2.)
            })[output as usize - 1]
        };

        // Let go at once: held there, the window would bring that workspace to the front.
        let (to, from) = (next(true), (left + x + width / 2., y + height / 2.));
        let point = |(x, y): (f64, f64)| {
            stage.desk.control(&Command::Pointer { x, y });
            stage.desk.advance(ms(50));
        };
        point(from);
        stage.desk.control(&Command::Button { code: LEFT, pressed: true });
        point((from.0 + 4., from.1 - 6.));
        point(to);
        stage.button(false);
        stage.settle();
        let [now] = stage.desk.report().on[..] else { panic!("one window") };
        assert_eq!((now.0, now.2), (was.0, output));
        assert_ne!(now.1, was.1, "the window is on the workspace that it was let go on");

        let (x, y) = next(true);
        stage.point(x, y);
        stage.click(LEFT);
        stage.overview(1);
        stage.settle();
        // The one that was pressed is the active one now, and the first is above it.
        let (x, y) = next(false);
        stage.point(x, y);
        stage.click(LEFT);
        stage.overview(1);
        stage.settle();
        next(true);
    }
}

/// The pointer is on the first display all the time, and the apps are started with keys.
#[test]
fn what_the_dash_of_another_display_starts_opens_there() {
    let (_programs, path) = tokens();
    let settings = pinned(3, "dock.click = \"new-window\"");
    // By Enter, and by the first row of the menu of an app without a window.
    for first in [&[ENTER][..], &[MENU, ENTER]] {
        let scene = scene(&[SIZE, SIZE], &settings);
        let stage = Scene { windows: &[], environment: &[&path], ..scene }.open();
        let starts = |keys: &[u32]| {
            fs::remove_file(stage.folder().join("Videos")).ok();
            stage.overview(1);
            // The three and the button of the first dash, and then to the second app of the next.
            (0..5).for_each(|_| stage.key(TAB));
            stage.key(RIGHT);
            keys.iter().for_each(|key| stage.key(*key));
            stage.token_of("Videos")
        };
        let mut app = windows::app(&stage.desk);
        assert_eq!(stage.opens_with(&starts(first), &mut app), 2, "{first:?}");
        // It runs, and opens one more window: in the menu that is below the one that there is.
        let more = if first.len() == 1 { first } else { &[MENU, DOWN, ENTER] };
        assert_eq!(stage.opens_with(&starts(more), &mut app), 2, "one more by {more:?}");
    }
}

#[test]
fn an_app_that_takes_long_opens_where_it_was_started_while_that_display_is_there() {
    let (_programs, path) = tokens();
    let settings = pinned(3, "");
    for knows_tokens in [true, false] {
        let scene = scene(&[SIZE, SIZE], &settings);
        let stage = Scene { windows: &[], environment: &[&path], ..scene }.open();
        let starts = || {
            fs::remove_file(stage.folder().join("Videos")).ok();
            stage.overview(1);
            // No app runs, so all are 40 nearer to the right.
            stage.point(960. + SECOND + 40., ACROSS);
            stage.click(LEFT);
            let token = stage.token_of("Videos");
            stage.point(320., 300.);
            stage.desk.advance(ms(5_000));
            token
        };
        let opens = |token: &str| {
            if knows_tokens {
                return stage.opens_with(token, &mut windows::app(&stage.desk));
            }
            let nested = Nested::start_with(&stage.desk, &[("XDG_ACTIVATION_TOKEN", token)]);
            let report = stage.desk.report();
            let (window, ..) = report.windows.iter().find(|(_, app, _)| app == "dwerg").unwrap();
            let on = report.on.iter().find(|(id, ..)| id == window).unwrap().2;
            drop(nested);
            stage.desk.until("it is gone", |report| report.windows.iter().all(|(_, app, _)| app != "dwerg"));
            on
        };
        assert_eq!(opens(&starts()), 2);
        let token = starts();
        stage.desk.control(&Command::Disconnect { output: 2 });
        stage.settle();
        assert_eq!(opens(&token), 1, "its display is gone");
    }
}

/// Of any app, and not of the shell alone.
#[test]
fn a_token_opens_a_window_on_the_display_of_its_surface() {
    let settings = pinned(3, "");
    let stage = Scene { windows: &[], ..scene(&[SIZE, SIZE], &settings) }.open();
    let mut caller = windows::app(&stage.desk);
    stage.point(960. + 320., 300.);
    let window = caller.window((400, 300), windows::BLUE);
    assert_eq!(stage.used_on(), 2);
    stage.point(320., 300.);
    let mut token = |from: Option<&WlSurface>| {
        let token = caller.bind::<XdgActivationV1>().get_activation_token(&caller.handle, ());
        from.iter().for_each(|surface| token.set_surface(surface));
        token.commit();
        caller.sync();
        caller.last(&token, "Done").unwrap().split('"').nth(1).unwrap().to_owned()
    };
    let (none, good, late) = (token(None), token(Some(&window.surface)), token(Some(&window.surface)));
    let opens = |token: &str| stage.opens_with(token, &mut windows::app(&stage.desk));
    assert_eq!(opens(&none), 1, "without a surface it is where the pointer is");
    assert_eq!(opens(&good), 2);
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    caller.sync();
    assert_eq!(opens(&late), 1, "its surface is gone");
}

#[test]
fn every_display_keeps_one_dash_whatever_the_settings_make_of_it() {
    let settings = pinned(3, "");
    let stage = scene(&[SIZE, SIZE], &settings).open();
    stage.say("");
    stage.overview(1);
    let second = |what: &str| format!("[[display]]\nmodel = 'Headless 2'\n{what}\n");
    let turn = |toml: &str, sizes: &[(f64, f64)]| {
        stage.say(toml);
        stage.desk.until("the displays are as they are to be", |report| report.outputs.len() == sizes.len());
        stage.settle();
        let numbers = stage.with_a_dash(sizes);
        numbers.iter().for_each(|output| stage.is_clear(*output));
    };
    let entry = || {
        let report = stage.desk.report();
        let entries: Vec<_> = report.surfaces.iter().filter(|s| s.role == u32::from(Role::Search)).collect();
        assert_eq!(entries.len(), 1);
        entries[0].output
    };
    let whole = (960., 640.);
    assert_eq!(entry(), 1);
    for _ in 0..2 {
        turn(&second("primary = true"), &[whole; 2]);
        assert_eq!(entry(), 2);
        stage.all_alike(2);
        turn("", &[whole; 2]);
        assert_eq!(entry(), 1);

        turn(&second("use = 'off'"), &[whole]);
        turn("", &[whole; 2]);

        turn(&second("use = 'mirror'"), &[whole]);
        assert!(stage.desk.capture(1) == stage.desk.capture(2), "the dash is in the mirror too");
        turn("", &[whole; 2]);

        turn(&second("transform = '90'"), &[whole, (640., 960.)]);
        turn("", &[whole; 2]);
        stage.all_alike(2);
    }
}

#[test]
fn tab_goes_from_the_dash_of_one_display_to_that_of_the_next() {
    let settings = pinned(3, "");
    let stage = Scene { windows: &[], ..scene(&[SIZE, SIZE], &settings) }.open();
    stage.point(960. + 320., 300.);
    let _second = stage.opens("Notes");
    stage.point(20., 300.);
    let _first = stage.opens("Notes");
    assert_eq!(stage.used_on(), 1);
    stage.overview(1);
    let feet = || [1, 2].map(|output| stage.foot(output, 100));
    let rest = feet();
    // The three, the one that runs and the button.
    let ring = |output: usize, item: usize| {
        let now = feet();
        assert!(now[2 - output] == rest[2 - output], "the other display has no ring");
        let [x, _, width, _] = changed(&rest[output - 1], &now[output - 1]);
        let middle = [343.5, SECOND, 471.5, RUNS, 615.5][item];
        assert!((x as f64 + width as f64 / 2. - middle).abs() < 3., "{x} and {width}, not {middle}");
    };
    let back = || {
        stage.desk.control(&Command::Key { code: SHIFT, pressed: true });
        stage.key(TAB);
        stage.desk.control(&Command::Key { code: SHIFT, pressed: false });
        stage.rest(|_| true);
    };
    stage.key(TAB);
    ring(1, 0);
    (0..4).for_each(|_| stage.key(TAB));
    ring(1, 4);
    stage.key(TAB);
    ring(2, 0);
    back();
    ring(1, 4);
    stage.key(TAB);
    // The arrows stay in the dash.
    stage.key(LEFT_KEY);
    ring(2, 4);
    stage.key(TAB);
    ring(1, 0);
    back();
    assert!(feet() == rest && stage.desk.report().caret.is_some(), "the search entry has the keyboard");

    let to_the_second = || (0..6).for_each(|_| stage.key(TAB));
    to_the_second();
    stage.key(ESCAPE);
    assert!(feet() == rest && stage.desk.report().caret.is_some());

    to_the_second();
    (0..3).for_each(|_| stage.key(RIGHT));
    ring(2, 3);
    stage.key(ENTER);
    assert_eq!(stage.used_on(), 2, "it goes to the window on its display, and not to the one used last");
    stage.overview(1);
    assert!(feet() == rest, "no ring the next time");
    to_the_second();
    stage.key(RIGHT);
    stage.key(ENTER);
    stage.starts("Videos");
}

#[test]
fn what_a_hand_does_on_a_second_dash_is_in_both() {
    let settings = pinned(3, "");
    let stage = scene(&[SIZE, SIZE], &settings).open();
    let aside = || stage.point(960. + 20., 300.);
    let alike = || {
        aside();
        stage.settle();
        stage.all_alike(2);
        stage.foot(1, 100)
    };
    stage.overview(1);
    let three = alike();

    stage.carry((960. + 343.5, ACROSS), (960. + 700., ACROSS - 60.));
    stage.point(960. + 511.5, ACROSS);
    stage.settle();
    let_go(&stage, &[]);
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser"]);
    assert!(alike() != three);

    // The last of what the menu of an app without a window offers is to have it here no longer.
    stage.point(960. + SECOND, ACROSS);
    stage.click(RIGHT_BUTTON);
    stage.key(UP);
    stage.key(ENTER);
    assert_eq!(pins(&stage), ["Videos", "Browser"]);
    let two = alike();

    // One less is half a tile less on each side.
    stage.point(960. + RUNS - 32., ACROSS);
    stage.click(MIDDLE);
    stage.starts("Notes");
    aside();
    let window = stage.opens("Files");
    stage.overview(1);
    assert!(alike() != two, "an app has started");
    window.toplevel.destroy();
    window.surface.destroy();
    stage.app.borrow_mut().sync();
    stage.rest(|_| true);
    assert!(alike() == two, "and is gone");
}

#[test]
fn a_dash_without_a_window_of_the_app_goes_to_the_one_used_last() {
    let settings = pinned(3, "");
    let stage = Scene { windows: &[], ..scene(&[SIZE, SIZE, SIZE], &settings) }.open();
    let at = |output: u32| f64::from(output - 1) * 960.;
    let opens = |name: &str, output: u32| {
        stage.point(at(output) + 320., 300.);
        stage.opens(name)
    };
    let _windows = [opens("Videos", 1), opens("Videos", 3), opens("Notes", 2)];
    let presses = |x: f64, output: u32| {
        stage.overview(1);
        stage.point(at(output) + x, ACROSS);
        stage.click(LEFT);
        stage.used_on()
    };
    assert_eq!(presses(SECOND, 2), 3);
    assert_eq!(presses(SECOND, 1), 1);
    assert_eq!(presses(RUNS, 2), 2);
    assert_eq!(presses(SECOND, 2), 1, "another one was used since");
}
