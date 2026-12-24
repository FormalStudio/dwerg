//! What the windows wear in the overview. The compositor leaves the windows where they are for now, so these look at
//! where the labels are from the window's edges.

use std::time::Duration;

use dwerg_comp::control::{Command, Level};
use dwerg_test::{Image, Role, golden};

use crate::{dash::APPS, stage::*};

/// The window of a scene with one, on an output of 1280 by 960: 400 by 300 in the middle under the bar.
const WINDOW: Rect = [440, 346, 400, 300];

fn one(title: &str) -> Stage {
    let settings = "appearance.dark = true\ndock.pinned = []";
    let title = format!("Notes: {title}");
    Scene { outputs: &["1280x960"], apps: &APPS, windows: &[&title], settings, ..Scene::default() }.open()
}

/// The window and what is round it.
fn around_it(stage: &Stage) -> Image {
    stage.desk.capture(1).part((400, 320, 480, 420))
}

/// In the picture of the output what is different in two of [`around_it`].
fn moved([x, y, width, height]: Rect) -> Rect {
    [x + 400, y + 320, width, height]
}

/// Has the pointer on something for long enough to see all of its label.
fn hover(stage: &Stage, x: f64, y: f64) {
    stage.point(x, y);
    stage.desk.advance(Duration::from_millis(250));
}

#[test]
fn a_preview_has_its_icon_and_under_the_pointer_a_title_and_a_button() {
    let stage = one("Shopping");
    let desktop = around_it(&stage);
    stage.overview(1);
    let open = around_it(&stage);
    let [x, y, width, height] = WINDOW;
    // GNOME has 30% of the icon on the preview. This one's paper is a little narrower than the icon.
    let icon = moved(changed(&desktop.part((180, 230, 120, 120)), &open.part((180, 230, 120, 120))));
    let [_, top, _, high] = icon;
    assert!(top + 230 >= y + height - 20 && high <= 64, "{icon:?}");
    hover(&stage, (x + 40) as f64, (y + 40) as f64);
    let hovered = around_it(&stage);
    golden!("shell", "preview-hovered", hovered);
    let [left, top, ..] = [x + width - 16, y - 16];
    let corner = moved(changed(&open.part((0, 0, 480, 60)), &hovered.part((0, 0, 480, 60))));
    near("the button", corner, [left, top, 32, 32]);
    let below = (0, 360, 480, 60);
    let [title, from, wide, high] = moved(changed(&open.part(below), &hovered.part(below)));
    assert!((title + wide / 2 - (x + width / 2)).abs() <= 1, "in the middle");
    assert_eq!([from + 360, high], [y + height - 19 + 64 + 6, 33]);
}

#[test]
fn the_icon_grows_with_the_overview_and_goes_in_the_grid_without_a_commit() {
    let stage = one("Shopping");
    stage.overview(1);
    let hold = |at| Command::Hold { overview: Some(at), workspace: None };
    stage.desk.control(&hold(1.));
    stage.rest(|_| true);
    let mut pictures = Vec::new();
    let cost = stage.desk.cost(|| {
        for at in [0., 0.25, 0.5, 1., 1.5, 2.] {
            stage.desk.control(&hold(at));
            stage.desk.frame();
            pictures.push(stage.desk.capture(1).part((590, 610, 100, 100)));
        }
    });
    let labels = cost.commits.iter().filter(|((role, ..), _)| *role == u32::from(Role::Labels));
    assert_eq!(labels.count(), 0);
    golden!("shell", "preview-icon", Image::row(&pictures));
}

#[test]
fn the_button_closes_a_window_and_the_icon_goes_to_it() {
    let settings = "appearance.dark = true\ndock.pinned = []";
    let windows = ["Files", "Notes"];
    let scene = Scene { outputs: &["1280x960"], apps: &APPS, windows: &windows, settings, ..Scene::default() };
    let mut stage = scene.open();
    stage.overview(1);
    let report = stage.desk.report();
    let front = report.windows.last().unwrap().1.clone();
    assert_eq!(front, "org.example.Notes");
    let [x, y, width, height] = WINDOW;
    hover(&stage, (x + 40) as f64, (y + 40) as f64);
    hover(&stage, (x + width - 5) as f64, (y - 5) as f64);
    let button = || stage.desk.capture(1).part((760, 320, 120, 80));
    let hovered = button();
    golden!("shell", "preview-close", hovered);
    stage.button(true);
    assert!(button() != hovered);
    stage.point((x + 40) as f64, (y + 40) as f64);
    stage.button(false);
    hover(&stage, (x + width - 5) as f64, (y - 5) as f64);
    assert!(button() == hovered, "nothing is pressed any more");
    stage.click(LEFT);
    stage.app.sync();
    assert_eq!(stage.app.heard.closing, [stage.windows[1].toplevel.clone()]);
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
        let settings = format!("appearance.dark = true\ndock.pinned = []\n{more}");
        let title = format!("Notes: {title}");
        let windows = [title.as_str()];
        let outputs = &["1280x960"];
        let stage = Scene { outputs, apps: &APPS, windows: &windows, settings: &settings, ..Scene::default() }.open();
        stage.overview(1);
        hover(&stage, 460., 500.);
        golden!("shell", &format!("preview-{name}"), stage.desk.capture(1).part((400, 300, 480, 490)));
    }
}

#[test]
fn what_a_window_wears_at_every_scale_and_from_the_right() {
    let settings = "appearance.dark = true\ndock.pinned = []";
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
        let [left, top, width, height] = [400., 320., 480., 420.].map(|side| (side * scale) as u32);
        golden!("shell", &format!("preview-{name}"), stage.desk.capture(1).part((left, top, width, height)));
    }
}

#[test]
fn a_title_that_changes_on_the_desktop_costs_nothing() {
    let mut stage = one("Shopping");
    let cost = stage.desk.cost(|| {
        for i in 0..10 {
            stage.windows[0].toplevel.set_title(format!("{i}%"));
            stage.windows[0].surface.commit();
            stage.app.sync();
            stage.desk.advance(Duration::from_millis(100));
        }
    });
    assert_eq!(cost.commits(), 0, "{:?}", cost.commits);
    stage.overview(1);
    hover(&stage, 460., 500.);
    golden!("shell", "preview-changed", around_it(&stage));
}

#[test]
fn what_the_window_under_the_pointer_wears_is_over_the_dash_and_the_icon_of_another() {
    let settings = "appearance.dark = true\ndock.pinned = []";
    let mut stage = Scene { outputs: &["1280x640"], apps: &APPS, windows: &[], settings, ..Scene::default() }.open();
    let place = |stage: &mut Stage, name: &str, place, size| {
        let (app, level) = (format!("org.example.{name}"), Level::Normal);
        stage.desk.control(&Command::Wish { app: app.clone(), place: Some(place), level, listed: true, focus: true });
        stage.app.window(&app, size, 0xff80_8080)
    };
    let _below = place(&mut stage, "Notes", (440., 186.), (400, 300));
    let _above = place(&mut stage, "Files", (740., 60.), (200, 120));
    stage.overview(1);
    hover(&stage, 600., 400.);
    golden!("shell", "preview-over-all", stage.desk.capture(1).part((400, 100, 480, 540)));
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
        let settings = format!("appearance.dark = true\ndock.pinned = []\ndock.running = {running}");
        let scene = Scene { outputs: &["1280x960"], apps: &APPS, windows: &["Notes: "], ..Scene::default() };
        let stage = Scene { settings: &settings, ..scene }.open();
        stage.overview(1);
        let [x, y, ..] = WINDOW;
        hover(&stage, (x + 40) as f64, (y + 40) as f64);
        (around_it(&stage), stage.desk.capture(1).part((400, 860, 480, 90)))
    });
    let [(with, dash), (without, shorter)] = &pictures;
    assert!(dash != shorter, "the dash has one app less");
    assert!(with == without, "and the window is as it was");
}
