//! The dash in the overview.

use dwerg_test::{Image, golden};
use wayland_client::{Proxy, protocol::wl_keyboard};

use crate::stage::*;

/// Colour icons of the theme that is in the container.
pub const APPS: [(&str, &str); 7] = [
    ("Browser", "text-html"),
    ("Videos", "video-x-generic"),
    ("Music", "audio-x-generic"),
    ("Files", "folder"),
    ("Software", "package-x-generic"),
    ("Editor", "text-x-script"),
    ("Notes", "x-office-document"),
];

/// The settings with the first of the apps pinned.
fn pinned(count: usize, more: &str) -> String {
    let ids: Vec<_> = APPS[..count].iter().map(|(name, _)| format!("org.example.{name}")).collect();
    format!("dock.pinned = {ids:?}\nappearance.dark = true\n{more}")
}

impl Stage {
    /// The lowest rows of an output, in which the dash is.
    fn foot(&self, output: u32, height: u32) -> Image {
        let whole = self.desk.capture(output);
        crop(&whole, whole.height - height, height)
    }

    /// Whether this app has the focus after a click on it.
    fn in_front(&self, name: &str) -> bool {
        self.desk.report().windows.last().is_some_and(|(_, app_id, _)| *app_id == format!("org.example.{name}"))
    }
}

fn down(rect: Rect, by: i64) -> Rect {
    [rect[0], rect[1] + by, rect[2], rect[3]]
}

#[test]
fn the_dash_is_where_gnomes_is() {
    let settings = pinned(6, "");
    let stage = Scene { settings: &settings, apps: &APPS, windows: &["Editor"], ..Scene::default() }.open();
    // GNOME's pictures are 1080 high, and these are the last 120 rows of it.
    let top = 1080 - 120;
    let closed = stage.foot(1, 120);
    stage.overview(1);
    let rest = stage.foot(1, 120);
    near("the dash", down(changed(&closed, &rest), top), gnome("overview-1", ".dash-background")[0]);
    let dot = gnome("overview-1", ".app-grid-running-dot")[0];
    let below = (91..97).flat_map(|y| (1082..1158).map(move |x| (x, y)));
    near("the dot", down(around(below.filter(|(x, y)| rest.at(*x, *y)[0] > 200)), top), dot);
    for item in gnome("overview-1", ".dash-item-container") {
        let [x, y, width, _] = item;
        stage.point((x + width / 2) as f64, (y + 40) as f64);
        near("an item", down(changed(&rest, &stage.foot(1, 120)), top), [x + 2, y + 12, 76, 76]);
    }
}

#[test]
fn the_dash_at_every_scale() {
    let outputs = ["1280x720", "1600x900@60*1.25", "1920x1080@60*1.5", "2560x1440@60*2"];
    let settings = pinned(5, "");
    let windows = ["Notes", "Files", "Notes"];
    for (output, scale) in outputs.into_iter().zip(["1", "1.25", "1.5", "2"]) {
        let scene =
            Scene { outputs: &[output], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
        let stage = scene.open();
        stage.overview(1);
        let high = (116. * scale.parse::<f64>().unwrap()) as u32;
        stage.point(640., 640.);
        golden!("shell", &format!("dash-{scale}x"), stage.foot(1, high));
    }
}

#[test]
fn a_dash_with_very_many_apps_and_one_with_none() {
    let names: Vec<_> = (0..40).map(|i| format!("App{i}")).collect();
    // The third has an icon that nothing has.
    let icon = |i: usize| if i == 2 { "no-such-icon" } else { APPS[i % APPS.len()].1 };
    let apps: Vec<_> = names.iter().enumerate().map(|(i, name)| (name.as_str(), icon(i))).collect();
    let ids: Vec<_> = names.iter().map(|name| format!("org.example.{name}")).collect();
    let settings = format!("dock.pinned = {ids:?}");
    let many = |output| {
        let scene = Scene { outputs: &[output], settings: &settings, apps: &apps, ..Scene::default() };
        Scene { focus: Some("focus-dash"), ..scene }.open()
    };
    let wide = many("1920x1080");
    wide.overview(1);
    golden!("shell", "dash-many", wide.foot(1, 84));
    let narrow = many("800x600");
    narrow.overview(1);
    golden!("shell", "dash-scrolls", narrow.foot(1, 84));
    for _ in 0..19 {
        narrow.press(RIGHT);
    }
    narrow.key(RIGHT);
    golden!("shell", "dash-scrolled", narrow.foot(1, 84));

    let settings = "dock.pinned = [\"org.example.Gone\"]";
    let none = Scene { outputs: &["800x600"], settings, windows: &[], ..Scene::default() }.open();
    none.overview(2);
    golden!("shell", "dash-empty", none.foot(1, 100));
}

#[test]
fn the_dash_from_the_right_and_with_the_keyboard() {
    let settings = pinned(3, "");
    let scene = Scene { outputs: &["800x600"], settings: &settings, apps: &APPS, ..Scene::default() };
    let stage = Scene { language: "ar_EG.UTF-8", focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    let first = stage.foot(1, 100);
    golden!("shell", "dash-rtl", first);
    stage.key(TAB);
    let second = stage.foot(1, 100);
    let [x, _, width, _] = changed(&first, &second);
    assert_eq!(width, 60 * 2 + 4, "the ring goes from one item to its neighbour, from x {x}");
    stage.key(RIGHT);
    assert!(stage.foot(1, 100) == first, "right is back where lines begin there");
    stage.key(RIGHT);
    stage.key(RIGHT);
    // The button is last, so this is the app before it, which has a window.
    stage.key(ENTER);
    assert!(stage.in_front("Notes"));
    stage.overview(1);
    let again = stage.foot(1, 100);
    assert_eq!(changed(&first, &again)[2], 60, "nothing is left of the ring");
    stage.key(RIGHT);
    assert!(stage.foot(1, 100) == again, "and the dash has let go of the keyboard");
}

#[test]
fn a_click_goes_to_the_window_or_starts_the_app() {
    let settings = pinned(3, "");
    let windows = ["Files", "Notes"];
    let scene = Scene { settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let stage = scene.open();
    let closed = stage.foot(1, 120);
    // Three pinned, a line, two that run and the button: 513 wide.
    let middle = |index: i64| (703 + 12 + 38 + index * 80 + if index > 2 { 13 } else { 0 }) as f64;
    stage.overview(1);
    stage.point(middle(3), 1010.);
    stage.click(LEFT);
    assert!(stage.in_front("Files") && !stage.started("Files"));
    assert!(stage.foot(1, 120) == closed, "the overview is closed");

    stage.overview(1);
    stage.point(middle(1), 1010.);
    stage.click(LEFT);
    assert!(stage.started("Videos") && stage.foot(1, 120) == closed);

    stage.overview(1);
    stage.point(middle(4), 1010.);
    stage.click(MIDDLE);
    assert!(stage.started("Notes") && stage.in_front("Files"));

    stage.overview(1);
    stage.point(middle(5), 1010.);
    stage.click(LEFT);
    stage.point(20., 500.);
    let apps = stage.foot(1, 120);
    stage.overview(1);
    assert!(apps != stage.foot(1, 120), "the button shows that the grid is open");
}

#[test]
fn the_menu_of_an_app() {
    let settings = pinned(3, "");
    let windows = ["Files", "Notes: Shopping", "Notes: Books to read"];
    let scene =
        Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let stage = scene.open();
    stage.overview(1);
    // Beside the windows, whose labels come under the pointer.
    stage.point(20., 500.);
    let rest = stage.desk.capture(1);
    // Three pinned, a line, two that run and the button, with icons of 48.
    let open = || {
        stage.point(610., 590.);
        stage.click(RIGHT_BUTTON);
    };
    open();
    golden!("shell", "dash-menu", stage.foot(1, 360));
    stage.key(ESCAPE);
    stage.point(20., 500.);
    assert!(stage.desk.capture(1) == rest, "Escape closes it");

    open();
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(DOWN);
    golden!("shell", "dash-menu-row", stage.foot(1, 360));
    stage.key(ENTER);
    assert!(stage.started("Notes"));

    stage.overview(1);
    open();
    stage.key(UP);
    stage.key(UP);
    stage.key(ENTER);
    stage.point(20., 500.);
    golden!("shell", "dash-pinned", stage.foot(1, 100));
    let saved = pinned(3, "").replace("\"]", "\", \"org.example.Notes\"]");
    assert_eq!(stage.settings(), saved);
}

#[test]
fn a_menu_longer_than_the_screen_and_one_by_a_key() {
    let settings = pinned(1, "");
    let mut windows = vec!["Browser: Weather"; 30];
    windows.push(
        "Browser: A window with a title that is longer than any menu may be wide, as those of web pages often are",
    );
    let scene =
        Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let stage = Scene { focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    stage.key(MENU);
    golden!("shell", "dash-menu-long", stage.desk.capture(1));
    for _ in 0..20 {
        stage.press(DOWN);
    }
    stage.key(DOWN);
    golden!("shell", "dash-menu-scrolled", stage.desk.capture(1));
}

#[test]
fn the_menu_shows_a_window_and_closes_all_of_an_app() {
    let settings = pinned(3, "");
    let windows = ["Files", "Notes: Shopping", "Notes: Books to read"];
    let scene =
        Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let mut stage = scene.open();
    let open = |stage: &Stage| {
        stage.overview(1);
        stage.point(610., 590.);
        stage.click(RIGHT_BUTTON);
    };
    open(&stage);
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.app.sync();
    let mut entered = stage.app.heard.keyboard.iter().filter_map(|event| match event {
        wl_keyboard::Event::Enter { surface, .. } => Some(surface),
        _ => None,
    });
    assert_eq!(entered.next_back(), Some(&stage.windows[1].surface), "the one that is not in front comes there");

    open(&stage);
    let menu = stage.desk.capture(1);
    stage.point(20., 300.);
    stage.click(LEFT);
    let [_, top, _, height] = changed(&menu, &stage.desk.capture(1));
    assert!(top < 310 && height > 230, "a press outside closes it");
    stage.app.sync();
    assert!(stage.app.heard.closing.is_empty());

    open(&stage);
    stage.key(UP);
    stage.key(ENTER);
    stage.app.sync();
    let mut closing: Vec<_> = stage.app.heard.closing.iter().collect();
    closing.sort_by_key(|window| window.id().protocol_id());
    assert_eq!(closing, [&stage.windows[1].toplevel, &stage.windows[2].toplevel]);
}

#[test]
fn a_menu_from_the_right_with_large_text() {
    let settings = pinned(3, "fonts.scale = 2.0");
    let windows = ["Browser: News", "Browser: Weather"];
    let scene =
        Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let stage = Scene { language: "ar_EG.UTF-8", focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    stage.key(MENU);
    golden!("shell", "dash-menu-large-rtl", stage.desk.capture(1));
}

#[test]
fn the_name_of_an_item_over_it() {
    let settings = pinned(3, "");
    let scene = Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, ..Scene::default() };
    let stage = scene.open();
    stage.overview(1);
    stage.point(20., 500.);
    let rest = stage.desk.capture(1);
    stage.point_for_popup(350., 590.);
    golden!("shell", "dash-label", stage.foot(1, 160));
    stage.point_for_popup(612., 590.);
    golden!("shell", "dash-label-button", stage.foot(1, 160));
    stage.point(20., 500.);
    assert!(stage.desk.capture(1) == rest, "it goes with the pointer");
}

#[test]
fn the_name_of_an_app_that_is_long_and_of_the_one_with_the_keyboard() {
    let long = "An app whose name is longer than any label may be wide, since somebody thought that funny";
    let apps = [(long, "text-html"), APPS[1]];
    let settings = format!("dock.pinned = [\"org.example.{long}\", \"org.example.{}\"]\nfonts.scale = 1.5", APPS[1].0);
    let scene = Scene { outputs: &["640x480"], settings: &settings, apps: &apps, windows: &[], ..Scene::default() };
    let stage = Scene { focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    golden!("shell", "dash-label-long", stage.foot(1, 170));
    stage.key(RIGHT);
    golden!("shell", "dash-label-keyboard", stage.foot(1, 170));
}
