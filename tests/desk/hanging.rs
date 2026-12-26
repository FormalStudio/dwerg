//! The dialog over a window whose app does not answer, by the real shell and an app that is stopped.

use std::{
    os::unix::process::ExitStatusExt,
    process::{Child, Command as Process},
    time::{Duration, Instant},
};

use dwerg_comp::control::Report;
use dwerg_test::{golden, program};

use crate::stage::*;

struct App(Child);

impl App {
    fn start(stage: &Stage) -> Self {
        let app = Self(Process::new(program("dwerg-window")).arg(stage.desk.socket()).spawn().unwrap());
        stage.desk.until("the app has its window", |report| report.windows.len() == 1);
        stage.settle();
        app
    }

    /// Waits until its process is gone, and gives the signal that ended it.
    fn ends(&mut self) -> Option<i32> {
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(30) {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.signal();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the app goes on");
    }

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
    pass_the_limit(stage);
}

fn pass_the_limit(stage: &Stage) {
    for _ in 0..6 {
        stage.desk.advance(Duration::from_secs(1));
    }
}

#[test]
fn an_app_that_is_stopped_has_a_dialog_until_it_goes_on_or_is_ended() {
    let stage =
        Scene { outputs: &["1280x720"], apps: &[("Notes", "text-editor")], windows: &[], ..Scene::default() }.open();
    let mut app = App::start(&stage);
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
    pass_the_limit(&stage);
    stage.rest(|report| dialog(report).is_some());
    stage.settle();
    click(0.25);
    assert_eq!(app.ends(), Some(9));
    stage.desk.until("its window is gone", |report| report.windows.is_empty());
    stage.rest(|report| dialog(report).is_none());
}

#[test]
fn the_keyboard_waits_and_ends_too() {
    let stage =
        Scene { outputs: &["1280x720"], apps: &[("Notes", "text-editor")], windows: &[], ..Scene::default() }.open();
    let mut app = App::start(&stage);
    stage.point(500., 300.);
    app.signal("-STOP");
    use_it(&stage);
    stage.rest(|report| dialog(report).is_some());
    stage.key(ESCAPE);
    stage.rest(|report| dialog(report).is_none());
    assert!(app.0.try_wait().unwrap().is_none());
    pass_the_limit(&stage);
    stage.rest(|report| dialog(report).is_some());
    stage.key(TAB);
    stage.key(ENTER);
    assert_eq!(app.ends(), Some(9));
}

#[test]
fn fractional_window_dialog_keeps_its_size() {
    let stage = Scene { outputs: &["1920x1200*1.5"], windows: &[], ..Scene::default() }.open();
    let app = App::start(&stage);
    stage.point(500., 300.);
    app.signal("-STOP");
    use_it(&stage);
    stage.rest(|report| dialog(report).is_some());
    stage.sized(&[(dwerg_test::Role::WindowDialog, "1")]);
    app.signal("-CONT");
}
