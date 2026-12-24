//! What two hundred animations leave behind in memory.

use dwerg_test::{DeskOptions, budget, probe, program};

use super::*;

#[test]
fn two_hundred_animations_leave_nothing_behind() {
    let desk = Desk::with(DeskOptions {
        outputs: vec!["320x240@30".into()],
        clock: dwerg_comp::ClockKind::Virtual,
        shell: vec![program("examples/fixture").into()],
    });
    let drawn = |report: &dwerg_test::Report| report.surfaces.iter().all(|surface| surface.picture.is_some());
    let report = desk.until("the shell is there", |report| report.surfaces.len() == 2 && drawn(report));
    let mut app = crate::windows::app(&desk);
    let _windows = [RED, GREEN, BLUE].map(|color| app.window((200, 150), color));
    // Four animations: the overview opens and closes, a switch goes there and back.
    let mut there = false;
    let mut four = || {
        for by in [Some(1), Some(0), None, None] {
            match by {
                Some(to) => view(&desk, to),
                None => {
                    fingers(&desk);
                    there = !there;
                    desk.swipe_by((if there { -300. } else { 300. }, 0.), ms(64));
                    lift(&desk);
                }
            }
            desk.advance(ms(450));
        }
        // The frame log and what the app was told are the test's own.
        desk.control(&Command::Reset);
        app.sync();
        app.forget();
    };
    (0..10).for_each(|_| four());
    let of = || (desk.memory(), probe::memory(report.shell.unwrap()));
    let before = of();
    (0..50).for_each(|_| four());
    let after = of();
    println!("compositor and shell: from {before:?} to {after:?} MB");
    budget!("desktop", "compositor-growth", (after.0 - before.0).max(0.));
    budget!("desktop", "shell-growth", (after.1 - before.1).max(0.));
}
