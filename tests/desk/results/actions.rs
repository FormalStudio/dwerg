//! Search uses the same machine and confirmation dialog as Quick Settings.

use dwerg_test::Report;

use super::*;
use crate::quick::{Desk, laptop};

fn machine() -> Desk {
    let machine = laptop();
    machine.ends(["yes"; 3], &[]);
    Desk::open(Scene { machine: &["ends=still"], ..Scene::default() }, machine)
}

fn choose(stage: &Stage, text: &str) {
    stage.overview(1);
    query(stage, text);
    stage.press(ENTER);
}

#[test]
fn an_app_keeps_the_first_place_for_a_prefix_of_an_action() {
    let machine = laptop();
    machine.ends(["yes"; 3], &[]);
    let desk = Desk::open(Scene { apps: &[("RestartStudio", "utilities-terminal")], ..Scene::default() }, machine);
    choose(&desk.stage, "res");
    desk.stage.starts("RestartStudio");
    assert!(!asking(&desk.stage.desk.report()));
}

#[test]
fn sleep_asks_the_machine_to_suspend() {
    let desk = machine();
    choose(&desk.stage, "sleep");
    assert_eq!(desk.machine.next(), "suspend");
    assert!(!desk.stage.desk.report().holding_session);
}

fn asking(report: &Report) -> bool {
    report.surfaces.iter().any(|surface| surface.name == "end-session" && surface.open)
}

fn ask(stage: &Stage, text: &str) {
    choose(stage, text);
    stage.desk.until("the session question is open", asking);
    stage.settle();
    // Give the dialog the half second in which it refuses a confirmation.
    std::thread::sleep(Duration::from_millis(510));
    assert!(!stage.desk.report().holding_session);
}

fn cancel(stage: &Stage, key: u32) {
    stage.press(key);
    stage.desk.until("the question was cancelled", |report| !asking(report));
    stage.desk.advance(Duration::from_millis(700));
    let report = stage.desk.report();
    assert!(!report.holding_session);
    assert!(!report.actions.iter().any(|a| a.starts_with("end ")));
    stage.settle();
}

fn confirm(text: &str, action: &str) {
    let desk = machine();
    let stage = &desk.stage;
    // Enter again without moving focus must select Cancel.
    ask(stage, text);
    cancel(stage, ENTER);
    ask(stage, text);
    stage.key(RIGHT);
    stage.press(ENTER);
    let report = stage.desk.until("the session is ending", |report| report.holding_session);
    let ends: Vec<_> = report.actions.into_iter().filter(|a| a.starts_with("end ")).collect();
    assert_eq!(ends, [action]);
}

#[test]
fn log_out_waits_for_confirmation() {
    confirm("log out", "end LogOut");
}

#[test]
fn restart_waits_for_confirmation() {
    confirm("restart", "end Restart");
}

#[test]
fn power_off_waits_for_confirmation() {
    confirm("switch off", "end PowerOff");
}

#[test]
fn escape_takes_back_the_request() {
    let desk = machine();
    ask(&desk.stage, "reboot");
    cancel(&desk.stage, ESCAPE);
}

#[test]
fn locking_from_search() {
    let stage = Scene::default().open();
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("mode"), "works").unwrap();
    let lock = [dwerg_test::program("dwerg-lock"), folder.path().into()].map(|path| path.display().to_string());
    stage.desk.control(&Command::LockProgram(lock.into()));
    choose(&stage, "lock");
    stage.desk.until("the test program locked the session", |report| report.locked.0);
}
