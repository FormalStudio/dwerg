//! The two shortcuts in the first row. Keep the saved picture and the clipboard in this desk alone.

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command as Program};

use async_io::block_on;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Role;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1, Options,
};

use super::*;
use crate::{
    now_playing::players::{Bus, PLAYING, Track},
    protocols::capture::{Stream, opaque},
    windows::client::App,
};

mod overview;

use overview::clipboard;

fn program_in(folder: &Path, name: &str, body: &str) {
    let path = folder.join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_battery_opens_the_power_page_even_when_settings_is_already_running() {
    let bin = tempfile::tempdir().unwrap();
    program_in(bin.path(), "dwerg-settings", r#"printf '%s' "$@" > "$XDG_DATA_HOME/argument""#);
    let path = format!("PATH={}:/usr/bin:/bin", bin.path().display());
    let desk = Desk::open(Scene { apps: SETTINGS, environment: &[&path], windows: &[], ..Scene::default() }, laptop());
    let stage = &desk.stage;
    let _settings = stage.app.borrow_mut().window("org.dwerg.Settings", (400, 300), 0xff808080);
    let _other = stage.app.borrow_mut().window("org.example.Other", (400, 300), 0xffababab);
    stage.rest(|r| r.windows.len() == 2);
    desk.show();
    desk.click(38., 38.);
    let argument = stage.folder().join("argument");
    stage.desk.until("the battery shows the power page of the open Settings window", |report| {
        !quick(report).open
            && report.windows.last().is_some_and(|(_, id, _)| id == "org.dwerg.Settings")
            && fs::read_to_string(&argument).is_ok_and(|arg| arg == "power")
    });
}

fn studio(home: &Path, output: &str) -> Desk {
    studio_with(home, &[output], UNTURNED)
}

fn studio_with(home: &Path, outputs: &[&str], settings: &str) -> Desk {
    let path = format!("PATH={}:/usr/bin:/bin", home.display());
    let pictures = format!("XDG_PICTURES_DIR={}/Pictures", home.display());
    let home = format!("HOME={}", home.display());
    let scene =
        Scene { apps: SETTINGS, environment: &[&path, &pictures, &home], outputs, settings, ..Scene::default() };
    Desk::open(scene, laptop())
}

fn selecting(report: &Report) -> bool {
    report.surfaces.iter().any(|surface| surface.name == "screenshot" && surface.open)
}

fn begin(desk: &Desk) {
    desk.show();
    desk.click(214., 38.);
    desk.stage.rest(|report| !quick(report).open && selecting(report));
}

fn saved(stage: &Stage, home: &Path) -> Image {
    let mut copy = None;
    stage.desk.until("the tool is gone and the picture copied", |report| {
        copy = clipboard(&stage.desk);
        !selecting(report) && copy.is_some()
    });
    let pictures = || fs::read_dir(home.join("Pictures/Screenshots")).into_iter().flatten().flatten();
    let mut picture = None;
    stage.desk.until("the picture is saved", |_| {
        picture = pictures().next().and_then(|file| image::open(file.path()).ok());
        picture.is_some()
    });
    assert_eq!(pictures().count(), 1, "more than one picture was saved");
    let picture = picture.unwrap().to_rgba8();
    let picture = Image { width: picture.width(), height: picture.height(), pixels: picture.into_raw() };
    assert!(copy.unwrap() == picture, "the clipboard has a different picture");
    picture
}

#[test]
fn escape_saves_nothing_and_enter_takes_the_display_without_the_popup() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    begin(&desk);
    stage.key(ESCAPE);
    stage.rest(|report| !selecting(report));
    assert!(clipboard(&stage.desk).is_none());
    assert!(!home.path().join("Pictures/Screenshots").exists());
    stage.settle();
    let before = stage.desk.capture(1);
    begin(&desk);
    stage.key(ENTER);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (1200, 800));
    let under_popup = (850, 80, 320, 320);
    assert!(picture.part(under_popup) == before.part(under_popup), "the popup or the tool is in the picture");
}

#[test]
fn print_can_select_on_another_display_at_its_native_scale() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio_with(home.path(), &["1200x800", "1800x1200*1.5"], UNTURNED);
    let stage = &desk.stage;
    let frozen = stage.desk.capture(2).part((300, 225, 600, 450));
    stage.key(99); // Print
    stage.rest(selecting);
    stage.point(1200. + 200., 150.);
    stage.button(true);
    stage.point(1200. + 600., 450.);
    stage.button(false);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (600, 450));
    assert!(picture == frozen, "the selection came from the wrong display or scale");
}

#[test]
fn enter_follows_the_pointer_across_displays_and_escape_closes_both() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio_with(home.path(), &["1200x800", "1000x700"], UNTURNED);
    let stage = &desk.stage;
    begin(&desk);
    stage.point(1500., 300.);
    stage.point(300., 300.);
    stage.key(ESCAPE);
    stage.rest(|r| !selecting(r));
    assert!(clipboard(&stage.desk).is_none());
    begin(&desk);
    stage.point(1500., 300.);
    stage.key(ENTER);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (1000, 700));
}

#[test]
fn window_mode_can_pick_a_window_after_crossing_displays() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio_with(home.path(), &["1200x800", "1200x800"], UNTURNED);
    let stage = &desk.stage;
    crate::windows::wish(&stage.desk, "org.example.Other", (1500., 200.));
    let other = stage.app.borrow_mut().window("org.example.Other", (400, 300), 0xff0252d8);
    stage.settle();
    let [x, y, w, h] = stage.desk.capture(2).bounds([2, 82, 216, 255]).unwrap();
    stage.point(300., 300.);
    stage.key(99);
    stage.rest(selecting);
    stage.key(4); // 3, Window
    stage.app.borrow_mut().commit(&other.surface, (400, 300), 0xffff0000);
    stage.point(1200. + x + w / 2., y + h / 2.);
    stage.click(LEFT);
    let picture = saved(stage, home.path());
    assert!(picture.bounds([2, 82, 216, 255]).is_some());
    assert!(picture.width < 1200);
}

#[test]
fn dragging_backwards_crops_the_frozen_picture_at_the_displays_native_scale() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1800x1200*1.5");
    let stage = &desk.stage;
    let surface = &stage.windows[0].surface;
    stage.app.borrow_mut().commit(surface, (400, 300), 0xff0252d8);
    stage.settle();
    let before = stage.desk.capture(1).part((750, 540, 540, 360));
    assert!(before.bounds([2, 82, 216, 255]).is_some(), "the region must include the blue window");
    begin(&desk);
    stage.app.borrow_mut().commit(surface, (400, 300), 0xffff0000);
    stage.point(860., 600.);
    stage.button(true);
    stage.point(500., 360.);
    stage.button(false);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (540, 360));
    assert!(picture == before, "the selection must use the exact pixels from before the window changed");
}

#[test]
fn selection_ignores_windows_and_a_click_cannot_save_the_wrong_picture() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    let [x, y, w, h] = stage.desk.report().places[0].1;
    begin(&desk);
    stage.point(16., 100.);
    stage.settle();
    let idle = stage.desk.capture(1);
    stage.point(x + w / 2., y + h / 2.);
    stage.settle();
    assert!(stage.desk.capture(1) == idle, "the pointer entering a window highlighted it in Selection");
    stage.click(LEFT);
    stage.settle();
    assert!(selecting(&stage.desk.report()));
    assert!(clipboard(&stage.desk).is_none());
    stage.key(4); // 3, Window
    stage.settle();
    let above_bar = (0, 0, 1200, 660);
    assert!(stage.desk.capture(1).part(above_bar) != idle.part(above_bar));
    stage.key(3); // 2, Selection
    stage.point(x + 24., y + 34.);
    stage.settle();
    assert!(stage.desk.capture(1) == idle);
    stage.button(true);
    stage.point(x + 124., y + 114.);
    let inside = (x as u32 + 28, y as u32 + 38, 92, 72);
    let outside = (x as u32 + 5, y as u32 + 38, 12, 72);
    assert!(stage.desk.capture(1).part(outside) != idle.part(outside), "the preview did not dim the outside");
    assert!(stage.desk.capture(1).part(inside) == idle.part(inside), "the preview tinted the selected pixels");
    stage.button(false);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (100, 80));
}

#[test]
fn a_click_in_window_mode_takes_the_window() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    let [x, y, width, height] = stage.desk.report().places[0].1;
    let before = stage.desk.capture(1);
    begin(&desk);
    stage.key(4); // 3, Window
    stage.point(x + width / 2., y + height / 2.);
    stage.click(LEFT);
    let picture = saved(stage, home.path());
    let [x, y, right, bottom] = [x, y, x + width, y + height].map(|edge| edge.round() as u32);
    assert_eq!((picture.width, picture.height), (right - x, bottom - y));
    let inside = (20, 80, 120, 80);
    assert!(picture.part(inside) == before.part((x + 20, y + 80, 120, 80)), "the window was cropped elsewhere");
}

#[test]
fn print_opens_the_same_picker_and_screen_mode_ignores_the_window_under_the_pointer() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    stage.key(99); // Print
    stage.rest(selecting);
    stage.key(2); // 1, Screen
    let [x, y, width, height] = stage.desk.report().places[0].1;
    stage.point(x + width / 2., y + height / 2.);
    stage.click(LEFT);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (1200, 800));
}

#[test]
fn the_toolbar_never_starts_a_selection_and_cancel_never_saves() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    begin(&desk);
    for x in [365., 468., 578., 686., 793., 874.] {
        stage.point(x, 743.);
        stage.button(true);
        assert!(selecting(&stage.desk.report()));
        stage.button(false);
        if x < 874. {
            assert!(selecting(&stage.desk.report()));
        }
    }
    stage.rest(|r| !selecting(r));
    stage.settle();
    assert!(clipboard(&stage.desk).is_none());
    assert!(!home.path().join("Pictures/Screenshots").exists());
}

#[test]
fn selecting_a_partly_covered_window_leaves_the_other_one_out() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    let [x, y, w, h] = stage.desk.report().places[0].1;
    let rear = &stage.windows[0].surface;
    stage.app.borrow_mut().commit(rear, (400, 300), 0xff0252d8);
    crate::windows::wish(&stage.desk, "org.example.Front", (x + w / 2., y + h / 2.));
    let _front = stage.app.borrow_mut().window("org.example.Front", (400, 300), 0xffff0000);
    stage.settle();
    let colour_at = ((x + w * 0.75) as u32, (y + h * 0.75) as u32, 1, 1);
    let red = [255, 0, 0, 255];
    assert!(stage.desk.capture(1).part(colour_at).bounds(red).is_some());
    begin(&desk);
    stage.key(4); // 3, Window
    stage.app.borrow_mut().commit(rear, (400, 300), 0xff00ff00);
    stage.point(x + w / 4., y + h / 4.);
    stage.click(LEFT);
    let picture = saved(stage, home.path());
    assert!(picture.bounds(red).is_none());
    assert!(picture.part(((w * 0.75) as u32, (h * 0.75) as u32, 1, 1)).bounds([2, 82, 216, 255]).is_some());
}

#[test]
fn print_keeps_a_private_window_locally_and_the_portal_never_gets_the_frozen_copy() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    stage.desk.control(&Command::Settings { toml: "apps.'org.example.Notes'.private = true".into() });
    let ink = crate::private::INK;
    stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), ink);
    stage.settle();
    let local = stage.desk.capture(1);
    let bounds = local.bounds(crate::windows::rgba(ink)).unwrap();
    stage.key(99);
    stage.rest(selecting);
    let shared = crate::sharing::picture(&stage.desk, dwerg_portal::picture::Want::All, || {}).unwrap().unwrap();
    assert_eq!(shared.bounds(crate::windows::rgba(ink)), None);
    stage.key(ENTER);
    let shot = saved(stage, home.path());
    assert_eq!(shot.bounds(crate::windows::rgba(ink)), Some(bounds));
}

#[test]
fn the_shortcut_freezes_a_swipe_before_the_fingers_move_again() {
    use dwerg_test::Swipe;
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    let screen = &stage.desk;
    screen.control(&Command::Settings { toml: "keys.screenshot-screen = [\"F9\"]".into() });
    let surface = &stage.windows[0].surface;
    stage.app.borrow_mut().commit(surface, (400, 300), 0xff0252d8);
    stage.settle();
    let area = (0, 130, 1200, 500);
    let at_rest = screen.capture(1).part(area);
    screen.swipe(Swipe::Begin { fingers: 3 });
    screen.swipe_by((0., -150.), ms(160));
    screen.advance(ms(100));
    let held = screen.capture(1).part(area);
    assert!(at_rest != held, "the swipe did not move the desktop");
    screen.control(&Command::Key { code: 67, pressed: true }); // F9
    screen.swipe(Swipe::Move { x: 0., y: 120. });
    screen.swipe(Swipe::End { cancelled: true });
    screen.control(&Command::Key { code: 67, pressed: false });
    stage.app.borrow_mut().commit(surface, (400, 300), 0xffff0000);
    let picture = saved(stage, home.path());
    assert!(picture.part(area) == held, "the screenshot followed the gesture past the press");
}

#[test]
fn the_keyboard_without_print_opens_the_same_selection_and_preserves_the_press() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    let surface = &stage.windows[0].surface;
    stage.app.borrow_mut().commit(surface, (400, 300), 0xff0252d8);
    stage.settle();
    let before = stage.desk.capture(1);
    crate::input::press(&stage.desk, &[125, 29, 5]); // Super+Ctrl+4
    stage.app.borrow_mut().commit(surface, (400, 300), 0xffff0000);
    stage.rest(selecting);
    stage.key(ENTER);
    let picture = saved(stage, home.path());
    assert_eq!(picture.bounds([2, 82, 216, 255]), before.bounds([2, 82, 216, 255]));
    assert!(picture.bounds([2, 82, 216, 255]).is_some());
}

#[test]
fn print_during_the_closing_motion_waits_until_quick_settings_is_gone() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio_with(home.path(), &["1200x800"], DARK);
    let stage = &desk.stage;
    stage.settle();
    let area = (850, 80, 320, 320);
    let plain = stage.desk.capture(1).part(area);
    desk.show();
    stage.desk.control(&Command::Toggle { name: "quick-settings".into() });
    stage.desk.frame();
    assert!(!quick(&stage.desk.report()).open);
    assert!(stage.desk.capture(1).part(area) != plain, "the popup had already vanished");
    stage.press(99);
    stage.rest(selecting);
    stage.key(ENTER);
    assert!(saved(stage, home.path()).part(area) == plain, "the fading popup leaked into Print");
}

#[test]
fn a_mirror_lit_during_readback_refuses_the_local_frozen_picture() {
    let home = tempfile::tempdir().unwrap();
    let settings = format!("{UNTURNED}\napps.'org.example.Notes'.private = true");
    let desk = studio_with(home.path(), &["1200x800", "1200x800"], &settings);
    let stage = &desk.stage;
    let screen = &stage.desk;
    screen.control(&Command::Settings { toml: settings.clone() });
    let ink = crate::private::INK;
    stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), ink);
    stage.settle();
    assert!(screen.capture(1).bounds(crate::windows::rgba(ink)).is_some());
    screen.control(&Command::HoldCopies(true));
    screen.control(&Command::Reset);
    stage.press(99);
    // The shell asks for the frozen display first, then the windows in the same batch.
    // Once a window has drawn, the display readback is already in flight.
    screen.until("the first batch is held", |r| r.frames.iter().any(|frame| frame.captured > 0));
    screen
        .control(&Command::Settings { toml: format!("{settings}\n[[display]]\nmodel = 'Headless 2'\nuse = 'mirror'") });
    screen.advance(ms(300));
    assert_eq!(screen.report().outputs.len(), 1);
    assert!(screen.capture(2).bounds(crate::windows::rgba(ink)).is_none());
    screen.control(&Command::HoldCopies(false));
    let report = screen.until("Print reports failure instead of displaying private pixels", |r| {
        selecting(r)
            || r.surfaces.iter().any(|surface| surface.role == u32::from(dwerg_test::Role::Banner) && surface.open)
    });
    assert!(!selecting(&report), "the local picture was delivered after mirroring started");
    assert!(clipboard(&stage.desk).is_none());
    assert!(!home.path().join("Pictures/Screenshots").exists());
}

#[test]
fn the_shade_beside_a_selection_stays_even_while_dragging() {
    for output in ["1200x800", "1800x1200*1.5", "2400x1600*2"] {
        let home = tempfile::tempdir().unwrap();
        let desk = studio(home.path(), output);
        let stage = &desk.stage;
        begin(&desk);
        stage.point(300.75, 300.75);
        stage.button(true);
        stage.point(600., 500.);
        let image = stage.desk.capture(1);
        let region = (image.width * 3 / 5, image.height / 2, image.width / 4, image.height / 10);
        let even = image.part(region);
        for y in [425.375, 425.625, 426.25, 426.5] {
            stage.point(600., y);
            assert!(stage.desk.capture(1).part(region) == even, "uneven shade at {output}, {y}");
        }
        stage.key(ESCAPE);
        stage.button(false);
    }
}

#[test]
fn annotating_on_the_other_display_redacts_native_pixels_before_copying() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio_with(home.path(), &["1200x800", "1800x1200*1.5"], UNTURNED);
    let stage = &desk.stage;
    begin(&desk);
    stage.key(18); // E
    stage.point(1200. + 300., 200.);
    stage.button(true);
    stage.point(1200. + 900., 600.);
    // Press G inside the half second in which an abruptly removed dialog would suppress keys.
    stage.desk.control(&Command::Button { code: LEFT, pressed: false });
    stage.desk.advance(ms(100));
    let report = stage.desk.report();
    let mut open = report.surfaces.iter().filter(|s| s.name == "screenshot" && s.open);
    assert_eq!(open.next().unwrap().output, 2);
    assert!(open.next().is_none());
    assert!(clipboard(&stage.desk).is_none());
    stage.key(34); // G
    stage.point(1200. + 540., 290.);
    stage.button(true);
    // Release on the toolbar. Returning to the image without pressing
    // must not shrink the redaction away from its center.
    stage.point(1200. + 660., 760.);
    stage.button(false);
    stage.point(1200. + 550., 310.);
    stage.settle();
    stage.key(ENTER);
    let picture = saved(stage, home.path());
    assert_eq!((picture.width, picture.height), (900, 600));
    assert_eq!(picture.at(450, 300), [0, 0, 0, 255]);
    assert_ne!(picture.at(10, 10), [0, 0, 0, 255]);
}

#[test]
fn the_screenshot_banner_reopens_the_saved_image_and_cancel_leaves_it_alone() {
    let home = tempfile::tempdir().unwrap();
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    begin(&desk);
    stage.key(ENTER);
    let first = saved(stage, home.path());
    let banner = |report: &Report| {
        report.surfaces.iter().find(|s| s.role == u32::from(dwerg_test::Role::Banner) && s.open).and_then(|s| s.rect)
    };
    stage.rest(|r| banner(r).is_some());
    let [x, y, w, h] = banner(&stage.desk.report()).unwrap();
    stage.point(x + w / 2., y + h / 2.);
    stage.click(LEFT);
    stage.rest(selecting);
    stage.key(ESCAPE);
    assert!(first == saved(stage, home.path()));
}

/// Programs that record as the real ones do, and leave what they got.
fn recorder(home: &Path) {
    program_in(
        home,
        "ffmpeg",
        r#"
[ -z "${WAYLAND_SOCKET:-}" ]
echo "$*" > "$HOME/args"
cat > "$HOME/frames"
printf video"#,
    );
    program_in(home, "pactl", r#"echo "$1""#);
}

fn is_recorded(home: &Path) -> bool {
    fs::read_dir(home.join("Videos/Screencasts"))
        .unwrap()
        .flatten()
        .any(|e| e.path().extension().is_some_and(|ext| ext == "mp4") && fs::read(e.path()).unwrap() == b"video")
}

/// The pictures that the encoder of a film made of what the recorder in this folder got.
fn films(home: &Path) -> Vec<Image> {
    let output = Program::new(dwerg_test::program("examples/film_frames"))
        .stdin(fs::File::open(home.join("frames")).unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let (mut rest, mut films) = (output.stdout.as_slice(), Vec::new());
    while let Some((head, after)) = rest.split_first_chunk::<24>() {
        let [width, height, _] = [0, 8, 16].map(|at| u64::from_be_bytes(head[at..at + 8].try_into().unwrap()) as u32);
        let (pixels, after) = after.split_at((width * height * 4) as usize);
        films.push(Image { width, height, pixels: pixels.to_vec() });
        rest = after;
    }
    films
}

/// A colour in a film is never quite the one of the display.
fn is_like(pixel: [u8; 4], colour: u32) -> bool {
    pixel.iter().zip(crate::windows::rgba(colour)).all(|(a, b)| a.abs_diff(b) <= 12)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filmed {
    Display,
    Region,
    Window,
}

#[test]
fn record_then_print_covers_private_windows_on_screen_and_alone() {
    for filmed in [Filmed::Display, Filmed::Region, Filmed::Window] {
        let window = filmed == Filmed::Window;
        let home = tempfile::tempdir().unwrap();
        recorder(home.path());
        let desk = studio(home.path(), "1200x800");
        let stage = &desk.stage;
        stage.desk.control(&Command::Settings { toml: format!("{UNTURNED}\napps.'org.example.Notes'.private = true") });
        let (ink, later) = (crate::private::INK, 0xff14_d232);
        stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), ink);
        stage.settle();
        let private = crate::windows::rgba(ink);
        let [x, y, w, h] = stage.desk.capture(1).bounds(private).unwrap();
        begin(&desk);
        if window {
            stage.key(4);
        } // 3
        stage.key(19); // R
        if window {
            stage.key(31); // S
            stage.key(50); // M
        }
        if filmed == Filmed::Region {
            stage.point(x - 51., y - 31.);
            stage.button(true);
            stage.point(x + w + 50., y + h + 30.);
            stage.button(false);
        } else if window {
            stage.point(x + w / 2., y + h / 2.);
            stage.click(LEFT);
        } else {
            stage.key(ENTER);
        }
        let frames = home.path().join("frames");
        stage
            .desk
            .until("the encoder receives a frame", |r| !selecting(r) && frames.metadata().is_ok_and(|m| m.len() > 0));
        // Every picture is covered, and not the first one alone.
        for colour in [later, ink] {
            stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), colour);
            stage.desk.frame();
        }
        stage.key(99); // Print
        stage.desk.until("the recording was published", |_| is_recorded(home.path()));
        let args = fs::read_to_string(home.path().join("args")).unwrap();
        assert_eq!(args.contains("-an "), !window);
        assert_eq!(args.contains("get-default-sink.monitor"), window);
        assert_eq!(args.contains("get-default-source"), window);
        assert_eq!(args.contains("amix=inputs=2"), window);
        // Without the time of both, FFmpeg holds the video back until the sound has come to it, which is never.
        assert_eq!(args.contains("-copyts -itsoffset -"), window);
        let films = films(home.path());
        assert!(!films.is_empty());
        for film in &films {
            let mut pixels = film.pixels.as_chunks::<4>().0.iter();
            let is_private = pixels.any(|pixel| is_like(*pixel, ink) || is_like(*pixel, later));
            assert!(!is_private, "a private window is in the picture of the {filmed:?}");
            let size = (film.width, film.height);
            let middle = match filmed {
                Filmed::Display => ((x + w / 2.) as u32, (y + h / 2.) as u32),
                Filmed::Region | Filmed::Window => (size.0 / 2, size.1 / 2),
            };
            let cover = film.at(middle.0, middle.1);
            assert!(is_like(cover, 0xff22_2226), "{cover:?} covers it in the picture of the {filmed:?}");
            match filmed {
                Filmed::Display => assert_eq!(size, (1200, 800)),
                Filmed::Region => assert_eq!(size, (w as u32 + 102, h as u32 + 62)),
                Filmed::Window => assert!(size.0 < 600 && size.1 < 500, "{size:?}"),
            }
        }
        assert!(clipboard(&stage.desk).is_none());
        assert!(!selecting(&stage.desk.report()));
    }
}

/// The display shows all of it until the end, so only the recording can be what leaves it out.
#[test]
fn what_is_hidden_while_a_recording_runs_is_in_no_later_picture() {
    let home = tempfile::tempdir().unwrap();
    recorder(home.path());
    let (open, new, cover) = (crate::private::INK, 0xff14_d232, 0xff14_28e6);
    let bus = Bus::start();
    let art = bus.folder.path().join("cover.png");
    image::RgbImage::from_pixel(64, 64, image::Rgb([0x14, 0x28, 0xe6])).save(&art).unwrap();
    let song = Track { art: format!("file://{}", art.display()).leak(), ..PLAYING };
    let _player = block_on(bus.play("kopuz", song));
    let environment = [
        format!("PATH={}:/usr/bin:/bin", home.path().display()),
        format!("HOME={}", home.path().display()),
        format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address),
    ];
    let scene = Scene {
        apps: SETTINGS,
        environment: &environment.each_ref().map(String::as_str),
        machine: &["players=still"],
        outputs: &["1200x800"],
        settings: UNTURNED,
        ..Scene::default()
    };
    let desk = Desk::open(scene, laptop());
    let (stage, screen) = (&desk.stage, &desk.stage.desk);
    let set = |more: &str| {
        let toml = format!("{UNTURNED}\napps.'org.example.Vault'.private = true\n{more}");
        screen.control(&Command::Settings { toml });
    };
    let has = |image: &Image, colour| image.pixels.as_chunks::<4>().0.iter().any(|pixel| is_like(*pixel, colour));
    set("privacy.hide-now-playing = false");
    stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), open);
    stage.settle();
    stage.rest(|_| has(&screen.capture(1), cover));
    begin(&desk);
    stage.key(19); // R
    stage.key(ENTER);
    let frames = home.path().join("frames");
    screen.until("the encoder receives a frame", |r| !selecting(r) && frames.metadata().is_ok_and(|m| m.len() > 0));
    stage.settle();
    let report = screen.report();
    let title = report.surfaces.iter().find(|s| s.role == u32::from(Role::BarItem) && s.name == "now-playing").unwrap();
    let [x, y, width, height] = title.rect.unwrap().map(|side| side as u32);
    let is_titled = |image: &Image| {
        let title = image.part((x, y, width, height));
        title.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[..3].iter().all(|part| *part > 150))
    };
    let has_song = |image: &Image| has(image, cover) || is_titled(image);
    screen.until("the film shows the window and the song", |_| {
        let film = films(home.path()).pop().unwrap();
        has(&film, open) && has(&film, cover) && is_titled(&film)
    });
    // Waits until the film is without it, and returns the number of that picture.
    let leaves = |what: &str, shows: &dyn Fn(&Image) -> bool| {
        let mut count = 0;
        stage.settle();
        screen.until(what, |_| {
            let films = films(home.path());
            count = films.len();
            !shows(films.last().unwrap())
        });
        count - 1
    };
    set("apps.'org.example.Notes'.private = true\nprivacy.hide-now-playing = false");
    let without_open = leaves("the film is without the open window", &|film| has(film, open));
    assert!(has_song(&films(home.path()).pop().unwrap()));
    let _vault = stage.app.borrow_mut().window("org.example.Vault", (300, 200), new);
    stage.settle();
    stage.rest(|_| has(&screen.capture(1), new));
    set("apps.'org.example.Notes'.private = true\nprivacy.hide-now-playing = true");
    let without_song = leaves("the film is without the song", &has_song);
    let local = screen.capture(1);
    assert!(has(&local, open) && has(&local, new) && has(&local, cover) && is_titled(&local));
    // No time of the desk passes here, so what comes now is the last picture again.
    let count = films(home.path()).len();
    let is_repeated = (0..60).any(|_| {
        std::thread::sleep(ms(300));
        films(home.path()).len() >= count + 2
    });
    assert!(is_repeated, "a picture that stays was not encoded again");
    stage.key(99); // Print
    screen.until("the recording was published", |_| is_recorded(home.path()));
    let films = films(home.path());
    assert!(films.len() > count + 2);
    for (number, film) in films.iter().enumerate() {
        let of = films.len();
        assert!(!has(film, new), "the new private window is in picture {number} of {of}");
        assert!(number < without_open || !has(film, open), "the open window is in picture {number} of {of}");
        assert!(number < without_song || !has_song(film), "the song is in picture {number} of {of}");
    }
}

/// Whether a film shows this picture, as large as it fits and with black beside it. Edges and the pointer may differ.
fn is_fitted(film: &Image, picture: &Image) -> bool {
    let (width, height) = (f64::from(film.width), f64::from(film.height));
    let (from, high) = (f64::from(picture.width), f64::from(picture.height));
    let scale = (width / from).min(height / high);
    let corner = ((width - from * scale) / 2., (height - high * scale) / 2.);
    let all: Vec<_> = (0..1_200).map(|i| (f64::from(i % 40), f64::from(i / 40))).collect();
    let same = all.iter().filter(|(x, y)| {
        let at = ((x + 0.5) * width / 40., (y + 0.5) * height / 30.);
        let (x, y) = ((at.0 - corner.0) / scale, (at.1 - corner.1) / scale);
        let is_in = (0. ..from).contains(&x) && (0. ..high).contains(&y);
        let wanted = if is_in { picture.at(x as u32, y as u32) } else { [0, 0, 0, 255] };
        film.at(at.0 as u32, at.1 as u32).iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 12)
    });
    same.count() * 20 >= all.len() * 19
}

#[test]
fn a_recording_of_a_display_goes_on_with_its_size_when_the_display_is_turned() {
    goes_on_with_its_size(Filmed::Display);
}

#[test]
fn a_recording_of_a_region_stays_at_its_place_when_the_display_has_another_scale() {
    goes_on_with_its_size(Filmed::Region);
}

#[test]
fn a_recording_of_a_window_goes_on_with_its_size_when_the_window_has_another() {
    goes_on_with_its_size(Filmed::Window);
}

fn goes_on_with_its_size(filmed: Filmed) {
    let home = tempfile::tempdir().unwrap();
    recorder(home.path());
    let desk = studio(home.path(), "1200x800");
    let stage = &desk.stage;
    let (before, after) = (0xffd2_3c14, 0xff14_d232);
    let surface = &stage.windows[0].surface;
    stage.app.borrow_mut().commit(surface, (400, 300), before);
    stage.settle();
    let [x, y, w, h] = stage.desk.capture(1).bounds(crate::windows::rgba(before)).unwrap();
    begin(&desk);
    if filmed == Filmed::Window {
        stage.key(4); // 3
    }
    stage.key(19); // R
    match filmed {
        Filmed::Display => stage.key(ENTER),
        Filmed::Region => {
            stage.point(300., 200.);
            stage.button(true);
            stage.point(700., 500.);
            stage.button(false);
        }
        Filmed::Window => {
            stage.point(x + w / 2., y + h / 2.);
            stage.click(LEFT);
        }
    }
    let frames = home.path().join("frames");
    stage.desk.until("the encoder receives a frame", |r| !selecting(r) && frames.metadata().is_ok_and(|m| m.len() > 0));
    let first = films(home.path()).remove(0);
    let size = (first.width, first.height);
    let display = match filmed {
        // It is upright then, and the film is not.
        Filmed::Display => "transform = '90'",
        // It has as many pixels as before.
        Filmed::Region => "scale = 1.5",
        Filmed::Window => "",
    };
    if filmed == Filmed::Window {
        stage.app.borrow_mut().commit(surface, (700, 300), after);
    } else {
        let toml = format!("{UNTURNED}\n[[display]]\nmodel = 'Headless 1'\n{display}");
        stage.desk.control(&Command::Settings { toml });
    }
    stage.settle();
    stage.desk.until("the film shows what is there now", |_| {
        assert!(!is_recorded(home.path()), "the recording of the {filmed:?} ended by itself");
        let (film, now) = (films(home.path()).pop().unwrap(), stage.desk.capture(1));
        match filmed {
            Filmed::Display => (now.width, now.height) == (800, 1200) && is_fitted(&film, &now),
            Filmed::Region => {
                // Where it was in pixels is another picture, or this said nothing.
                assert!(!is_fitted(&film, &now.part((300, 200, 400, 300))));
                is_fitted(&film, &now.part((450, 300, 600, 450)))
            }
            Filmed::Window => {
                let middle = film.at(size.0 / 2, size.1 / 2);
                let edges = [film.at(size.0 / 2, 2), film.at(size.0 / 2, size.1 - 3)];
                is_like(middle, after) && edges.iter().all(|edge| is_like(*edge, 0xff00_0000))
            }
        }
    });
    stage.key(99); // Print
    stage.desk.until("the recording was published", |_| is_recorded(home.path()));
    assert!(films(home.path()).iter().all(|film| (film.width, film.height) == size), "{filmed:?}");
}

/// The shell does not ask for the picture of the press that ends a recording, which is there for 3 s.
#[test]
fn the_press_after_the_one_that_ended_a_recording_opens_the_tool() {
    let home = tempfile::tempdir().unwrap();
    recorder(home.path());
    let desk = studio(home.path(), "1200x800");
    let screen = &desk.stage.desk;
    begin(&desk);
    desk.stage.key(19); // R
    desk.stage.key(ENTER);
    let frames = home.path().join("frames");
    screen.until("the encoder receives a frame", |r| !selecting(r) && frames.metadata().is_ok_and(|m| m.len() > 0));
    let stopped = screen.report().now;
    desk.stage.press(99); // Print
    // The encoder ends in its own time, so less of the desk's passes meanwhile than `until` lets pass.
    let ended = (0..120).any(|_| {
        screen.frame();
        std::thread::sleep(ms(50));
        is_recorded(home.path())
    });
    assert!(ended && !selecting(&screen.report()));
    screen.frame();
    assert!(screen.report().now - stopped < 2_500_000_000, "the picture of the press before is gone by itself");
    desk.stage.press(99);
    screen.until("the tool opens", selecting);
    desk.stage.key(ENTER);
    saved(&desk.stage, home.path());
}

#[test]
fn the_recording_key_opens_the_tool_ready_to_record_and_ends_the_recording() {
    let home = tempfile::tempdir().unwrap();
    recorder(home.path());
    let desk = studio(home.path(), "1200x800");
    let screen = &desk.stage.desk;
    let record = || crate::input::press(screen, &[29, 56, 42, 19]); // Ctrl+Alt+Shift+R
    record();
    screen.until("the tool opens", selecting);
    desk.stage.key(ENTER);
    let frames = home.path().join("frames");
    screen.until("the encoder receives a frame", |r| !selecting(r) && frames.metadata().is_ok_and(|m| m.len() > 0));
    record();
    screen.until("the recording is written", |r| !selecting(r) && is_recorded(home.path()));
    desk.stage.press(99); // Print
    screen.until("the tool opens again", selecting);
    desk.stage.key(ENTER);
    saved(&desk.stage, home.path());
}

/// What the shell is told of a press of Print.
fn printed(desk: &dwerg_test::Desk, shell: &mut App, model: &DwergDesktopV1) -> Option<u32> {
    shell.forget();
    crate::input::press(desk, &[99]);
    shell.sync();
    let event = shell.last(model, "Frozen")?;
    event.split_once("serial: ")?.1.trim_end_matches([' ', '}']).parse().ok()
}

#[test]
fn a_picture_taken_while_the_tool_fades_does_not_have_it() {
    let desk = dwerg_test::Desk::start(&["320x240@60"]);
    let mut shell = crate::windows::shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    // The pointer is in the middle, and not in the picture.
    let corner = (0, 160, 100, 80);
    desk.advance(ms(1_000));
    let plain = desk.capture(1).part(corner);
    let tool = shell.part(Role::Dialog, "screenshot", None, (320, 240));
    shell.fill(&tool, (320, 240), crate::windows::RED);
    tool.role.open();
    tool.surface.commit();
    shell.sync();
    desk.advance(ms(1_000));
    let open = desk.capture(1).part(corner);
    tool.role.close();
    shell.sync();
    desk.frame();
    let fades = || {
        let now = desk.capture(1).part(corner);
        now != plain && now != open
    };
    assert!(fades(), "the tool is gone before the press");
    let serial = printed(&desk, &mut shell, &model).unwrap();
    assert!(fades(), "the tool is gone at the press");
    let source = model.capture_frozen(serial, &shell.handle, ());
    let mut stream = Stream::new(shell, &source, Options::empty());
    stream.ask(None);
    assert!(stream.comes(&desk));
    assert!(opaque(stream.image()).part(corner) == opaque(plain.clone()), "the fading tool is in the picture");
    desk.advance(ms(1_000));
    assert!(desk.capture(1).part(corner) == plain, "the desktop was not at rest before");
}

/// The shell has the source of the first press and did not copy from it yet.
#[test]
fn a_press_does_not_replace_a_picture_that_the_shell_has_asked_for() {
    let desk = dwerg_test::Desk::start(&["320x240@60"]);
    let mut shell = crate::windows::shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let first = printed(&desk, &mut shell, &model).unwrap();
    let second = printed(&desk, &mut shell, &model).expect("nobody asked for the first");
    assert_ne!(first, second);
    let source = model.capture_frozen(second, &shell.handle, ());
    shell.sync();
    assert_eq!(printed(&desk, &mut shell, &model), None);
    let copies: ExtImageCopyCaptureManagerV1 = shell.bind();
    let session = copies.create_session(&source, Options::empty(), &shell.handle, ());
    shell.sync();
    assert_eq!(printed(&desk, &mut shell, &model), None);
    let buffer = shell.buffer((320, 240), |_, _| 0);
    let frame = session.create_frame(&shell.handle, ());
    frame.attach_buffer(&buffer);
    frame.capture();
    desk.until("the copy is there", |_| {
        shell.sync();
        assert!(shell.last(&frame, "Failed").is_none());
        shell.last(&frame, "Ready").is_some()
    });
}

/// Recordings of a desktop whose clock goes on.
mod rate {
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    use dwerg_comp::ClockKind;
    use dwerg_test::{DeskOptions, ScriptedClient, Window, probe, program};
    use wayland_client::protocol::wl_buffer::WlBuffer;

    use super::*;

    struct Real {
        desk: dwerg_test::Desk,
        shell: u32,
        home: tempfile::TempDir,
        app: ScriptedClient,
        window: Window,
    }

    const SIDES: (i32, i32) = (1200, 800);

    fn start(output: &str, sides: (i32, i32), environment: &[String]) -> Real {
        let home = tempfile::tempdir().unwrap();
        let mut shell = vec!["env".into(), format!("PATH={}:/usr/bin:/bin", home.path().display()).into()];
        for name in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
            shell.push(format!("{name}={}", home.path().display()).into());
        }
        shell.push("RUST_LOG=warn,dwerg_film=info".into());
        shell.extend(environment.iter().map(Into::into));
        shell.push(program("dwerg-shell").into());
        let desk = dwerg_test::Desk::with(DeskOptions { outputs: vec![output.into()], clock: ClockKind::Real, shell });
        let shell = desk.until("the shell is there", crate::costs::drawn).shell.unwrap();
        let mut app = desk.connect();
        let window = app.window("org.example.Notes", sides, 0xff00_0000);
        app.sync();
        std::thread::sleep(Duration::from_secs(3));
        Real { desk, shell, home, app, window }
    }

    impl Real {
        fn record(&self, filmed: Filmed, sound: bool) {
            crate::input::press(&self.desk, &[29, 56, 42, 19]); // Ctrl+Alt+Shift+R
            self.desk.until("the tool opens", selecting);
            std::thread::sleep(Duration::from_millis(500));
            if filmed == Filmed::Window {
                crate::input::press(&self.desk, &[4]); // 3
            }
            if sound {
                crate::input::press(&self.desk, &[31]); // S
            }
            if filmed == Filmed::Region {
                self.desk.control(&Command::Pointer { x: 600., y: 300. });
                self.desk.control(&Command::Button { code: LEFT, pressed: true });
                for step in 0..=10 {
                    self.desk.control(&Command::Pointer {
                        x: 600. + 128. * f64::from(step),
                        y: 300. + 72. * f64::from(step),
                    });
                    std::thread::sleep(Duration::from_millis(20));
                }
                self.desk.control(&Command::Button { code: LEFT, pressed: false });
            } else {
                crate::input::press(&self.desk, &[ENTER]);
            }
            self.desk.until("the tool is gone", |report| !selecting(report));
            std::thread::sleep(Duration::from_secs(2));
        }

        fn end(&self) -> PathBuf {
            crate::input::press(&self.desk, &[29, 56, 42, 19]);
            let mut file = None;
            self.desk.until("the recording is written", |_| {
                let all = fs::read_dir(self.home.path().join("Videos/Screencasts")).into_iter().flatten().flatten();
                file = all.map(|entry| entry.path()).find(|path| path.extension().is_some_and(|ext| ext == "mp4"));
                file.is_some()
            });
            file.unwrap()
        }

        fn show(&mut self, buffer: &WlBuffer) {
            self.window.surface.attach(Some(buffer), 0, 0);
            self.window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            self.window.surface.commit();
            self.app.sync();
        }

        /// 60 of them in a second.
        fn play<'a>(&mut self, buffers: impl Iterator<Item = &'a WlBuffer>) {
            let mut next = Instant::now();
            for buffer in buffers {
                self.show(buffer);
                next += Duration::from_secs(1) / 60;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        }

        /// How many the display showed since the reports began anew, and how many of them were filmed.
        fn pictures(&self) -> (usize, usize) {
            let frames = self.desk.report().frames;
            (
                frames.iter().filter(|frame| frame.changed).count(),
                frames.iter().filter(|frame| frame.captured > 0).count(),
            )
        }
    }

    /// A session for each picture and a copy through a pipe got a fifth of them here. How many it is depends on what
    /// else the processors do: two fifths are there with four of this test at once on four of them.
    #[test]
    fn a_recording_keeps_up_with_a_display_of_60_hz() {
        let mut real = start("1280x720", (600, 400), &[]);
        recorder(real.home.path());
        // Steps that are still apart once they are encoded.
        let shade = |step: u32| 0xff00_0000 | ((30 + step * 4) * 0x01_0101);
        let steps: Vec<_> = (0..55).map(|step| real.app.buffer((600, 400), shade(step))).collect();
        real.record(Filmed::Display, false);
        real.desk.control(&Command::Reset);
        real.play(steps.iter());
        let mut place = None;
        real.desk.until("the last step is shown", |_| {
            place = real.desk.capture(1).bounds(crate::windows::rgba(shade(54)));
            place.is_some()
        });
        let [x, y, w, h] = place.unwrap();
        let (shown, filmed) = real.pictures();
        real.end();
        assert!(filmed * 5 >= shown * 2, "{filmed} of {shown} pictures were filmed");
        let middle = ((x + w / 2.) as u32, (y + h / 2.) as u32);
        let films = films(real.home.path());
        let shades = films.iter().map(|film| u32::from(film.at(middle.0, middle.1)[1]));
        let mut steps: Vec<_> = shades.filter(|shade| *shade >= 28).map(|shade| (shade - 28) / 4).collect();
        steps.dedup();
        assert!(steps.is_sorted(), "{steps:?}");
        // What was filmed is in the film, however long that took.
        assert!(steps.len() * 10 >= filmed * 9, "{} of {filmed} are in the film: {steps:?}", steps.len());
    }

    /// Seconds of a processor that a process has used, all of its threads together.
    fn used(pid: u32) -> f64 {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let Some((_, rest)) = stat.rsplit_once(") ") else { return 0. };
        rest.split(' ').skip(11).take(2).map(|ticks| ticks.parse::<f64>().unwrap() / 100.).sum()
    }

    fn ffprobe(file: &Path, what: &[&str]) -> String {
        let output = Program::new("ffprobe").args(["-v", "error"]).args(what).arg(file).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    #[ignore = "measures, and needs FFmpeg, which the container does not have"]
    fn what_a_recording_costs() {
        // The container draws without a GPU, and only the small window moves at 60 Hz there.
        let all =
            [SIDES, (480, 320)].map(|sides| [Filmed::Display, Filmed::Region, Filmed::Window].map(|f| (f, sides)));
        for (filmed, sides) in all.into_iter().flatten() {
            let mut real = start("2560x1440", sides, &[]);
            // Lines of something like text, which scroll.
            let line = |x: i32, y: i32, step: i32| {
                let (row, letter) = ((y + step * 6) / 20, x / 9);
                let is_ink = (y + step * 6) % 20 < 12 && (row * 31 + letter * 17) % 5 != 0 && x % 9 < 6;
                if is_ink { 0xff20_2428 } else { 0xfff4_f4f0 }
            };
            let steps: Vec<_> = (0..40).map(|step| real.app.pixels(sides, |x, y| line(x, y, step))).collect();
            real.record(filmed, false);
            let children: Vec<_> = probe::children(real.shell);
            let (comp, shell) = (real.desk.pid(), real.shell);
            let used = || [used(comp), used(shell), children.iter().map(|pid| used(*pid)).sum()];
            let (before, begun) = (used(), Instant::now());
            real.desk.control(&Command::Reset);
            let number = 600;
            real.play(steps.iter().cycle().take(number));
            let seconds = begun.elapsed().as_secs_f64();
            let after = used();
            let (drawn, captured) = real.pictures();
            let file = real.end();
            let [comp, shell, ffmpeg] = [0, 1, 2].map(|i| (after[i] - before[i]) / seconds * 100.);
            println!(
                "COST {filmed:?} with a window of {sides:?}: {:.1} pictures filmed of {:.1} shown and {:.1} committed in a second, of a core: \
                 compositor {comp:.0}%, shell {shell:.0}%, ffmpeg {ffmpeg:.0}%",
                captured as f64 / seconds,
                drawn as f64 / seconds,
                number as f64 / seconds,
            );
            let about =
                "stream=codec_name,profile,width,height,pix_fmt,color_space,nb_read_packets,duration:format=size";
            println!("FILE {filmed:?}: {}", ffprobe(&file, &["-count_packets", "-show_entries", about]));
        }
    }

    /// The window turns white and a tone begins at the same moment, and so they do in the file.
    #[test]
    #[ignore = "needs FFmpeg and PulseAudio, which the container does not have"]
    fn sound_is_in_step() {
        let sound = tempfile::tempdir().unwrap();
        let socket = sound.path().join("native");
        let server = format!("PULSE_SERVER=unix:{}", socket.display());
        let mut pulse = Program::new("pulseaudio")
            .args(["-n", "--daemonize=no", "--exit-idle-time=-1", "--use-pid-file=no"])
            .args(["-L", "module-null-sink sink_name=out"])
            .args(["-L", &format!("module-native-protocol-unix auth-anonymous=1 socket={}", socket.display())])
            .env("XDG_RUNTIME_DIR", sound.path())
            .env("HOME", sound.path())
            .spawn()
            .unwrap();
        let tone = sound.path().join("tone.raw");
        let wave = |i: u32| ((f64::from(i) * 0.1).sin() * 20_000.) as i16;
        fs::write(&tone, (0..48_000).flat_map(|i| [wave(i); 2]).flat_map(i16::to_le_bytes).collect::<Vec<_>>())
            .unwrap();
        let mut real = start("2560x1440", SIDES, std::slice::from_ref(&server));
        let (black, white) = (real.app.buffer(SIDES, 0xff00_0000), real.app.buffer(SIDES, 0xffff_ffff));
        // The first one starts the sink, which takes its time.
        let play = || {
            let mut play = Program::new("pacat");
            play.args(["--raw", "--format=s16le", "--rate=48000", "--channels=2", "--latency-msec=10"]);
            play.arg(&tone).env("PULSE_SERVER", server.split_once('=').unwrap().1).spawn().unwrap()
        };
        play().wait().unwrap();
        real.show(&black);
        real.record(Filmed::Window, true);
        let mut tone = play();
        real.show(&white);
        tone.wait().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let file = real.end();
        pulse.kill().unwrap();
        pulse.wait().unwrap();
        let about = ["-show_entries", "stream=codec_name,start_time,duration"];
        println!("FILE {}", ffprobe(&file, &about));
        let filter = |arguments: &[&str]| {
            let mut ffmpeg = Program::new("ffmpeg");
            ffmpeg.args(["-nostdin", "-hide_banner", "-i"]).arg(&file).args(arguments);
            let output = ffmpeg.args(["-f", "null", "-"]).output().unwrap();
            String::from_utf8_lossy(&output.stderr).into_owned()
        };
        let after = |text: &str, name: &str| -> f64 {
            let (_, rest) = text.split_once(name).unwrap_or_else(|| panic!("no {name} in {text}"));
            rest.split_whitespace().next().unwrap().parse().unwrap()
        };
        let seen = after(&filter(&["-an", "-vf", "blackdetect=d=0.3:pic_th=0.6"]), "black_end:");
        let heard = after(&filter(&["-vn", "-af", "silencedetect=noise=-30dB:d=0.3"]), "silence_end: ");
        println!("SOUND seen at {seen:.3} s and heard at {heard:.3} s");
        assert!((seen - heard).abs() < 0.12, "seen at {seen} s and heard at {heard} s");
    }
}
