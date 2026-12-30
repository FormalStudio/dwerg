//! Which displays have a bar, and what is left of the one that a display does not have.

use std::{thread::sleep, time::Duration};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::{Desk, Image, Report, Role, Window, golden};

use crate::{
    stage::{LEFT, Scene, Stage, TAB},
    windows::{ms, rgba, shell},
};

pub const DARK: &str = "appearance.style = \"dark\"\nappearance.wallpaper = \"#203040\"\n";
const PAPER: [u8; 4] = [0x20, 0x30, 0x40, 0xff];
const SECOND_IS_PRIMARY: &str = "[[display]]\nmodel = 'Headless 2'\nprimary = true\n";
pub const STILL: &str = "Dec 24\u{2002}10:10";
/// A clock whose picture is another one every second.
pub const SECONDS: &str = "clock.seconds = true\n";

/// How often the panels of these two outputs were drawn since the last reset.
pub fn drawn(report: &Report) -> [usize; 2] {
    [1, 2].map(|on| report.commits.iter().filter(|(role, _, output)| *role == 0 && *output == on).count())
}

pub fn say(stage: &Stage, settings: &str) {
    stage.desk.control(&Command::Settings { toml: settings.into() });
}

pub fn is_empty(bar: &Image) -> bool {
    (0..bar.height).all(|y| (0..bar.width).all(|x| bar.at(x, y) == PAPER))
}

/// Two displays and the settings in both programs, of which the shell has its own from a file.
pub fn open(settings: &str, second: &str, clock: &str) -> Stage {
    let outputs = &["1280x720", second];
    let stage = Scene { outputs, settings, clock, windows: &[], ..Scene::default() }.open();
    say(&stage, settings);
    stage.settle();
    stage
}

#[test]
fn pinned_workspaces_keep_their_names_when_both_are_the_first_dot() {
    let settings = format!(
        "{DARK}bar.displays = 'all'\nworkspaces.count = 2\nworkspaces.displays = 'separate'\n\
        workspaces.pin = [{{ workspace = 2, output = 'HEADLESS-2' }}]\n"
    );
    let names = |one, two| format!("{settings}workspaces.names = ['{one}', '{two}']");
    let stage = open(&names("Web", "Mail"), "1280x720", STILL);
    let labels = || [1, 2].map(|output| stage.bar(output, 32).part((0, 0, 200, 32)));
    let [web, mail] = labels();
    assert!(web != mail);
    stage.follow(&names("Mail", "Web"));
    assert!(labels() == [mail, web]);
}

/// A maximized window on each display.
pub fn maximized(stage: &Stage) -> [Window; 2] {
    let windows = [("Notes", 320.), ("Mail", 1600.)].map(|(name, x)| {
        stage.desk.control(&Command::Pointer { x, y: 300. });
        let mut app = stage.app.borrow_mut();
        let window = app.window(&format!("org.example.{name}"), (400, 300), 0xff80_8080);
        window.toplevel.set_maximized();
        window.surface.commit();
        app.acknowledge(&window);
        app.scale(&window.surface, if x < 1280. { (1280, 688) } else { (1280, 720) });
        window.surface.commit();
        app.sync();
        window
    });
    stage.settle();
    windows
}

/// The top and the height of each window at rest.
pub fn places(stage: &Stage) -> Vec<[f64; 2]> {
    stage.desk.report().places.iter().map(|(_, [_, y, _, height])| [*y, *height]).collect()
}

/// Goes on in small steps, for as long as the first picture of a bar is waited for, until something is so.
fn step_until(stage: &Stage, steps: u32, so: impl Fn() -> bool) {
    for _ in 0..steps {
        if so() {
            return;
        }
        stage.desk.advance(Duration::from_millis(1));
        // The shell draws in real time.
        sleep(Duration::from_millis(15));
    }
    panic!("it has not come");
}

#[test]
fn only_the_primary_display_has_a_bar_unless_all_are_to_have_one() {
    let stage = open(DARK, "1280x720", STILL);
    assert!(!is_empty(&stage.bar(1, 32)) && is_empty(&stage.bar(2, 32)));
    let bar = stage.bar(1, 32);
    stage.follow(&format!("{DARK}bar.displays = \"all\""));
    say(&stage, &format!("{DARK}bar.displays = \"all\""));
    stage.settle();
    assert!(stage.bar(1, 32) == bar && !is_empty(&stage.bar(2, 32)));
}

/// The notch is 40 high, and a bar that would be there as well.
#[test]
fn a_display_with_a_notch_keeps_its_safe_area_without_a_bar() {
    let stage = open(DARK, "1280x720+notch=200x40", STILL);
    let bar = stage.desk.capture(2).part((0, 0, 500, 40));
    assert!(is_empty(&bar), "there is no bar");
    let _windows = maximized(&stage);
    assert_eq!(places(&stage), [[32., 688.], [40., 680.]]);
    stage.desk.control(&Command::Pointer { x: 1600., y: 300. });
    say(&stage, &format!("{DARK}tiling.layout = \"dwindle\""));
    stage.settle();
    assert!(places(&stage)[1][0] >= 40., "{:?}", places(&stage));
}

#[test]
fn a_bar_that_is_hidden_draws_nothing() {
    let settings = format!("{DARK}{SECONDS}");
    let stage = open(&settings, "1280x720", "");
    stage.desk.control(&Command::Reset);
    for _ in 0..30 {
        stage.desk.advance(Duration::from_millis(100));
        sleep(Duration::from_millis(100));
    }
    let [shown, hidden] = drawn(&stage.desk.report());
    assert!(shown >= 2, "{shown}: the clock goes");
    assert_eq!(hidden, 0);
}

#[test]
fn a_bar_that_is_hidden_has_no_pointer_no_touch_and_no_keyboard() {
    let outputs = &["1280x720"; 2];
    let stage = Scene { outputs, settings: DARK, focus: Some("focus-bar"), ..Scene::default() }.open();
    say(&stage, DARK);
    stage.settle();
    let nothing = stage.desk.capture(2);
    stage.point(1280. + 36., 2.);
    assert!(stage.bar(2, 32) != stage.bar(1, 32));
    stage.click(LEFT);
    stage.desk.touch(Touch::Down { finger: 0, x: 1280. + 36., y: 2. });
    stage.desk.touch(Touch::Up { finger: 0 });
    stage.key(TAB);
    stage.point(320., 300.);
    stage.settle();
    assert!(stage.desk.capture(2) == nothing, "the overview would be open");
}

/// The bars of both displays change places in one frame, with the time of now, and so does the room for windows.
#[test]
fn another_primary_display_has_its_bar_at_once_with_the_right_time() {
    let settings = format!("{DARK}{SECONDS}");
    let stage = open(&settings, "1280x720", "");
    let _windows = maximized(&stage);
    let other = format!("{settings}{SECOND_IS_PRIMARY}");
    say(&stage, &other);
    stage.settle();
    let old = stage.bar(2, 32);
    say(&stage, &settings);
    stage.settle();
    assert_eq!(places(&stage), [[32., 688.], [0., 720.]]);
    let without = stage.bar(2, 32);
    // The clock is another one by then.
    sleep(Duration::from_millis(1_200));
    say(&stage, &other);
    let before = stage.bar(1, 32);
    step_until(&stage, 90, || {
        let is_there = places(&stage) == [[0., 720.], [32., 688.]];
        assert!(is_there || places(&stage) == [[32., 688.], [0., 720.]], "{:?}", places(&stage));
        is_there
    });
    stage.desk.frame();
    let new = stage.bar(2, 32);
    assert!(new != without && new != old, "it has the time of when it was hidden");
    assert!(stage.bar(1, 32) != before);
}

#[test]
fn the_display_that_is_left_has_the_bar_in_the_frame_in_which_the_other_one_is_given_up() {
    let settings = format!("{DARK}{SECONDS}");
    let stage = open(&settings, "1280x720", "");
    let _windows = maximized(&stage);
    let without = stage.bar(2, 32);
    stage.desk.control(&Command::Lose { output: 1 });
    let count = || stage.desk.report().outputs.len();
    stage.desk.advance(Duration::from_millis(1_400));
    sleep(Duration::from_millis(1_200));
    stage.desk.advance(Duration::from_millis(50));
    sleep(Duration::from_millis(200));
    assert!(stage.bar(2, 32) == without, "it is still waited for");
    step_until(&stage, 100, || count() == 1);
    stage.desk.control(&Command::Reset);
    stage.desk.frame();
    let new = stage.bar(2, 32);
    assert!(new != without);
    assert!(places(&stage).iter().all(|place| *place == [32., 688.]), "{:?}", places(&stage));
}

#[test]
fn nothing_leaves_a_strip_where_no_bar_is() {
    let stage = open(DARK, "1280x720", STILL);
    let windows = maximized(&stage);
    let whole_at = |what: &str, columns: &[u32]| {
        let picture = stage.desk.capture(2);
        // What is blurred and dimmed takes turns between two colours of the display.
        let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
        let same = |x: &u32| (1..40).all(|y| near(picture.at(*x, y), picture.at(*x, 0)));
        assert!(columns.iter().all(same), "{what}");
    };
    let whole = |what: &str| whole_at(what, &[2, 36, 640, 1240]);
    whole("a window that is maximized");
    windows[1].toplevel.set_fullscreen(None);
    windows[1].surface.commit();
    stage.app.borrow_mut().sync();
    stage.settle();
    whole("full screen");
    for (view, name) in [(1, "overview"), (2, "grid")] {
        stage.overview(view);
        stage.settle();
        // The card of the workspace is in the middle and starts above where a bar would end.
        whole_at(name, &[2, 36, 1240]);
        golden!("shell", &format!("no-bar-{name}"), stage.desk.capture(2));
    }
    stage.overview(0);
    stage.desk.control(&Command::Lock(true));
    stage.desk.frame();
    whole("the lock");
    stage.desk.control(&Command::Lock(false));
    stage.settle();
    whole("after it");
}

const GREEN: u32 = 0xff2e_c27e;
const BLUE: u32 = 0xff35_84e4;

/// What a shell gets for a panel that is hidden, whatever it asks for.
#[test]
fn a_hidden_panel_gets_nothing_and_comes_with_the_picture_it_was_asked_for() {
    let desk = Desk::start(&["640x480"; 2]);
    desk.control(&Command::Settings { toml: DARK.into() });
    let mut shell = shell(&desk);
    let panels = [0, 1].map(|output| {
        let panel = shell.part(Role::Panel, "", Some(output), (0, 32));
        shell.fill(&panel, (640, 32), GREEN);
        panel
    });
    // The workspaces of both change places with the primary display, so what is behind the bars moves.
    let bars = || {
        let color = |display| desk.capture(display).at(320, 10);
        [1, 2].map(|display| [GREEN, BLUE].into_iter().find(|bar| color(display) == rgba(*bar)))
    };
    panels[1].role.set_keyboard(1);
    desk.control(&Command::Pointer { x: 960., y: 10. });
    shell.sync();
    desk.advance(ms(500));
    assert_eq!(bars(), [Some(GREEN), None]);
    let of_hidden = format!("{:?}", panels[1].surface);
    let entered = [shell.told(&shell.keyboard), shell.told(&shell.pointer)].concat();
    assert!(!entered.iter().any(|told| told.contains(&of_hidden)), "{entered:?}");
    assert!(shell.last(&panels[1].role, "Visibility").is_none_or(|told| told.contains("Hidden")));

    let popup = shell.part(Role::Popup, "calendar", None, (100, 100));
    popup.role.set_anchor(&panels[0].role, 100., 0., 60., 32.);
    popup.role.open();
    shell.fill(&popup, (100, 100), BLUE);
    let on = || desk.report().surfaces[2].output;
    assert_eq!(on(), 1, "the bar it hangs from is there");
    popup.role.close();
    shell.sync();

    let primary = |display| format!("{DARK}[[display]]\nmodel = 'Headless {display}'\nprimary = true");
    desk.control(&Command::Settings { toml: primary(2) });
    desk.advance(ms(50));
    assert_eq!(bars(), [Some(GREEN), None], "the new one is still asked for its picture");
    shell.sync();
    let update = shell.last(&panels[1].role, "Update").unwrap();
    let serial = update.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap();
    panels[1].role.ready(serial);
    shell.fill(&panels[1], (640, 32), BLUE);
    desk.frame();
    assert_eq!(bars(), [None, Some(BLUE)]);

    desk.control(&Command::Settings { toml: primary(1) });
    desk.advance(ms(90));
    assert_eq!(bars(), [None, Some(BLUE)]);
    desk.advance(ms(30));
    assert_eq!(bars(), [Some(GREEN), None], "nobody waits for ever");
}

/// The items of a bar are waited for in the time that its panel has, and one that is silent does not take more.
#[test]
fn an_item_that_never_answers_makes_a_bar_no_later() {
    let desk = Desk::start(&["640x480"; 2]);
    let primary = |display| format!("{DARK}[[display]]\nmodel = 'Headless {display}'\nprimary = true");
    desk.control(&Command::Settings { toml: primary(1) });
    let mut shell = shell(&desk);
    let panels = [0, 1].map(|output| {
        let panel = shell.part(Role::Panel, "", Some(output), (0, 32));
        shell.fill(&panel, (640, 32), GREEN);
        panel
    });
    let item = shell.part(Role::BarItem, "now-playing", Some(1), (40, 20));
    item.role.set_anchor(&panels[1].role, 100., 0., 40., 32.);
    shell.fill(&item, (40, 20), BLUE);
    shell.sync();
    desk.advance(ms(500));
    let bars = || [1, 2].map(|display| desk.capture(display).at(320, 10) == rgba(GREEN));
    assert_eq!(bars(), [true, false]);
    let asked = |told: Option<&str>| -> Option<u32> {
        told?.chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()
    };

    for answers in [true, false] {
        let before = asked(shell.last(&item.role, "Update"));
        desk.control(&Command::Settings { toml: primary(2) });
        desk.advance(ms(40));
        shell.sync();
        assert_eq!(asked(shell.last(&item.role, "Update")), before, "its panel says first where it is");
        panels[1].role.ready(asked(shell.last(&panels[1].role, "Update")).unwrap());
        shell.fill(&panels[1], (640, 32), GREEN);
        shell.sync();
        let serial = asked(shell.last(&item.role, "Update"));
        assert_ne!(serial, before);
        desk.advance(ms(40));
        assert_eq!(bars(), [true, false], "the item is waited for");
        if answers {
            item.role.ready(serial.unwrap());
            shell.fill(&item, (40, 20), BLUE);
            desk.frame();
        } else {
            desk.advance(ms(40));
        }
        assert_eq!(bars(), [false, true], "{answers}");
        desk.control(&Command::Settings { toml: primary(1) });
        desk.advance(ms(200));
        shell.sync();
        assert_eq!(bars(), [true, false]);
    }
}
