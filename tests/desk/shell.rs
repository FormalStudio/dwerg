//! A GPUI shell that the compositor starts itself: `crates/dwerg-shell/examples/fixture.rs`, with a panel on every output and
//! a popup.

use std::time::Duration;

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Report, budget, golden, probe, program};

fn start(clock: ClockKind) -> Desk {
    Desk::with(DeskOptions {
        outputs: vec!["640x480@60".into(), "1280x960@60*2+notch=200x64".into()],
        clock,
        shell: vec![program("examples/fixture").into()],
    })
}

/// Both panels and the popup have a picture, and each panel's is as sharp as its output.
fn drawn(report: &Report) -> bool {
    let panel = |output, picture| report.surfaces.iter().any(|s| s.output == output && s.picture == Some(picture));
    report.surfaces.len() == 3 && panel(1, (640, 32)) && panel(2, (1280, 64)) && popup(report).is_some()
}

fn popup(report: &Report) -> Option<(u32, (u32, u32))> {
    let popup = report.surfaces.iter().find(|s| s.name == "quick-settings")?;
    Some((popup.output, popup.picture?))
}

#[test]
fn a_gpui_shell_is_drawn_on_two_outputs_of_different_scale() {
    let desk = start(ClockKind::Virtual);
    let toggle = || drop(desk.control(&Command::Toggle { name: "quick-settings".into() }));
    desk.control(&Command::Pointer { x: 320., y: 300. });
    desk.until("everything is drawn", |r| drawn(r) && popup(r) == Some((1, (300, 200))));
    toggle();
    desk.frame();
    golden!("core", "shell-1x", desk.capture(1));

    toggle();
    desk.control(&Command::Pointer { x: 900., y: 300. });
    toggle();
    desk.until("the popup is sharp on the other output", |r| popup(r) == Some((2, (600, 400))));
    desk.frame();
    golden!("core", "shell-2x", desk.capture(2));
}

#[test]
fn neither_process_wakes_up_at_rest() {
    let desk = start(ClockKind::Real);
    let report = desk.until("everything is drawn", drawn);
    let shell = report.shell.unwrap();
    // The software renderer's threads and the shell's pool go to sleep in their own time.
    std::thread::sleep(Duration::from_secs(3));
    let of = |pid| {
        let woken = probe::wakeups(&[pid], Duration::from_secs(5));
        println!("{pid}: {woken:?}");
        woken.values().sum::<u64>() as u32
    };
    budget!("core", "compositor-wakeups", of(desk.pid()));
    budget!("core", "shell-wakeups", of(shell));
}

#[test]
fn the_panels_stay_when_the_shell_is_killed() {
    let desk = start(ClockKind::Virtual);
    let shell = desk.until("everything is drawn", drawn).shell.unwrap();
    desk.frame();
    let before = [desk.capture(1), desk.capture(2)];
    std::process::Command::new("kill").args(["-9", &shell.to_string()]).status().unwrap();
    desk.until("the shell is gone", |r| r.surfaces.is_empty());
    desk.frame();
    assert!([desk.capture(1), desk.capture(2)] == before);
}
