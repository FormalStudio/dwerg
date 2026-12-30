//! The tool over the overview, whose search has the keyboard, and what it leaves for programs that start later.

use std::{
    io::{Read, pipe},
    os::fd::AsFd,
    time::Instant,
};

use dwerg_test::{Client, Touch, root};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;

use super::*;
use crate::windows::{
    client::{App, Made},
    wish,
};

const PRINT: u32 = 99;
const OTHER: &str = "org.example.Other";
/// Below the search and the banner of a screenshot.
const VIEW: (u32, u32, u32, u32) = (0, 200, 1200, 600);

/// The picture that a program finds which connects only now and opens no window.
pub(super) fn clipboard(desk: &dwerg_test::Desk) -> Option<Image> {
    let mut reader = App::new(desk.connect_as(Client::Portal).connection.clone());
    let manager: ExtDataControlManagerV1 = reader.bind();
    let device = manager.get_data_device(&reader.seat, &reader.handle, ());
    reader.sync();
    let Some(Made::Control(offer)) = reader.made(&device).pop() else { return None };
    if !reader.told(&offer).iter().any(|kind| kind.contains("image/png")) {
        return None;
    }
    let (mut out, into) = pipe().unwrap();
    offer.receive("image/png".into(), into.as_fd());
    drop(into);
    reader.sync();
    let mut bytes = Vec::new();
    out.read_to_end(&mut bytes).unwrap();
    let picture = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.to_rgba8();
    Some(Image { width: picture.width(), height: picture.height(), pixels: picture.into_raw() })
}

fn copied(stage: &Stage, size: (u32, u32)) -> Image {
    stage.desk.until("the tool is gone", |report| !selecting(report));
    let mut picture = None;
    stage.desk.until("the picture is in the clipboard", |_| {
        picture = clipboard(&stage.desk).filter(|picture| (picture.width, picture.height) == size);
        picture.is_some()
    });
    picture.unwrap()
}

/// Goes on until the tool begins to close, and no further on a slow machine: it fades for a moment, and the picture of a
/// press that nobody asks for is dropped after 3 s.
fn escape(stage: &Stage) {
    stage.press(ESCAPE);
    let closes = (0..60).any(|_| {
        stage.desk.frame();
        stage.desk.settle();
        !selecting(&stage.desk.report())
    });
    assert!(closes, "the tool stays");
}

/// A desk with the overview open and one window on the last display. On a single one it is far from where its preview is.
struct Over {
    desk: Desk,
    /// The number of that display, and where it begins.
    on: (u32, f64),
    /// The size of the window with its frame.
    size: (u32, u32),
    preview: [f64; 4],
    _home: tempfile::TempDir,
    _window: dwerg_test::Window,
}

fn over(outputs: usize, settings: &str) -> Over {
    let home = tempfile::tempdir().unwrap();
    let variables = [
        "PATH=/usr/bin:/bin".to_owned(),
        format!("XDG_PICTURES_DIR={}/Pictures", home.path().display()),
        format!("HOME={}", home.path().display()),
    ];
    let environment = variables.each_ref().map(String::as_str);
    let scene = Scene {
        outputs: &["1200x800"; 2][..outputs],
        settings,
        apps: SETTINGS,
        windows: &[],
        environment: &environment,
        ..Scene::default()
    };
    let desk = Desk::open(scene, laptop());
    let stage = &desk.stage;
    let left = 1200. * (outputs - 1) as f64;
    // A place that is wished for does not choose the display, so there the window opens where the pointer is.
    if outputs == 1 {
        wish(&stage.desk, OTHER, (20., 60.));
    }
    stage.point(left + 600., 400.);
    let window = stage.app.borrow_mut().window(OTHER, (400, 300), 0xff02_52d8);
    stage.settle();
    let report = stage.desk.report();
    assert_eq!(report.on[0].2, outputs as u32, "the window is on another display");
    let [x, y, w, h] = report.places[0].1;
    let [right, bottom] = [x + w, y + h].map(f64::round);
    let size = ((right - x.round()) as u32, (bottom - y.round()) as u32);
    stage.overview(1);
    let [x, y, w, h] = stage.previews().pop().unwrap().map(|side| side as f64);
    stage.settle();
    Over { on: (outputs as u32, left), size, preview: [left + x, y, w, h], desk, _home: home, _window: window }
}

impl Over {
    /// With the pointer beside the previews, which have a title and a button under it.
    fn picture(&self) -> Image {
        self.desk.stage.point(self.on.1 + 60., 400.);
        self.desk.stage.settle();
        self.desk.stage.desk.capture(self.on.0).part(VIEW)
    }

    fn middle(&self) -> (f64, f64) {
        let [x, y, w, h] = self.preview;
        (x + w / 2., y + h / 2.)
    }
}

/// Leaves both pictures in artifacts when they are not the same.
#[track_caller]
fn same(what: &str, picture: &Image, before: &Image) {
    if picture == before {
        return;
    }
    let folder = root().join("artifacts/capture-overview-differs");
    fs::create_dir_all(&folder).unwrap();
    for (name, image) in [("before", before), ("now", picture)] {
        let file = folder.join(format!("{what} {name}.png"));
        image::save_buffer(file, &image.pixels, image.width, image.height, image::ColorType::Rgba8).unwrap();
    }
    panic!("{what}: different in {:?}", changed(before, picture));
}

#[test]
fn a_region_of_the_overview_is_in_the_clipboard_after_one_capture() {
    for outputs in [1, 2] {
        let over = over(outputs, UNTURNED);
        let (stage, left) = (&over.desk.stage, over.on.1);
        let before = over.picture();
        let region = stage.desk.capture(over.on.0).part((300, 250, 420, 310));
        stage.press(PRINT);
        stage.rest(selecting);
        stage.point(left + 300., 250.);
        stage.button(true);
        stage.point(left + 720., 560.);
        stage.button(false);
        same(&format!("the region on {outputs}"), &copied(stage, (420, 310)), &region);
        same(&format!("the overview after a region on {outputs}"), &over.picture(), &before);
    }
}

#[test]
fn a_window_is_picked_where_the_overview_shows_it() {
    for outputs in [1, 2] {
        let over = over(outputs, UNTURNED);
        let stage = &over.desk.stage;
        let before = over.picture();
        let [x, y, w, h] = over.preview;
        for corner in [(x + 9., y + 9.), (x + w - 9., y + h - 9.)] {
            stage.press(PRINT);
            stage.rest(selecting);
            stage.key(4); // 3, Window
            stage.point(corner.0, corner.1);
            stage.click(LEFT);
            let picture = copied(stage, over.size);
            assert_eq!(picture.at(picture.width / 2, picture.height / 2), [2, 82, 216, 255]);
        }
        same(&format!("the overview after a window on {outputs}"), &over.picture(), &before);
    }
}

#[test]
fn enter_right_after_the_tool_has_opened_takes_the_display_with_the_overview() {
    for outputs in [1, 2] {
        let over = over(outputs, DARK);
        let stage = &over.desk.stage;
        let before = over.picture();
        stage.press(PRINT);
        stage.desk.until("the tool opens", selecting);
        stage.press(ENTER);
        same(&format!("the display by enter on {outputs}"), &copied(stage, (1200, 800)).part(VIEW), &before);
        same(&format!("the overview after enter on {outputs}"), &over.picture(), &before);
    }
}

#[test]
fn the_screen_shortcut_copies_the_overview_without_a_tool() {
    for outputs in [1, 2] {
        let over = over(outputs, UNTURNED);
        let stage = &over.desk.stage;
        let before = over.picture();
        crate::input::press(&stage.desk, &[42, PRINT]); // Shift+Print
        same(&format!("the display by its key on {outputs}"), &copied(stage, (1200, 800)).part(VIEW), &before);
        same(&format!("the overview after the key on {outputs}"), &over.picture(), &before);
    }
}

#[test]
fn the_first_press_right_after_the_tool_has_opened_selects() {
    let over = over(2, DARK);
    let (stage, left) = (&over.desk.stage, over.on.1);
    let before = over.picture();
    let (x, y) = over.middle();
    stage.point(x, y);
    stage.press(PRINT);
    stage.desk.until("the tool opens", selecting);
    // Nothing of it is drawn before.
    stage.desk.frame();
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    stage.point(left + 40., 740.);
    stage.button(false);
    let size = ((x - left - 40.) as u32, (740. - y) as u32);
    let mut near = None;
    stage.desk.until("the drag is in the clipboard", |_| {
        near = clipboard(&stage.desk);
        near.is_some()
    });
    let near = near.unwrap();
    assert!(near.width.abs_diff(size.0) <= 1 && near.height.abs_diff(size.1) <= 1, "{} {}", near.width, near.height);
    same("the overview after the first press", &over.picture(), &before);
}

#[test]
fn a_finger_selects_and_picks_over_the_overview() {
    let over = over(2, UNTURNED);
    let (stage, left) = (&over.desk.stage, over.on.1);
    let before = over.picture();
    let finger = |touch| {
        stage.desk.touch(touch);
        stage.rest(|_| true);
    };
    stage.press(PRINT);
    stage.rest(selecting);
    finger(Touch::Down { finger: 0, x: left + 300., y: 250. });
    finger(Touch::Move { finger: 0, x: left + 500., y: 400. });
    finger(Touch::Move { finger: 0, x: left + 720., y: 560. });
    finger(Touch::Up { finger: 0 });
    copied(stage, (420, 310));
    same("the overview after a drag of a finger", &over.picture(), &before);
    stage.press(PRINT);
    stage.rest(selecting);
    stage.key(4); // 3, Window
    let (x, y) = over.middle();
    finger(Touch::Down { finger: 0, x, y });
    finger(Touch::Up { finger: 0 });
    copied(stage, over.size);
    same("the overview after a tap", &over.picture(), &before);
}

#[test]
fn escape_leaves_the_overview_and_the_next_press_opens_the_tool_again() {
    for outputs in [1, 2] {
        let over = over(outputs, DARK);
        let stage = &over.desk.stage;
        let before = over.picture();
        for _ in 0..3 {
            stage.press(PRINT);
            stage.desk.until("the tool opens", selecting);
            stage.press(ESCAPE);
            // The tool still fades here, and the picture of the press before may not be used up.
            stage.desk.until("the tool closes", |report| !selecting(report));
        }
        same(&format!("the overview after a escape on {outputs}"), &over.picture(), &before);
        assert!(clipboard(&stage.desk).is_none());
        stage.press(PRINT);
        stage.rest(selecting);
        escape(stage);
        stage.press(PRINT);
        stage.desk.until("the tool opens", selecting);
        stage.press(ENTER);
        same(
            &format!("the display while the last tool closes on {outputs}"),
            &copied(stage, (1200, 800)).part(VIEW),
            &before,
        );
    }
}

#[test]
fn a_second_press_while_the_tool_is_open_does_not_use_up_the_next_one() {
    let over = over(1, UNTURNED);
    let stage = &over.desk.stage;
    stage.press(PRINT);
    stage.rest(selecting);
    stage.press(PRINT);
    stage.desk.settle();
    escape(stage);
    stage.press(PRINT);
    stage.desk.until("the tool opens", selecting);
    stage.press(ENTER);
    copied(stage, (1200, 800));
}

#[test]
fn a_press_before_the_tool_is_there_leaves_the_overview_open() {
    let over = over(1, UNTURNED);
    let stage = &over.desk.stage;
    let before = over.picture();
    let (x, y) = over.middle();
    let button = |pressed| drop(stage.desk.control(&Command::Button { code: LEFT, pressed }));
    for (place, held) in [((x, y), true), ((x, y), false), ((60., 780.), true), ((60., 780.), false)] {
        stage.point(place.0, place.1);
        stage.desk.control(&Command::HoldCopies(true));
        stage.press(PRINT);
        button(true);
        if !held {
            button(false);
        }
        stage.desk.control(&Command::HoldCopies(false));
        stage.desk.until("the tool opens", selecting);
        if held {
            button(false);
        }
        stage.rest(selecting);
        stage.key(ESCAPE);
        stage.rest(|report| !selecting(report));
        same(&format!("the overview after an early press at {place:?} {held}"), &over.picture(), &before);
    }
}

#[test]
fn a_button_held_since_before_the_shortcut_does_nothing_below_the_tool() {
    let over = over(1, UNTURNED);
    let stage = &over.desk.stage;
    let before = over.picture();
    let (x, y) = over.middle();
    stage.point(x, y);
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    stage.press(PRINT);
    stage.desk.until("the tool opens", selecting);
    stage.desk.control(&Command::Button { code: LEFT, pressed: false });
    stage.rest(selecting);
    stage.key(ESCAPE);
    stage.rest(|report| !selecting(report));
    same("the overview after a held button", &over.picture(), &before);
}

#[test]
fn fifty_captures_leave_fifty_pictures() {
    let over = over(2, UNTURNED);
    let (stage, left) = (&over.desk.stage, over.on.1);
    let point = |x: f64, y: f64| drop(stage.desk.control(&Command::Pointer { x: left + x, y }));
    let button = |pressed| drop(stage.desk.control(&Command::Button { code: LEFT, pressed }));
    for shot in 0..50 {
        let (width, height) = (100 + 7 * shot, 90 + 5 * shot);
        stage.press(PRINT);
        stage.desk.until("the tool opens", selecting);
        point(200., 250.);
        button(true);
        point(200. + f64::from(width), 250. + f64::from(height));
        button(false);
        copied(stage, (width, height));
    }
}

#[test]
fn the_search_stays_quick_while_the_shell_owns_the_clipboard() {
    let over = over(1, UNTURNED);
    let stage = &over.desk.stage;
    crate::input::press(&stage.desk, &[42, PRINT]);
    copied(stage, (1200, 800));
    stage.settle();
    let before = stage.desk.capture(1).part((300, 40, 600, 60));
    let begin = Instant::now();
    crate::input::press(&stage.desk, &[29, 47]); // Ctrl+V
    stage.press(WORD[0]);
    stage.desk.until("the letter is in the search", |_| stage.desk.capture(1).part((300, 40, 600, 60)) != before);
    assert!(begin.elapsed().as_secs_f64() < 3., "the shell waited for itself: {:?}", begin.elapsed());
}
