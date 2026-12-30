//! The shell receives real machine events on the stage, with no Bluetooth adapter.
use crate::stage::{ENTER, ESCAPE, LEFT, Scene, Stage};
use dwerg_comp::control::Command;
use dwerg_test::{Report, Role, golden, program};
use std::{
    fs,
    time::{Duration, Instant},
};
use wayland_client::protocol::wl_keyboard;

fn moment(report: &Report) -> Option<[f64; 4]> {
    report.surfaces.iter().find(|s| s.role == u32::from(Role::Osd) && s.name == "headphones" && s.open)?.rect
}

fn scene(scheme: &str, state: &str, log: &std::path::Path) -> Stage {
    with_settings(scheme, state, log, Scene { settings: "", ..Scene::default() })
}

fn with_settings(scheme: &str, state: &str, log: &std::path::Path, scene: Scene<'_>) -> Stage {
    let settings = format!(
        "appearance.style = '{scheme}'\nmotion.reduced = {}\nheadphones.auto-connect = {}\nnotifications.do-not-disturb = {}\n{}",
        state != "motion",
        state != "offer",
        state == "low" || state == "quiet",
        scene.settings
    );
    let source = format!("STAGE_HEADPHONES={}", log.display());
    let event = format!("STAGE_MOMENT={state}");
    let mut environment = vec![source.as_str(), event.as_str()];
    environment.extend_from_slice(scene.environment);
    let stage = Scene { settings: &settings, environment: &environment, ..scene }.open();
    assert!(moment(&stage.desk.report()).is_none());
    fs::write(log.with_extension("show"), state).unwrap();
    stage
}

#[test]
fn every_moment_in_both_schemes() {
    for scheme in ["light", "dark"] {
        for state in ["connected", "closed", "single", "low", "offer", "busy", "connecting", "failed"] {
            let folder = tempfile::tempdir().unwrap();
            let log = folder.path().join("request");
            let stage = scene(scheme, state, &log);
            stage.rest(|r| moment(r).is_some());
            let bounds = moment(&stage.desk.report()).unwrap();
            let [x, y, w, h] = bounds;
            assert_eq!((w, h), (248., 63.));
            assert!((x + w / 2. - 960.).abs() <= 1.);
            assert_eq!(log.exists(), matches!(state, "connecting" | "failed"));
            let crop = (x as u32 - 16, y as u32 - 16, w as u32 + 32, h as u32 + 32);
            let image = stage.desk.capture(1).part(crop);
            golden!("headphones", &format!("{state}-{scheme}"), image);
        }
    }
}

#[test]
fn a_late_battery_appears_without_moving_the_chip() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "late", &log);
    stage.rest(|r| moment(r).is_some());
    let bounds = moment(&stage.desk.report()).unwrap();
    let [x, y, w, h] = bounds;
    let crop = (x as u32, y as u32, w as u32, h as u32);
    let before = stage.desk.capture(1).part(crop);
    fs::write(log.with_extension("battery"), "").unwrap();
    stage.rest(|r| moment(r) == Some(bounds));
    assert!(before != stage.desk.capture(1).part(crop));
}

#[test]
fn the_opening_spring_settles_at_the_bottom_centre() {
    let folder = tempfile::tempdir().unwrap();
    let stage = scene("dark", "motion", &folder.path().join("request"));
    stage.desk.until("moment opens", |r| moment(r).is_some());
    let [x, y, w, h] = moment(&stage.desk.report()).unwrap();
    let crop = (x as u32, y as u32, w as u32, h as u32);
    stage.desk.advance(Duration::from_millis(32));
    let early = stage.desk.capture(1).part(crop);
    stage.desk.advance(Duration::from_millis(500));
    stage.rest(|r| moment(r).is_some());
    let settled = stage.desk.capture(1).part(crop);
    assert!(early != settled);
    stage.desk.advance(Duration::from_millis(100));
    assert!(settled == stage.desk.capture(1).part(crop));
    let [left, _, width, height] = moment(&stage.desk.report()).unwrap();
    assert_eq!((width, height), (248., 63.));
    assert!((left + width / 2. - 960.).abs() <= 1.);
}

#[test]
fn the_chip_stays_put_through_connect_and_opens_the_panel() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "offer", &log);
    stage.rest(|r| moment(r).is_some());
    let bounds = moment(&stage.desk.report()).unwrap();
    let [x, y, w, h] = bounds;
    let crop = (x as u32, y as u32, w as u32, h as u32);
    let image = stage.desk.capture(1).part(crop);
    stage.point(x + w - 50., y + h / 2.);
    stage.click(LEFT);
    assert_eq!(fs::read_to_string(&log).unwrap(), "connect");
    stage.key(30);
    assert!(stage.app.borrow().heard.keyboard.iter().any(|e| matches!(e, wl_keyboard::Event::Key { key: 30, .. })));
    assert_eq!(moment(&stage.desk.report()), Some(bounds));
    let connecting = stage.desk.capture(1).part(crop);
    assert!(connecting != image);
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.rest(|r| moment(r) == Some(bounds));
    assert!(connecting != stage.desk.capture(1).part(crop));
    stage.point(x + 32., y + 32.);
    stage.click(LEFT);
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "quick-settings" && s.open));
    assert!(moment(&stage.desk.report()).is_none());
}

#[test]
fn quiet_does_not_block_the_connection() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "quiet", &log);
    stage.rest(|_| log.exists());
    assert!(moment(&stage.desk.report()).is_none());
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    assert!(moment(&stage.desk.report()).is_none());
}

#[test]
fn hovering_holds_the_moment_without_taking_the_keyboard() {
    let folder = tempfile::tempdir().unwrap();
    let stage = scene("dark", "connected", &folder.path().join("request"));
    stage.rest(|r| moment(r).is_some());
    let [x, y, ..] = moment(&stage.desk.report()).unwrap();
    stage.point(x + 50., y + 40.);
    stage.key(30);
    assert!(stage.app.borrow().heard.keyboard.iter().any(|e| matches!(e, wl_keyboard::Event::Key { key: 30, .. })));
    std::thread::sleep(Duration::from_secs(3));
    assert!(moment(&stage.desk.report()).is_some());
    let left = Instant::now();
    stage.point(320., 300.);
    stage.desk.until("one second after leaving", |r| moment(r).is_none());
    assert!(left.elapsed() >= Duration::from_millis(950));
}

#[test]
fn lock_removes_the_moment_even_during_connection() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "connecting", &log);
    stage.rest(|r| moment(r).is_some());
    let lock = [program("dwerg-lock"), folder.path().into()].map(|path| path.display().to_string());
    stage.desk.control(&Command::LockProgram(lock.into()));
    stage.desk.control(&Command::Lock(true));
    stage.desk.until("lock hides the moment", |r| r.locked.0 && moment(r).is_none());
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    assert!(moment(&stage.desk.report()).is_none());
}

#[test]
fn opening_the_panel_while_connecting_consumes_the_connected_event() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "connecting", &log);
    stage.rest(|r| moment(r).is_some());
    let [x, y, ..] = moment(&stage.desk.report()).unwrap();
    stage.point(x + 32., y + 32.);
    stage.click(LEFT);
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "quick-settings" && s.open));
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    assert!(moment(&stage.desk.report()).is_none());
}

const LONG: &str = "STAGE_NAME=Studio AirPods Pro (2nd generation)";
const SHORT: &str = "STAGE_NAME=AirPods Pro";

fn take(state: &str, name: &str, settings: &str, language: &str, full: bool) -> ((f64, f64), dwerg_test::Image) {
    let folder = tempfile::tempdir().unwrap();
    let mut environment = vec![name];
    if full {
        environment.push("STAGE_FULL=1");
    }
    let scene = Scene { settings, environment: &environment, language, ..Scene::default() };
    let stage = with_settings("dark", state, &folder.path().join("request"), scene);
    stage.rest(|r| moment(r).is_some());
    let [x, y, w, h] = moment(&stage.desk.report()).unwrap();
    ((w, h), stage.desk.capture(1).part((x as u32, y as u32, w as u32, h as u32)))
}

#[test]
fn a_long_name_moves_neither_the_picture_nor_the_controls() {
    for state in ["connected", "offer", "failed", "connecting"] {
        let (size, long) = take(state, LONG, "", "en_US.UTF-8", false);
        assert_eq!(size, (248., 63.));
        golden!("headphones", &format!("long-{state}"), long.clone());
        let (_, short) = take(state, SHORT, "", "en_US.UTF-8", false);
        // The picture, the second line and the button stay where they are with a short name.
        let button = if matches!(state, "offer" | "failed") { (157, 0, 91, 63) } else { (236, 0, 12, 63) };
        for part in [(0, 0, 60, 63), (0, 35, 248, 28), button] {
            assert!(long.part(part) == short.part(part), "{state} {part:?}");
        }
    }
}

#[test]
fn full_charge() {
    for state in ["connected", "offer", "connecting"] {
        let (_, image) = take(state, LONG, "", "en_US.UTF-8", true);
        golden!("headphones", &format!("full-{state}"), image);
    }
}

#[test]
fn large_text_and_rtl() {
    for state in ["connected", "offer", "failed", "connecting"] {
        let (_, large) = take(state, LONG, "fonts.scale = 1.5", "en_US.UTF-8", true);
        golden!("headphones", &format!("large-{state}"), large);
        let (_, rtl) = take(state, LONG, "", "ar_EG.UTF-8", true);
        golden!("headphones", &format!("rtl-{state}"), rtl);
    }
}

#[test]
fn wide_font() {
    for state in ["failed", "connecting", "offer"] {
        let (_, image) = take(state, SHORT, "fonts.interface = 'Adwaita Mono 11'", "en_US.UTF-8", true);
        golden!("headphones", &format!("mono-{state}"), image);
    }
}

#[test]
fn touch_connects_and_the_chip_still_closes() {
    use dwerg_comp::control::Touch;
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "offer", &log);
    stage.rest(|r| moment(r).is_some());
    let [x, y, w, h] = moment(&stage.desk.report()).unwrap();
    // Near the lower edge of the button, which a finger hits as well as its middle.
    stage.desk.touch(Touch::Down { finger: 1, x: x + w - 50., y: y + h / 2. + 15. });
    stage.desk.touch(Touch::Up { finger: 1 });
    stage.rest(|_| log.exists());
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    stage.desk.until("the chip closes by itself after a touch", |r| moment(r).is_none());
}

#[test]
fn an_automatic_connection_closes_without_the_pointer() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "connecting", &log);
    stage.rest(|r| moment(r).is_some());
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    stage.desk.until("the chip closes by itself", |r| moment(r).is_none());
}

#[test]
fn a_click_and_leaving_closes() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "offer", &log);
    stage.rest(|r| moment(r).is_some());
    let [x, y, w, h] = moment(&stage.desk.report()).unwrap();
    stage.point(x + w - 50., y + h / 2.);
    stage.click(LEFT);
    stage.rest(|_| log.exists());
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    stage.point(320., 300.);
    stage.desk.until("the chip closes after the pointer leaves", |r| moment(r).is_none());
}

#[test]
fn a_plain_connection_closes_without_the_pointer() {
    let folder = tempfile::tempdir().unwrap();
    let stage = scene("dark", "connected", &folder.path().join("request"));
    let opened = Instant::now();
    stage.rest(|r| moment(r).is_some());
    stage.desk.until("the chip closes by itself after a plain connection", |r| moment(r).is_none());
    assert!(opened.elapsed() >= Duration::from_millis(2950));
}

#[test]
fn the_notification_shortcut_focuses_connect_and_returns_the_keyboard() {
    for key in [ESCAPE, ENTER, 57] {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("request");
        let stage = scene("dark", "offer", &log);
        stage.rest(|r| moment(r).is_some());
        let [x, y, w, h] = moment(&stage.desk.report()).unwrap();
        let crop = (x as u32, y as u32, w as u32, h as u32);
        let before = stage.desk.capture(1).part(crop);
        stage.desk.control(&Command::Key { code: 125, pressed: true });
        stage.press(49);
        stage.desk.control(&Command::Key { code: 125, pressed: false });
        stage.rest(|r| moment(r).is_some());
        let focused = stage.desk.capture(1).part(crop);
        assert!(before != focused);
        if key == ENTER {
            golden!("headphones", "focus", focused);
        }
        stage.key(key);
        if key == ESCAPE {
            stage.rest(|r| moment(r).is_none());
            assert!(!log.exists());
        } else {
            stage.rest(|_| log.exists());
            assert_eq!(fs::read_to_string(&log).unwrap(), "connect");
        }
        stage.key(30);
        assert!(stage.app.borrow().heard.keyboard.iter().any(|e| matches!(e, wl_keyboard::Event::Key { key: 30, .. })));
    }
}
