//! The dash in the overview.

use std::time::Duration;

use dwerg_comp::control::Command;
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
    format!("dock.pinned = {ids:?}\nappearance.style = \"dark\"\n{more}")
}

impl Stage {
    /// The lowest rows of an output, in which the dash is.
    fn foot(&self, output: u32, height: u32) -> Image {
        let whole = self.desk.capture(output);
        crop(&whole, whole.height - height, height)
    }

    /// Lets go of the left button just after a refresh.
    fn release(&self) {
        self.after_a_refresh();
        self.desk.control(&Command::Button { code: LEFT, pressed: false });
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
    stage.overview(1);
    let rest = stage.foot(1, 120);
    let all = (0..120).flat_map(|y| (0..1920).map(move |x| (x, y)));
    near(
        "the dash",
        down(around(all.filter(|(x, y)| rest.at(*x, *y) != rest.at(0, 0))), top),
        gnome("overview-1", ".dash-background")[0],
    );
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
fn the_icons_keep_their_colours_when_the_pointer_crosses_the_dash() {
    let folder = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    let colours = std::array::from_fn::<_, 12, _>(|i| [32 + i as u8 * 17, 220 - i as u8 * 13, 61 + i as u8 * 9]);
    for (i, [r, g, b]) in colours.into_iter().enumerate() {
        let name = format!("App{i}");
        let mut path = folder.path().join(&name);
        if i % 2 == 0 {
            path.set_extension("svg");
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" fill="rgb({r},{g},{b})">
                <rect x="4" y="4" width="56" height="56" opacity="0.5"/>
                <rect x="12" y="12" width="40" height="40"/></svg>"#
            );
            std::fs::write(&path, svg).unwrap();
        } else {
            path.set_extension("png");
            image::RgbaImage::from_fn(64, 64, |x, y| {
                let alpha = match x.min(y).min(63 - x).min(63 - y) {
                    0..=3 => 0,
                    4..=11 => 128,
                    _ => 255,
                };
                image::Rgba([r, g, b, alpha])
            })
            .save(&path)
            .unwrap();
        }
        files.push((name, path));
    }
    let apps: Vec<_> = files.iter().map(|(name, path)| (name.as_str(), path.to_str().unwrap())).collect();
    let ids: Vec<_> = apps.iter().map(|(name, _)| format!("org.example.{name}")).collect();
    let settings = format!("dock.pinned = {ids:?}\nappearance.style = \"dark\"");
    for (output, scale) in [("1280x720", 1), ("2560x1440@60*2", 2)] {
        let stage =
            Scene { outputs: &[output], settings: &settings, apps: &apps, windows: &[], ..Scene::default() }.open();
        stage.overview(1);
        // Twelve pins and the grid button, 80 apart. The middle of each tile is 62 above the bottom.
        let centre = |i: usize| 160 + i as u32 * 80;
        let icons = || {
            let foot = stage.foot(1, 124 * scale);
            (0..colours.len())
                .map(|i| foot.part(((centre(i) - 32) * scale, 30 * scale, 64 * scale, 64 * scale)))
                .collect::<Vec<_>>()
        };
        let before = icons();
        for hovered in [5, 6] {
            stage.point(centre(hovered).into(), 658.);
            let during = icons();
            stage.point(20., 500.);
            let after = icons();
            for (i, [r, g, b]) in colours.into_iter().enumerate() {
                let context = format!("{output}, icon {i}, pointer over {hovered}");
                let inside = before[i].part((16 * scale, 16 * scale, 32 * scale, 32 * scale));
                for pixel in inside.pixels.as_chunks::<4>().0 {
                    assert_eq!(*pixel, [r, g, b, 255], "{context}");
                }
                if i == hovered {
                    assert!(during[i].part((16 * scale, 16 * scale, 32 * scale, 32 * scale)) == inside, "{context}");
                    // The highlight shows through the transparent margin and the half-opaque edge.
                    for x in [2, 8] {
                        assert_ne!(
                            before[i].at(x * scale, 32 * scale),
                            during[i].at(x * scale, 32 * scale),
                            "{context}"
                        );
                    }
                } else {
                    assert!(during[i] == before[i], "a neighbour changed at {context}");
                }
                assert!(after[i] == before[i], "the icon did not return at {context}");
            }
        }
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
    narrow.point(20., 300.);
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
    stage.point(20., 300.);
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
    stage.starts("Videos");
    assert!(stage.foot(1, 120) == closed);

    stage.overview(1);
    stage.point(middle(4), 1010.);
    stage.click(MIDDLE);
    stage.starts("Notes");
    assert!(stage.in_front("Files"));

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
    stage.starts("Notes");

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

/// Who writes the file waits for its folder, and the pins that wait are newer than what is in the file.
#[test]
fn a_pin_on_its_way_into_the_file_outlives_another_change_of_it() {
    let settings = pinned(3, "dock.running = true\n");
    let windows = ["Files", "Notes: Shopping", "Notes: Books to read"];
    let scene =
        Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let stage = scene.open();
    stage.overview(1);
    let folder = std::fs::File::open(stage.folder()).unwrap();
    folder.lock().unwrap();
    // As in the test before this one.
    stage.point(610., 590.);
    stage.click(RIGHT_BUTTON);
    stage.key(UP);
    stage.key(UP);
    stage.key(ENTER);
    stage.point(20., 500.);
    let before = stage.foot(1, 100);
    // Only what is pinned stays then.
    stage.edit_settings("dock.running = true", "dock.running = false\nfonts.scale = 1.25");
    stage.desk.until("the shell has the settings", |_| stage.foot(1, 100) != before);
    stage.rest(|_| true);
    let waits = stage.foot(1, 100);
    assert!(!stage.settings().contains("Notes"));
    folder.unlock().unwrap();
    stage.desk.until("it is in the file", |_| stage.settings().contains("Notes"));
    stage.rest(|_| true);
    assert!(stage.foot(1, 100) == waits);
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
    let stage = scene.open();
    let open = |stage: &Stage| {
        stage.overview(1);
        stage.point(610., 590.);
        stage.click(RIGHT_BUTTON);
    };
    open(&stage);
    stage.key(DOWN);
    stage.key(DOWN);
    stage.key(ENTER);
    stage.app.borrow_mut().sync();
    let entered = stage.app.borrow().heard.keyboard.iter().rev().find_map(|event| match event {
        wl_keyboard::Event::Enter { surface, .. } => Some(surface.clone()),
        _ => None,
    });
    assert_eq!(entered.as_ref(), Some(&stage.windows[1].surface), "the one that is not in front comes there");

    open(&stage);
    let menu = stage.desk.capture(1);
    stage.point(20., 300.);
    stage.click(LEFT);
    let [_, top, _, height] = changed(&menu, &stage.desk.capture(1));
    assert!(top < 310 && height > 230, "a press outside closes it");
    stage.app.borrow_mut().sync();
    assert!(stage.app.borrow().heard.closing.is_empty());

    open(&stage);
    stage.key(UP);
    stage.key(ENTER);
    stage.app.borrow_mut().sync();
    let mut closing = stage.app.borrow().heard.closing.clone();
    closing.sort_by_key(|window| window.id().protocol_id());
    assert_eq!(closing, [1, 2].map(|window| stage.windows[window].toplevel.clone()));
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

/// Four that are pinned and one that runs, each with a tile of 60 every 64, from 293 with the first of them.
fn row(more: &str) -> Stage {
    let settings = pinned(4, more);
    let stage = Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, ..Scene::default() }.open();
    stage.overview(1);
    stage.point(20., 500.);
    stage
}

/// The middles of the four, the running one and the button.
const ROW: [f64; 6] = [311.5, 375.5, 439.5, 503.5, 580.5, 644.5];
const ACROSS: f64 = 586.;
/// The part of the output that the films show.
const FILM: (u32, u32, u32, u32) = (200, 430, 560, 210);

fn pins(stage: &Stage) -> Vec<String> {
    let file: toml::Table = stage.settings().parse().unwrap();
    let pins = file["dock"]["pinned"].as_array().unwrap().iter().map(|pin| pin.as_str().unwrap().to_owned());
    pins.map(|pin| pin.trim_start_matches("org.example.").to_owned()).collect()
}

/// Lets go of what is carried, and takes pictures of it these many milliseconds after that and when all is at rest.
fn let_go(stage: &Stage, moments: &[u64]) -> Vec<Image> {
    let mut now = 34;
    stage.release();
    stage.desk.advance(Duration::from_millis(now));
    // The dash closes its gap in the shell's time, and is done with that in the next picture.
    std::thread::sleep(Duration::from_millis(500));
    let picture = |moment: &u64| {
        stage.desk.advance(Duration::from_millis(moment - now));
        now = *moment;
        stage.desk.capture(1).part(FILM)
    };
    let mut pictures: Vec<_> = moments.iter().map(picture).collect();
    stage.settle();
    if !moments.is_empty() {
        pictures.push(stage.desk.capture(1).part(FILM));
    }
    pictures
}

#[test]
fn an_app_is_carried_to_another_place() {
    let stage = row("");
    let rest = stage.desk.capture(1);
    stage.point(ROW[0], ACROSS);
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    stage.point(ROW[0] + 3., ACROSS - 7.);
    let mut pictures = vec![rest.part(FILM), stage.desk.capture(1).part(FILM)];
    stage.point(ROW[1] + 40., ACROSS - 20.);
    stage.settle();
    pictures.push(stage.desk.capture(1).part(FILM));
    stage.point(ROW[2] + 40., ACROSS - 30.);
    stage.settle();
    pictures.push(stage.desk.capture(1).part(FILM));
    let still = |stage: &Stage| stage.desk.advance(Duration::from_secs(2));
    let cost = stage.desk.cost(|| {
        stage.desk.control(&Command::Pointer { x: ROW[2] + 34., y: ACROSS - 20. });
        stage.desk.control(&Command::Pointer { x: ROW[2] + 40., y: ACROSS - 30. });
        still(&stage);
    });
    assert_eq!(cost.commits(), 0, "the shell draws nothing while the hand is over the same place");
    pictures.extend(let_go(&stage, &[70, 110, 200]));
    stage.point(20., 500.);
    let after = stage.desk.capture(1);
    golden!("shell", "dash-moved", Image::row(&pictures));
    assert_eq!(stage.desk.cost(|| still(&stage)).commits(), 0, "and nothing after it is there");
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser", "Files"]);
    let [x, _, width, _] = changed(&crop(&rest, 540, 100), &crop(&after, 540, 100));
    assert!(x >= 281 && x + width <= 470, "only the three that have changed places are other ones: {x} and {width}");

    // The pointer is as before: it shows what it is on, and a click opens that.
    stage.point(ROW[0], ACROSS);
    let [x, _, width, _] = changed(&crop(&after, 540, 100), &stage.foot(1, 100));
    assert_eq!((x, width), (284, 60));
    stage.click(LEFT);
    stage.starts("Videos");
    assert!(!stage.started("Browser"));
}

#[test]
fn with_reduced_motion_the_dash_makes_room_at_once() {
    let more = "motion.reduced = true";
    let stage = row(more);
    stage.desk.control(&Command::Settings { toml: more.into() });
    stage.carry((ROW[0], ACROSS), (ROW[0] + 10., ACROSS - 20.));
    let mut pictures = vec![stage.desk.capture(1).part(FILM)];
    // The hand has to rest for a moment, in the shell's time, before there is room.
    let room = |x: f64| {
        let cost = stage.desk.cost(|| {
            stage.desk.control(&Command::Pointer { x, y: ACROSS - 30. });
            std::thread::sleep(Duration::from_millis(300));
            stage.desk.advance(Duration::from_secs(1));
        });
        assert_eq!(cost.commits(), 1, "{:?}", cost.commits);
        stage.desk.capture(1).part(FILM)
    };
    pictures.extend([room(ROW[1] + 40.), room(ROW[2] + 40.)]);
    pictures.extend(let_go(&stage, &[70, 110]));
    golden!("shell", "dash-moved-still", Image::row(&pictures));
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser", "Files"]);
}

#[test]
fn an_app_that_is_let_go_elsewhere_flies_back() {
    let stage = row("");
    let rest = stage.desk.capture(1);
    stage.carry((ROW[1], ACROSS), (700., 480.));
    let mut pictures = vec![stage.desk.capture(1).part(FILM)];
    pictures.extend(let_go(&stage, &[70, 140, 250]));
    stage.point(20., 500.);
    let after = stage.desk.capture(1);
    golden!("shell", "dash-home", Image::row(&pictures));
    assert!(after == rest, "everything is as it was");
    // The same with a place that would change nothing, and with Escape over one that would.
    stage.carry((ROW[1], ACROSS), (ROW[2] - 40., ACROSS - 10.));
    let_go(&stage, &[]);
    stage.carry((ROW[1], ACROSS), (ROW[3] + 40., ACROSS - 10.));
    stage.key(ESCAPE);
    let_go(&stage, &[]);
    stage.point(20., 500.);
    assert!(stage.desk.capture(1) == rest, "everything is as it was");
    assert_eq!(pins(&stage), ["Browser", "Videos", "Music", "Files"]);
}

#[test]
fn the_button_takes_an_app_from_the_pinned_ones() {
    let stage = row("");
    stage.carry((ROW[2], ACROSS), (ROW[5], ACROSS));
    golden!("shell", "dash-unpin", stage.foot(1, 160));
    let_go(&stage, &[]);
    stage.point(20., 500.);
    golden!("shell", "dash-unpinned", stage.foot(1, 160));
    assert_eq!(pins(&stage), ["Browser", "Videos", "Files"]);
}

#[test]
fn an_app_that_is_not_installed_can_not_be_pinned() {
    let settings = pinned(3, "");
    let windows = ["Strange"];
    let scene =
        Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, windows: &windows, ..Scene::default() };
    let stage = Scene { focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    stage.key(LEFT_KEY);
    stage.key(LEFT_KEY);
    let focused = stage.foot(1, 90);
    stage.desk.control(&Command::Key { code: ALT, pressed: true });
    stage.key(LEFT_KEY);
    stage.desk.control(&Command::Key { code: ALT, pressed: false });
    assert!(stage.foot(1, 90) == focused, "a key does not move it");

    stage.point(20., 500.);
    stage.carry((ROW[4] - 32., ACROSS), (ROW[1], ACROSS - 60.));
    let row = |stage: &Stage| stage.desk.capture(1).part((280, 550, 210, 80));
    let rest = row(&stage);
    stage.point(ROW[1], ACROSS - 10.);
    stage.settle();
    stage.point(ROW[1], ACROSS - 60.);
    assert!(row(&stage) == rest, "there is no room made for it");
    stage.point(ROW[1], ACROSS - 10.);
    let_go(&stage, &[]);
    assert_eq!(stage.settings(), settings);
}

#[test]
fn the_keyboard_goes_on_from_an_app_that_goes() {
    let settings = pinned(3, "");
    let scene = Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, ..Scene::default() };
    let mut stage = Scene { focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    stage.key(MENU);
    stage.key(UP);
    stage.key(ENTER);
    assert_eq!(pins(&stage), ["Videos", "Music"]);
    // The next one, and then the one that runs.
    stage.key(RIGHT);
    stage.key(RIGHT);
    let window = stage.windows.pop().unwrap();
    window.toplevel.destroy();
    window.surface.destroy();
    stage.app.borrow_mut().sync();
    stage.rest(|_| true);
    // From the button, which is last.
    stage.key(LEFT_KEY);
    stage.key(LEFT_KEY);
    stage.key(ENTER);
    stage.starts("Videos");
    assert!(!stage.started("Music"));
}

#[test]
fn an_app_that_runs_is_pinned_where_it_is_let_go() {
    let settings = pinned(3, "");
    let scene = Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, ..Scene::default() };
    let stage = Scene { language: "ar_EG.UTF-8", ..scene }.open();
    stage.overview(1);
    // One less is pinned, so all are half a tile nearer to the middle, and it begins at the right.
    stage.carry((960. - ROW[4] + 32., ACROSS), (960. - ROW[1], ACROSS - 10.));
    golden!("shell", "dash-pins-rtl", stage.foot(1, 160));
    let_go(&stage, &[]);
    assert_eq!(pins(&stage), ["Browser", "Notes", "Videos", "Music"]);
}

#[test]
fn the_keyboard_moves_an_app_too() {
    let settings = pinned(3, "");
    let scene = Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, ..Scene::default() };
    let stage = Scene { focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    let with_alt = |code| {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.key(code);
        stage.desk.control(&Command::Key { code: ALT, pressed: false });
    };
    stage.point(20., 300.);
    // The name over the item is darker than all that is behind it.
    let name = || {
        let over = crop(&stage.desk.capture(1), 500, 40);
        let dark = (0..40).flat_map(|y| (0..960).map(move |x| (x, y))).filter(|(x, y)| over.at(*x, *y)[0] < 20);
        let [x, _, width, _] = around(dark);
        x + width / 2
    };
    let first = name();
    with_alt(LEFT_KEY);
    assert_eq!(stage.settings(), settings, "the first can not go further back");
    with_alt(RIGHT);
    assert_eq!(pins(&stage), ["Videos", "Browser", "Music"]);
    assert_eq!(name() - first, 64, "its name goes along");
    with_alt(RIGHT);
    with_alt(RIGHT);
    assert_eq!(name() - first, 128);
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser"]);
    stage.key(RIGHT);
    with_alt(LEFT_KEY);
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser", "Notes"]);
    with_alt(LEFT_KEY);
    assert_eq!(pins(&stage), ["Videos", "Music", "Notes", "Browser"]);
}

#[test]
fn a_pin_goes_into_the_file_as_it_is_now_whatever_else_is_wrong_in_it() {
    let settings = pinned(2, "[dock2]\n# Mine\nx = 1\n");
    let scene = Scene { outputs: &["960x640"], settings: &settings, apps: &APPS, ..Scene::default() };
    let stage = Scene { focus: Some("focus-dash"), ..scene }.open();
    stage.overview(1);
    stage.edit_settings("Videos\"", "Videos\", \"org.example.Music\"");
    let with_alt = |code| {
        stage.desk.control(&Command::Key { code: ALT, pressed: true });
        stage.key(code);
        stage.desk.control(&Command::Key { code: ALT, pressed: false });
    };
    with_alt(RIGHT);
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser"], "it goes to the end, which is another one now");
    assert!(stage.settings().ends_with("[dock2]\n# Mine\nx = 1\n"));
    with_alt(LEFT_KEY);
    assert_eq!(pins(&stage), ["Videos", "Browser", "Music"], "the dash has the one of the editor too");
}

/// A dash with this many apps, on an output that is too narrow for them.
fn narrow(count: usize) -> Stage {
    let names: Vec<_> = (0..count).map(|i| format!("App{i}")).collect();
    let apps: Vec<_> = names.iter().enumerate().map(|(i, name)| (name.as_str(), APPS[i % APPS.len()].1)).collect();
    let ids: Vec<_> = names.iter().map(|name| format!("org.example.{name}")).collect();
    let settings = format!("dock.pinned = {ids:?}");
    let scene = Scene { outputs: &["800x600"], settings: &settings, apps: &apps, windows: &[], ..Scene::default() };
    let stage = scene.open();
    stage.overview(1);
    stage
}

/// Its first apps.
fn first(stage: &Stage) -> Image {
    stage.desk.capture(1).part((20, 520, 100, 60))
}

/// The same after the hand has been somewhere for a while.
fn later(stage: &Stage) -> Image {
    std::thread::sleep(Duration::from_millis(500));
    stage.settle();
    first(stage)
}

#[test]
fn apps_that_do_not_fit_scroll_under_a_carried_one() {
    let stage = narrow(40);
    // Two points over the same place, of which the second is near enough to the end.
    stage.carry((46., 554.), (640., 554.));
    let rest = first(&stage);
    assert!(later(&stage) == rest, "they wait");
    stage.point(704., 554.);
    assert!(later(&stage) != rest, "they scroll");
    stage.point(720., 554.);
    stage.settle();
    golden!("shell", "dash-carried-far", stage.foot(1, 120));
    let_go(&stage, &[]);
    let pins = pins(&stage);
    assert_eq!((pins.len(), pins[39].as_str()), (40, "App0"));
}

#[test]
fn an_app_that_scrolled_out_of_sight_flies_to_the_end_it_is_behind() {
    let stage = narrow(16);
    let pinned = pins(&stage);
    stage.carry((46., 554.), (700., 554.));
    let mut before = first(&stage);
    loop {
        match later(&stage) {
            now if now == before => break,
            now => before = now,
        }
    }
    stage.point(400., 300.);
    stage.release();
    let part = |stage: &Stage| stage.desk.capture(1).part((0, 260, 460, 340));
    let mut film = Vec::new();
    for _ in 0..4 {
        stage.desk.advance(Duration::from_millis(50));
        film.push(part(&stage));
    }
    stage.settle();
    film.push(part(&stage));
    golden!("shell", "dash-home-hidden", Image::row(&film));
    let at = |picture: &Image| changed(picture, &film[4]);
    let [begins, goes] = [at(&film[0]), at(&film[2])];
    assert!(goes[0] < begins[0] && goes[1] > begins[1] && goes[2] < begins[2], "{begins:?}, {goes:?}");
    assert_eq!(pins(&stage), pinned);
}

#[test]
fn an_app_flies_back_to_where_its_place_is_by_then() {
    let mut stage = row("");
    stage.carry((ROW[1], ACROSS), (700., 480.));
    let window = stage.app.borrow_mut().window("org.example.Editor", (400, 300), 0xff80_8080);
    stage.app.borrow_mut().sync();
    stage.windows.push(window);
    stage.settle();
    let mut pictures = vec![stage.desk.capture(1).part(FILM)];
    pictures.extend(let_go(&stage, &[70, 140, 250, 400]));
    golden!("shell", "dash-home-moved", Image::row(&pictures));
    let [there, after] = [&pictures[4], &pictures[5]];
    let [_, _, width, _] = changed(&crop(there, 120, 90), &crop(after, 120, 90));
    assert!(width < 60, "it lies over its own place, or something else than that would differ: {width}");
}

#[test]
fn an_app_is_carried_to_another_output_and_back() {
    let settings = pinned(3, "");
    let outputs = &["960x640", "960x640"];
    let stage = Scene { outputs, settings: &settings, apps: &APPS, ..Scene::default() }.open();
    stage.desk.control(&Command::Settings { toml: "bar.displays = \"all\"".into() });
    stage.overview(1);
    stage.point(20., 500.);
    let both = || [1, 2].map(|output| stage.foot(output, 100));
    let rest = both();
    // The three, a line, the one that runs and the button. The dash is on the primary output only.
    let [first, third] = [343.5, 471.5];
    stage.carry((first, ACROSS), (980., ACROSS));
    let mut film = vec![Image::row(&both())];
    stage.release();
    for _ in 0..3 {
        stage.desk.advance(Duration::from_millis(60));
        film.push(Image::row(&both()));
    }
    stage.settle();
    assert!(both() == rest, "it flies back over the edge between them");
    assert_eq!(pins(&stage), ["Browser", "Videos", "Music"]);

    stage.carry((first, ACROSS), (1400., ACROSS));
    stage.point(third + 40., ACROSS);
    stage.settle();
    film.push(Image::row(&both()));
    let Image { width, height, .. } = film[0];
    let pixels = film.iter().flat_map(|picture| picture.pixels.clone()).collect();
    golden!("shell", "dash-two-outputs", Image { width, height: height * film.len() as u32, pixels });
    let_go(&stage, &[]);
    assert_eq!(pins(&stage), ["Videos", "Music", "Browser"]);
}

#[test]
fn the_app_grid_stays_above_the_dash_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let icon = dir.path().join("grid.png");
    image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 0, 255, 255])).save(&icon).unwrap();
    let names = (0..24).map(|i| format!("App{i}")).collect::<Vec<_>>();
    let apps = names.iter().map(|name| (name.as_str(), icon.to_str().unwrap())).collect::<Vec<_>>();
    let settings = "dock.pinned = []\nappearance.style = \"dark\"";
    let stage = Scene { outputs: &["1280x720"], apps: &apps, settings, ..Scene::default() }.open();
    stage.overview(2);
    let pink = |image: &Image| {
        image.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 170 && p[1] < 90 && p[2] > 170).count()
    };
    assert!(pink(&stage.desk.capture(1)) > 1000, "the grid must actually draw the test icons");
    for tick in (0..=20).chain((0..20).rev()) {
        let at = 1. + f64::from(tick) / 20.;
        stage.desk.control(&Command::Hold { overview: Some(at), workspace: None });
        stage.desk.frame();
        assert_eq!(pink(&stage.foot(1, 112)), 0, "grid entered the dash at {at}");
    }
}
