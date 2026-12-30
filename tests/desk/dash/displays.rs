//! The dash on several displays, also on those that come and go.

use dwerg_comp::control::Command;
use dwerg_test::{Role, Window, golden};

use super::{ACROSS, APPS, pinned};
use crate::stage::*;

const SIZE: &str = "960x640";
/// The middles of the second pinned app and of the one that runs, after three pinned ones, on a display of that size.
const SECOND: f64 = 407.5;
const RUNS: f64 = 551.5;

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
    let high = |output: u32| {
        let report = stage.desk.report();
        report.surfaces.iter().find(|s| s.role == u32::from(Role::Dash) && s.output == output).unwrap().rect.unwrap()[3]
    };
    assert!(high(1) > high(2), "{} and {}", high(1), high(2));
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
