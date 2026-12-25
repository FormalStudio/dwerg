//! The dialog over a window whose app does not answer, by the real shell and an app that is stopped.

use std::{
    os::unix::process::ExitStatusExt,
    process::{Child, Command as Process},
    time::Duration,
};

use dwerg_comp::control::Report;
use dwerg_test::{golden, program};

use crate::stage::*;

struct App(Child);

impl App {
    fn signal(&self, name: &str) {
        let sent = Process::new("kill").args([name, &self.0.id().to_string()]).status().unwrap();
        assert!(sent.success());
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn dialog(report: &Report) -> Option<[f64; 4]> {
    report.surfaces.iter().find(|surface| surface.name == "1" && surface.open)?.rect
}

/// Presses on the window, and lets the time go by that the app has.
fn use_it(stage: &Stage) {
    stage.click(LEFT);
    for _ in 0..6 {
        stage.desk.advance(Duration::from_secs(1));
    }
}

#[test]
fn an_app_that_is_stopped_has_a_dialog_until_it_goes_on_or_is_ended() {
    let stage =
        Scene { outputs: &["1280x720"], apps: &[("Notes", "text-editor")], windows: &[], ..Scene::default() }.open();
    let mut app = App(Process::new(program("dwerg-window")).arg(stage.desk.socket()).spawn().unwrap());
    stage.desk.until("the app has its window", |report| report.windows.len() == 1);
    stage.settle();
    let whole = stage.desk.capture(1);
    stage.point(500., 300.);

    app.signal("-STOP");
    use_it(&stage);
    stage.rest(|report| dialog(report).is_some());
    stage.settle();
    golden!("shell", "hanging", stage.desk.capture(1));
    app.signal("-CONT");
    stage.rest(|report| dialog(report).is_none());
    stage.settle();
    assert!(stage.desk.capture(1) == whole, "nothing is left of it");

    app.signal("-STOP");
    use_it(&stage);
    stage.rest(|report| dialog(report).is_some());
    stage.settle();
    let click = |share: f64| {
        let [left, top, width, height] = dialog(&stage.desk.report()).unwrap();
        stage.point(left + width * share, top + height - 40.);
        stage.click(LEFT);
    };
    click(0.75);
    stage.rest(|report| dialog(report).is_none());
    assert!(app.0.try_wait().unwrap().is_none());
    for _ in 0..6 {
        stage.desk.advance(Duration::from_secs(1));
    }
    stage.rest(|report| dialog(report).is_some());
    stage.settle();
    click(0.25);
    assert_eq!(app.0.wait().unwrap().signal(), Some(9));
    stage.desk.until("its window is gone", |report| report.windows.is_empty());
    stage.rest(|report| dialog(report).is_none());
}
