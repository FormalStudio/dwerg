//! What Alt+Tab shows, by the real shell.

use std::time::Duration;

use dwerg_comp::control::{Command, Report, Touch};
use dwerg_test::golden;

use crate::stage::*;

const ABOVE_TAB: u32 = 41;
const APPS: &[(&str, &str)] = &[("Notes", "text-editor"), ("Files", "folder"), ("Music", "audio-x-generic")];
const WINDOWS: &[&str] = &["Notes: Shopping", "Files: Pictures", "Music: Radio", "Files: Downloads"];

fn scene<'a>() -> Scene<'a> {
    Scene { outputs: &["1280x720"], apps: APPS, windows: WINDOWS, ..Scene::default() }
}

/// The size of the switcher's picture while it is open.
fn size(report: &Report) -> Option<(u32, u32)> {
    let mut surfaces = report.surfaces.iter();
    surfaces.find(|surface| surface.name == "switcher" && surface.open)?.picture
}

fn place(report: &Report) -> Rect {
    let switcher = report.surfaces.iter().find(|surface| surface.name == "switcher").unwrap();
    switcher.rect.unwrap().map(|side| side.round() as i64)
}

/// Holds Alt, presses these and waits until the switcher is there.
fn hold(stage: &Stage, codes: &[u32]) {
    stage.desk.control(&Command::Key { code: ALT, pressed: true });
    codes.iter().for_each(|code| stage.press(*code));
    stage.rest(|report| size(report).is_some());
    stage.settle();
}

/// The compositor has settings of its own here, and not the shell's file.
fn through_windows(stage: &Stage) {
    stage.desk.control(&Command::Settings { toml: "switcher.alt-tab = \"windows\"".into() });
}

fn let_go(stage: &Stage) {
    stage.desk.control(&Command::Key { code: ALT, pressed: false });
    stage.settle();
    assert_eq!(size(&stage.desk.report()), None);
}

/// The title of the window that was used last.
fn used(stage: &Stage) -> String {
    stage.desk.report().windows.last().unwrap().2.clone()
}

/// Waits until a selected app has its windows under it, which makes the picture higher.
fn unfold(stage: &Stage) {
    stage.rest(|report| size(report).is_some_and(|size| size.1 > 200));
    stage.settle();
}

#[test]
fn apps_have_their_windows_under_them_after_a_while() {
    let stage = Scene { outputs: &["1920x1080"], ..scene() }.open();
    // Files is in use and has two windows, so that Notes is the third.
    hold(&stage, &[TAB]);
    let flat = size(&stage.desk.report()).unwrap();
    golden!("shell", "switcher-apps", stage.desk.capture(1));
    let place = place(&stage.desk.report());
    near("the switcher", place, gnome("alt-tab", ".switcher-list")[0]);
    stage.press(TAB);
    stage.press(TAB);
    unfold(&stage);
    golden!("shell", "switcher-thumbnails", stage.desk.capture(1));
    stage.press(ABOVE_TAB);
    stage.settle();
    golden!("shell", "switcher-app-windows", stage.desk.capture(1));
    stage.press(TAB);
    stage.rest(|report| size(report) == Some(flat));
    let_go(&stage);
    assert_eq!(used(&stage), "Radio");
    hold(&stage, &[ABOVE_TAB]);
    assert_eq!(size(&stage.desk.report()), Some(flat), "it opens as it was asked for, for an app with one window");
    let_go(&stage);
}

#[test]
fn windows_are_shown_as_they_are_with_the_icon_of_their_app() {
    let stage = Scene { settings: "appearance.style = \"light\"", ..scene() }.open();
    through_windows(&stage);
    hold(&stage, &[TAB]);
    golden!("shell", "switcher-windows", stage.desk.capture(1));
    let first = stage.windows[0].surface.clone();
    stage.app.borrow_mut().commit(&first, (400, 300), 0xff20_a040);
    stage.app.borrow_mut().sync();
    stage.settle();
    // The last tile has the window used longest ago.
    let [left, top, width, height] = place(&stage.desk.report());
    let middle = (left + width - 13 - 79, top + 13 + 6 + 30);
    assert!(middle.1 < top + height);
    assert_eq!(stage.desk.capture(1).at(middle.0 as u32, middle.1 as u32), [0x20, 0xa0, 0x40, 255]);
    let_go(&stage);
    assert_eq!(used(&stage), "Radio");
}

#[test]
fn from_right_to_left_the_window_in_use_is_at_the_right() {
    let stage = Scene { language: "ar_EG.UTF-8", ..scene() }.open();
    hold(&stage, &[TAB]);
    golden!("shell", "switcher-rtl", stage.desk.capture(1));
    stage.press(TAB);
    stage.press(TAB);
    unfold(&stage);
    golden!("shell", "switcher-thumbnails-rtl", stage.desk.capture(1));
    let_go(&stage);
    through_windows(&stage);
    hold(&stage, &[TAB]);
    golden!("shell", "switcher-windows-rtl", stage.desk.capture(1));
    let_go(&stage);
}

#[test]
fn from_right_to_left_the_arrows_go_the_way_they_point_and_tab_to_the_window_used_before() {
    let stage = Scene { language: "ar_EG.UTF-8", ..scene() }.open();
    // Files, Music and Notes from right to left.
    for (keys, to) in [
        (&[TAB][..], "Radio"),
        // Music, Files and Notes from here on.
        (&[TAB, LEFT_KEY], "Shopping"),
        // Notes, Music and Files.
        (&[TAB, LEFT_KEY, RIGHT], "Radio"),
        (&[TAB, RIGHT], "Radio"),
    ] {
        hold(&stage, keys);
        let_go(&stage);
        assert_eq!(used(&stage), to, "{keys:?}");
    }
    // Beside a tiled window, where Notes comes before the two of Files.
    stage.desk.control(&Command::Key { code: 125, pressed: true });
    stage.press(LEFT_KEY);
    stage.desk.control(&Command::Key { code: 125, pressed: false });
    stage.rest(|report| size(report).is_some());
    stage.settle();
    stage.key(LEFT_KEY);
    stage.key(ENTER);
    assert_eq!(used(&stage), "Downloads");
}

#[test]
fn from_right_to_left_the_arrows_go_through_the_windows_of_an_app_the_way_they_point() {
    let windows = &["Notes: A", "Notes: B", "Notes: C"];
    let stage = Scene { language: "ar_EG.UTF-8", windows, ..scene() }.open();
    // C, B and A from right to left.
    hold(&stage, &[ABOVE_TAB, LEFT_KEY]);
    let_go(&stage);
    assert_eq!(used(&stage), "A");
    // A, C and B.
    hold(&stage, &[ABOVE_TAB, RIGHT]);
    let_go(&stage);
    assert_eq!(used(&stage), "A");
}

#[test]
fn a_list_with_no_room_shows_where_it_goes_on() {
    let windows = [WINDOWS; 12].concat();
    let stage = Scene { windows: &windows, ..scene() }.open();
    through_windows(&stage);
    hold(&stage, &[TAB; 20]);
    golden!("shell", "switcher-long", stage.desk.capture(1));
    let_go(&stage);
}

#[test]
fn the_pointer_selects_and_a_click_goes_there() {
    let stage = scene().open();
    let selected = |x: f64| {
        let before = stage.desk.capture(1);
        // The first place it is at says nothing: the switcher can have opened under it.
        for y in [350., 360.] {
            stage.point(x, y);
        }
        stage.desk.until("the shell selects it", |_| stage.desk.capture(1) != before);
        stage.settle();
    };
    hold(&stage, &[TAB]);
    // Files, Music and Notes from left to right.
    selected(640. + 139.);
    selected(641. + 139. - 139.);
    selected(642. + 139.);
    let_go(&stage);
    assert_eq!(used(&stage), "Shopping");

    hold(&stage, &[TAB]);
    stage.point(640. + 139., 360.);
    stage.click(LEFT);
    stage.settle();
    assert_eq!((used(&stage), size(&stage.desk.report())), ("Radio".to_owned(), None));
    stage.desk.control(&Command::Key { code: ALT, pressed: false });
}

#[test]
fn beside_a_tiled_window_the_others_are_offered_in_the_room_that_is_left() {
    let stage = scene().open();
    stage.desk.control(&Command::Key { code: 125, pressed: true });
    stage.press(LEFT_KEY);
    stage.desk.control(&Command::Key { code: 125, pressed: false });
    stage.rest(|report| size(report).is_some());
    stage.settle();
    golden!("shell", "switcher-offer", stage.desk.capture(1));
    stage.key(ENTER);
    assert_eq!(used(&stage), "Radio");
    stage.settle();
    assert_eq!(size(&stage.desk.report()), None);
}

#[test]
fn a_finger_and_the_wheel_choose_and_the_pointer_not_right_after_a_key() {
    let stage = scene().open();
    let begin = || hold(&stage, &[TAB]);
    // Files, Music and Notes from left to right, and Music is selected.
    begin();
    let there = (640. + 139., 360.);
    stage.desk.touch(Touch::Down { finger: 0, x: there.0, y: there.1 });
    stage.desk.touch(Touch::Up { finger: 0 });
    stage.desk.until("a finger goes there", |report| report.windows.last().unwrap().2 == "Shopping");
    let_go(&stage);

    // Notes, Files and Music from here on, and Files is selected.
    begin();
    stage.point(640., 360.);
    stage.desk.control(&Command::Wheel { x: 0, y: 120 });
    stage.rest(|_| true);
    let_go(&stage);
    assert_eq!(used(&stage), "Radio", "down is on");

    // Music, Notes and Files.
    stage.point(640., 100.);
    begin();
    stage.press(TAB);
    for y in [350., 360., 370.] {
        stage.desk.control(&Command::Pointer { x: 640. - 139., y });
    }
    stage.rest(|_| true);
    let_go(&stage);
    assert_eq!(used(&stage), "Downloads", "the key says it, and not a hand that touched the mouse");
}

/// Two windows of the second app, which come under it after a while.
fn two_of_the_second() -> Stage {
    let stage = Scene { windows: &["Notes: A", "Notes: B", "Files: C"], ..scene() }.open();
    stage.point(640., 100.);
    stage
}

#[test]
fn each_time_it_opens_with_the_apps_alone() {
    let stage = two_of_the_second();
    let opens = || {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.press(TAB);
        let size = loop {
            stage.desk.advance(Duration::from_millis(10));
            if let Some(size) = size(&stage.desk.report()) {
                break size;
            }
        };
        stage.press(ESCAPE);
        let_go(&stage);
        size.1 < 200
    };
    hold(&stage, &[TAB]);
    unfold(&stage);
    stage.press(ESCAPE);
    let_go(&stage);
    // They come by the shell's own clock, which begins when it is open. Only this test can be so late to look.
    assert!((0..5).any(|_| opens()));
}

#[test]
fn one_begun_while_the_last_one_fades_goes_on_as_that_did() {
    let stage = two_of_the_second();
    hold(&stage, &[TAB]);
    unfold(&stage);
    let first = stage.desk.capture(1);
    stage.press(ESCAPE);
    stage.desk.control(&Command::Key { code: ALT, pressed: false });
    stage.desk.advance(Duration::from_millis(40));
    let drawn = stage.drawn();
    stage.desk.control(&Command::Key { code: ALT, pressed: true });
    stage.press(TAB);
    // It has drawn the new one before it hears that the fade is over.
    let since = std::time::Instant::now();
    while stage.drawn() == drawn && since.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    unfold(&stage);
    assert!(stage.desk.capture(1) == first);
    let_go(&stage);
    assert_eq!(used(&stage), "B");
}

#[test]
fn more_windows_of_an_app_than_there_is_room_for_go_by() {
    let stage = Scene { windows: &["Notes: A"; 24], ..scene() }.open();
    hold(&stage, &[ABOVE_TAB; 12]);
    golden!("shell", "switcher-app-windows-long", stage.desk.capture(1));
    let_go(&stage);
}

#[test]
fn it_has_the_room_of_a_display_that_came_later() {
    let windows = [WINDOWS; 12].concat();
    let stage = Scene { windows: &windows, ..scene() }.open();
    through_windows(&stage);
    let wide = || {
        hold(&stage, &[TAB]);
        let wide = size(&stage.desk.report()).unwrap().0;
        let_go(&stage);
        wide
    };
    let before = wide();
    stage.desk.control(&Command::Swap { output: 1, by: "800x600".into() });
    stage.settle();
    let after = wide();
    assert!(before > 1200 && (700..=776).contains(&after), "{before} and {after}");
}

#[test]
fn the_switcher_keeps_private_thumbnails_and_their_titles_local() {
    let stage = scene().open();
    stage.desk.control(&Command::Settings {
        toml: "switcher.alt-tab = 'windows'\napps.'org.example.Notes'.private = true".into(),
    });
    let ink = crate::private::INK;
    stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), ink);
    stage.settle();
    let shared = || crate::sharing::picture(&stage.desk, dwerg_portal::picture::Want::All, || {}).unwrap().unwrap();
    let before = shared();
    hold(&stage, &[TAB]);
    let [left, top, width, _] = place(&stage.desk.report());
    let local = stage.desk.capture(1);
    assert_eq!(local.at((left + width - 13 - 79) as u32, (top + 13 + 6 + 30) as u32), crate::windows::rgba(ink));
    let during = shared();
    assert_eq!(during.bounds(crate::windows::rgba(ink)), None);
    assert!(during == before);
    let_go(&stage);
}
