//! The two shortcuts in the first row. Keep the saved picture and the clipboard in this desk alone.

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Role;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
    ExtImageCopyCaptureManagerV1, Options,
};

use super::*;
use crate::{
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

#[test]
fn record_then_print_covers_private_windows_on_screen_and_alone() {
    for window in [false, true] {
        let home = tempfile::tempdir().unwrap();
        recorder(home.path());
        let desk = studio(home.path(), "1200x800");
        let stage = &desk.stage;
        stage.desk.control(&Command::Settings { toml: "apps.'org.example.Notes'.private = true".into() });
        let ink = crate::private::INK;
        stage.app.borrow_mut().commit(&stage.windows[0].surface, (400, 300), ink);
        stage.settle();
        let private = crate::windows::rgba(ink);
        assert!(stage.desk.capture(1).bounds(private).is_some());
        begin(&desk);
        if window {
            stage.key(4);
        } // 3
        stage.key(19); // R
        if window {
            stage.key(31); // S
            stage.key(50); // M
        }
        stage.key(ENTER);
        let frames = home.path().join("frames");
        stage
            .desk
            .until("the encoder receives a frame", |r| !selecting(r) && frames.metadata().is_ok_and(|m| m.len() > 0));
        stage.key(99); // Print
        stage.desk.until("the recording was published", |_| is_recorded(home.path()));
        let args = fs::read_to_string(home.path().join("args")).unwrap();
        assert_eq!(args.contains("-an "), !window);
        assert_eq!(args.contains("get-default-sink.monitor"), window);
        assert_eq!(args.contains("get-default-source"), window);
        assert_eq!(args.contains("amix=inputs=2"), window);
        let pixels = fs::read(frames).unwrap();
        assert!(!pixels.as_chunks::<4>().0.contains(&private));
        if !window {
            assert!(pixels.len() >= 1200 * 800 * 4);
        }
        assert!(clipboard(&stage.desk).is_none());
        assert!(!selecting(&stage.desk.report()));
    }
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
