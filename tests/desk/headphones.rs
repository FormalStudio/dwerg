//! The shell receives real machine events on the stage, with no Bluetooth adapter.
use crate::stage::{LEFT, Scene, Stage};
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
    let settings = format!(
        "appearance.style = '{scheme}'\nmotion.reduced = {}\nheadphones.auto-connect = {}\nnotifications.do-not-disturb = {}",
        state != "motion",
        state != "offer",
        state == "low" || state == "quiet"
    );
    let source = format!("STAGE_HEADPHONES={}", log.display());
    let event = format!("STAGE_MOMENT={state}");
    let stage = Scene { settings: &settings, environment: &[&source, &event], ..Scene::default() }.open();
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
            assert_eq!(h, 118.);
            assert!((x + w / 2. - 960.).abs() <= 1.);
            assert_eq!(log.exists(), matches!(state, "connecting" | "failed"));
            let crop = (x as u32 - 16, y as u32 - 16, w as u32 + 32, h as u32 + 32);
            let image = stage.desk.capture(1).part(crop);
            golden!("headphones", &format!("{state}-{scheme}"), image);
        }
    }
}

#[test]
fn a_late_battery_widens_a_text_only_moment_and_keeps_it_centred() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "late", &log);
    stage.rest(|r| moment(r).is_some());
    let [_, y, text, h] = moment(&stage.desk.report()).unwrap();
    fs::write(log.with_extension("battery"), "").unwrap();
    stage.rest(|r| moment(r).is_some_and(|rect| rect[2] > text));
    let [x, top, width, height] = moment(&stage.desk.report()).unwrap();
    assert_eq!((top, height), (y, h));
    assert!((width - text - 86.).abs() <= 1.);
    assert!((x + width / 2. - 960.).abs() <= 1.);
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
    assert_eq!(height, 118.);
    assert!((left + width / 2. - 960.).abs() <= 1.);
}

#[test]
fn the_case_stays_put_through_connect_and_opens_the_panel() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("request");
    let stage = scene("dark", "offer", &log);
    stage.rest(|r| moment(r).is_some());
    let bounds = moment(&stage.desk.report()).unwrap();
    let [x, y, w, h] = bounds;
    let crop = (x as u32, y as u32, w as u32, h as u32);
    let image = stage.desk.capture(1).part(crop);
    stage.point(x + w - 60., y + 73.);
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
    stage.point(x + 54., y + 50.);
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
    stage.point(x + 54., y + 50.);
    stage.click(LEFT);
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "quick-settings" && s.open));
    fs::write(log.with_extension("finish"), "").unwrap();
    stage.settle();
    assert!(moment(&stage.desk.report()).is_none());
}
