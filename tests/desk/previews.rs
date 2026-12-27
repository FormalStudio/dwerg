//! What the windows wear in the overview.

use std::time::Duration;

use dwerg_comp::control::{Command, Level};
use dwerg_test::{Image, Role, golden};

use crate::{dash::APPS, stage::*};

/// What is round the preview of a scene with one window, on an output of 1280 by 960.
const ROUND: Rect = [400, 270, 480, 420];

fn one(title: &str) -> Stage {
    let settings = "appearance.style = \"dark\"\ndock.pinned = []";
    let title = format!("Notes: {title}");
    Scene { outputs: &["1280x960"], apps: &APPS, windows: &[&title], settings, ..Scene::default() }.open()
}

fn around_it(stage: &Stage) -> Image {
    let [left, top, width, height] = ROUND.map(|side| side as u32);
    stage.desk.capture(1).part((left, top, width, height))
}

/// In the picture of the output what is different in two of [`around_it`].
fn moved([x, y, width, height]: Rect) -> Rect {
    [x + ROUND[0], y + ROUND[1], width, height]
}

/// Has the pointer on something for long enough to see all of its label.
fn hover(stage: &Stage, x: f64, y: f64) {
    stage.point(x, y);
    stage.desk.advance(Duration::from_millis(250));
}

#[test]
fn a_preview_has_its_icon_and_under_the_pointer_a_title_and_a_button() {
    let stage = one("Shopping");
    stage.overview(1);
    let [x, y, _, height] = stage.previews()[0];
    let open = around_it(&stage);
    // GNOME has 30% of the icon on the preview. This one's paper is a little narrower than the icon.
    let below = (260..360).flat_map(|y| (180..300).map(move |x| (x, y)));
    let icon = moved(around(below.filter(|(x, y)| open.at(*x, *y) != open.at(100, *y))));
    let [_, top, _, high] = icon;
    assert!((y + height - 20..y + height).contains(&top) && high <= 64, "{icon:?}");
    hover(&stage, (x + 40) as f64, (y + 40) as f64);
    let hovered = around_it(&stage);
    golden!("shell", "preview-hovered", hovered);
    // It has grown, and what it wears went along.
    let [x, y, width, height] = moved(hovered.bounds([0x80, 0x80, 0x80, 255]).unwrap().map(|side| side as i64));
    let ground = hovered.at(0, 0);
    let on_ground = |x: std::ops::Range<u32>, y: std::ops::Range<u32>, off: u8| {
        let is_off = |pixel: [u8; 4]| pixel.iter().zip(ground).any(|(is, ground)| is.abs_diff(ground) > off);
        let all = y.flat_map(move |y| x.clone().map(move |x| (x, y)));
        moved(around(all.filter(|(x, y)| is_off(hovered.at(*x, *y)))))
    };
    // Half of it is over the edge, where the shadow of the window is.
    let edge = (x + width - ROUND[0]) as u32;
    let [_, top, wide, high] = on_ground(edge + 1..480, 0..60, 12);
    near("the button", [x + width - 16, top, wide + 17, high], [x + width - 16, y - 16, 32, 32]);
    let icon = (y + height + 45 - ROUND[1]) as u32;
    let [title, from, wide, high] = on_ground(0..480, icon + 1..420, 0);
    assert!((title + wide / 2 - (x + width / 2)).abs() <= 1, "in the middle");
    assert!((from - (y + height + 45 + 6)).abs() <= 1 && high == 33, "{from} {high}");
}

#[test]
fn the_icon_grows_with_the_overview_and_goes_in_the_grid_without_a_commit() {
    // No icon of the grid comes to where the pictures are.
    let settings = "appearance.style = \"dark\"\ndock.pinned = []";
    let apps = &APPS[6..];
    let stage = Scene { outputs: &["1280x960"], apps, windows: &["Notes: Shopping"], settings, ..Scene::default() };
    let stage = stage.open();
    stage.overview(1);
    let hold = |at| Command::Hold { overview: Some(at), workspace: None };
    stage.desk.control(&hold(1.));
    stage.rest(|_| true);
    let mut pictures = Vec::new();
    let cost = stage.desk.cost(|| {
        for at in [0., 0.25, 0.5, 1., 1.5, 2.] {
            stage.desk.control(&hold(at));
            stage.desk.frame();
            pictures.push(stage.desk.capture(1).part((590, 440, 100, 270)));
        }
    });
    let labels = cost.commits.iter().filter(|((role, ..), _)| *role == u32::from(Role::Labels));
    assert_eq!(labels.count(), 0);
    golden!("shell", "preview-icon", Image::row(&pictures));
}

#[test]
fn the_button_closes_a_window_and_the_icon_goes_to_it() {
    let settings = "appearance.style = \"dark\"\ndock.pinned = []";
    let windows = ["Files", "Notes"];
    let scene = Scene { outputs: &["1280x960"], apps: &APPS, windows: &windows, settings, ..Scene::default() };
    let stage = scene.open();
    stage.overview(1);
    let report = stage.desk.report();
    let front = report.windows.last().unwrap().1.clone();
    assert_eq!(front, "org.example.Notes");
    let [x, y, width, height] = stage.previews()[1];
    hover(&stage, (x + 40) as f64, (y + 40) as f64);
    hover(&stage, (x + width - 5) as f64, (y - 5) as f64);
    let button = || stage.desk.capture(1).part(((x + width) as u32 - 80, y as u32 - 26, 120, 80));
    let hovered = button();
    golden!("shell", "preview-close", hovered);
    stage.button(true);
    assert!(button() != hovered);
    stage.point((x + 40) as f64, (y + 40) as f64);
    stage.button(false);
    hover(&stage, (x + width - 5) as f64, (y - 5) as f64);
    assert!(button() == hovered, "nothing is pressed any more");
    stage.click(LEFT);
    stage.app.borrow_mut().sync();
    assert_eq!(stage.app.borrow().heard.closing, [stage.windows[1].toplevel.clone()]);
    assert!(stage.desk.report().surfaces.iter().any(|s| s.role == u32::from(Role::Search) && s.rect.is_some()));
    // The lower part of the icon, which is on nothing.
    stage.point((x + width / 2) as f64, (y + height + 20) as f64);
    let open = stage.desk.capture(1);
    stage.click(LEFT);
    assert!(stage.desk.capture(1) != open, "the overview is closed");
}

#[test]
fn titles_of_every_kind() {
    for (name, title, more) in [
        ("long", "A title that goes on for longer than any preview is wide, and then for a good while more", ""),
        ("large", "Shopping", "fonts.scale = 2.0"),
        ("empty", " ", ""),
    ] {
        let settings = format!("appearance.style = \"dark\"\ndock.pinned = []\n{more}");
        let title = format!("Notes: {title}");
        let windows = [title.as_str()];
        let outputs = &["1280x960"];
        let stage = Scene { outputs, apps: &APPS, windows: &windows, settings: &settings, ..Scene::default() }.open();
        stage.overview(1);
        hover(&stage, 460., 500.);
        golden!("shell", &format!("preview-{name}"), stage.desk.capture(1).part((400, 270, 480, 490)));
    }
}

#[test]
fn what_a_window_wears_at_every_scale_and_from_the_right() {
    let settings = "appearance.style = \"dark\"\ndock.pinned = []";
    let english = Scene::default().language;
    for (output, scale, language, name) in [
        ("1600x1200@60*1.25", 1.25, english, "1.25x"),
        ("1920x1440@60*1.5", 1.5, english, "1.5x"),
        ("2560x1920@60*2", 2., english, "2x"),
        ("1280x960", 1., "ar_EG.UTF-8", "rtl"),
    ] {
        let windows = &["Notes: Shopping"];
        let scene = Scene { outputs: &[output], apps: &APPS, windows, settings, ..Scene::default() };
        let stage = Scene { language, ..scene }.open();
        stage.overview(1);
        hover(&stage, 480., 386.);
        let [left, top, width, height] = ROUND.map(|side| (side as f64 * scale) as u32);
        golden!("shell", &format!("preview-{name}"), stage.desk.capture(1).part((left, top, width, height)));
    }
}

#[test]
fn a_title_that_changes_on_the_desktop_costs_nothing() {
    let stage = one("Shopping");
    let cost = stage.desk.cost(|| {
        for i in 0..10 {
            stage.windows[0].toplevel.set_title(format!("{i}%"));
            stage.windows[0].surface.commit();
            stage.app.borrow_mut().sync();
            stage.desk.advance(Duration::from_millis(100));
        }
    });
    assert_eq!(cost.commits(), 0, "{:?}", cost.commits);
    stage.overview(1);
    hover(&stage, 460., 500.);
    golden!("shell", "preview-changed", around_it(&stage));
}

#[test]
fn what_the_window_under_the_pointer_wears_is_over_the_others_and_not_in_the_way_of_the_dash() {
    let settings = "appearance.style = \"dark\"\ndock.pinned = []";
    let stage = Scene { outputs: &["1280x640"], apps: &APPS, windows: &[], settings, ..Scene::default() }.open();
    let place = |stage: &Stage, name: &str, place, size| {
        let (app, level) = (format!("org.example.{name}"), Level::Normal);
        stage.desk.control(&Command::Wish { app: app.clone(), place: Some(place), level, listed: true, focus: true });
        stage.app.borrow_mut().window(&app, size, 0xff80_8080)
    };
    // In two rows, whose titles have no room of their own.
    let _notes = [(10., 40.), (440., 40.), (870., 40.)].map(|at| place(&stage, "Notes", at, (400, 260)));
    let _files = [(10., 320.), (440., 320.), (870., 320.)].map(|at| place(&stage, "Files", at, (400, 260)));
    stage.overview(1);
    let [x, y, width, height] = stage.previews()[1];
    hover(&stage, (x + width / 2) as f64, (y + height / 2) as f64);
    golden!("shell", "preview-over-all", stage.desk.capture(1).part((400, 90, 480, 550)));
    // What can not be seen is not in the way of the dash.
    let front = |stage: &Stage| stage.desk.report().windows.last().unwrap().1.clone();
    assert_eq!(front(&stage), "org.example.Files");
    stage.point(20., 500.);
    stage.point(576., 562.);
    stage.click(LEFT);
    assert_eq!(front(&stage), "org.example.Notes");
}

#[test]
fn a_window_has_the_icon_and_the_name_of_its_app_also_when_the_dash_has_not() {
    let pictures = [true, false].map(|running| {
        let settings = format!("appearance.style = \"dark\"\ndock.pinned = []\ndock.running = {running}");
        let scene = Scene { outputs: &["1280x960"], apps: &APPS, windows: &["Notes: "], ..Scene::default() };
        let stage = Scene { settings: &settings, ..scene }.open();
        stage.overview(1);
        let [x, y, ..] = stage.previews()[0];
        hover(&stage, (x + 40) as f64, (y + 40) as f64);
        (around_it(&stage), stage.desk.capture(1).part((400, 860, 480, 90)))
    });
    let [(with, dash), (without, shorter)] = &pictures;
    assert!(dash != shorter, "the dash has one app less");
    assert!(with == without, "and the window is as it was");
}

#[test]
fn an_attached_dialog_wears_nothing_and_is_closed_with_its_window() {
    let stage = one("Shopping");
    let dialog = stage.app.borrow_mut().modal_dialog(&stage.windows[0], (200, 120), 0xff20_a040);
    stage.app.borrow_mut().sync();
    stage.settle();
    stage.overview(1);
    let [[x, y, width, _], [left, top, wide, high]] = stage.previews()[..] else { panic!("two windows") };
    let green = |x: i64, y: i64| stage.desk.capture(1).at(x as u32, y as u32) == [0x20, 0xa0, 0x40, 255];
    assert!(green(left + wide / 2, top + high - 5), "it has no icon");
    assert!(!green(left + wide / 2, top + high + 5));
    hover(&stage, (left + 10) as f64, (top + 10) as f64);
    hover(&stage, (x + width - 5) as f64, (y - 5) as f64);
    stage.click(LEFT);
    stage.app.borrow_mut().sync();
    assert_eq!(stage.app.borrow().heard.closing, [dialog.toplevel, stage.windows[0].toplevel.clone()]);
}

#[test]
fn the_button_is_at_the_corner_of_a_window_and_its_dialogs_together_and_closes_the_last_first() {
    let stage = one("Shopping");
    let dialog = stage.app.borrow_mut().modal_dialog(&stage.windows[0], (1000, 120), 0xff20_a040);
    let of_it = stage.app.borrow_mut().modal_dialog(&dialog, (100, 60), 0xffa0_2040);
    stage.app.borrow_mut().sync();
    stage.settle();
    stage.overview(1);
    let [[x, y, width, _], [left, top, wide, _], _] = stage.previews()[..] else { panic!("three windows") };
    assert!(left < x - 20 && left + wide > x + width + 20 && top > y, "the dialog is wider and not as high");
    hover(&stage, (left + 10) as f64, (top + 10) as f64);
    hover(&stage, (left + wide - 5) as f64, (y - 5) as f64);
    stage.click(LEFT);
    stage.app.borrow_mut().sync();
    let closing = [of_it.toplevel, dialog.toplevel, stage.windows[0].toplevel.clone()];
    assert_eq!(stage.app.borrow().heard.closing, closing);
}
