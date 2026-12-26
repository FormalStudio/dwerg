//! Tabs that are torn off, which come as a window that goes along with a drag (`xdg-toplevel-drag-v1`).

use super::*;

/// The middle of the second tab, from the corner of the window, and of the only one of a window.
const SECOND: (f64, f64) = (390., 20.);
const ONLY: (f64, f64) = (150., 20.);

fn carry(desk: &Desk, from: (f64, f64), to: (f64, f64)) {
    for step in 1..=30 {
        let part = f64::from(step) / 30.;
        point(desk, (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part));
    }
    pause(300);
}

#[test]
fn chromium_tears_a_tab_off_and_puts_it_back() {
    let desk = Desk::with(DeskOptions { outputs: vec!["1600x1000".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let (page, log) = (root().join("tests/apps/page.html"), home.path().join("log"));
    let output = File::create(&log).unwrap();
    let mut command = of(&desk, "dbus-run-session");
    command.args(["--", "chromium", "--ozone-platform=wayland", "--no-sandbox", "--test-type", "--no-first-run"]);
    command.args(["--password-store=basic", "--window-size=700,500"]);
    command.arg(format!("--user-data-dir={}/profile", home.path().display()));
    command.args([format!("file://{}", page.display()), format!("file://{}?second", page.display())]);
    command.env("HOME", home.path()).env("WAYLAND_DEBUG", "1").env("NO_AT_BRIDGE", "1");
    command.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
    let _runs = Running { child: command.spawn().unwrap(), home };

    let places = || desk.report().places;
    let place = |window: u32| places().iter().find(|(id, _)| *id == window).unwrap().1;
    let of_window = |window: u32, (x, y): (f64, f64)| {
        let [left, top, ..] = place(window);
        (left + x, top + y)
    };
    let first = until("its window is ready", || {
        desk.report().windows.into_iter().find(|(_, _, title)| title.contains("ready")).map(|(id, ..)| id)
    });
    still(&desk);
    keep(&desk.capture(1), "chromium-tabs");

    let from = of_window(first, SECOND);
    point(&desk, from);
    button(&desk, LEFT, true);
    let out = (from.0 + 100., from.1 + 350.);
    carry(&desk, from, out);
    let torn = until("the tab is a window", || places().iter().map(|(id, _)| *id).find(|id| *id != first));
    keep(&still(&desk), "chromium-torn");
    let before = place(torn);
    let away = (out.0 + 60., out.1 + 40.);
    carry(&desk, out, away);
    assert_eq!(place(torn), [before[0] + 60., before[1] + 40., before[2], before[3]], "it hangs from the hand");
    button(&desk, LEFT, false);
    pause(500);
    point(&desk, (20., 20.));
    assert_eq!(place(torn)[..2], [before[0] + 60., before[1] + 40.], "it stays where it was let go");
    let said = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
    assert!(said.lines().any(|line| line.contains("xdg_toplevel_drag_v1") && line.contains(".attach(")));

    let (from, to) = (of_window(torn, ONLY), of_window(first, SECOND));
    point(&desk, from);
    button(&desk, LEFT, true);
    carry(&desk, from, to);
    keep(&still(&desk), "chromium-back");
    button(&desk, LEFT, false);
    until("it is a tab again", || (places().len() == 1).then_some(()));
    assert_eq!(places()[0].0, first);
}
