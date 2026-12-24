//! Two outputs on one GPU, planned together on a clock that stands still between steps.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, Role};

const MS: u64 = 1_000_000;

/// Beginnings and moments shown of each output's frames while a client on both of them never rests.
fn frames(panel: &str, monitor: &str) -> [Vec<(u64, u64)>; 2] {
    let desk = Desk::start(&[panel, monitor]);
    let mut shell = desk.connect_as(Client::Shell);
    let bars = [0, 1].map(|output| shell.surface(Role::Panel, "", Some(output), (0, 32)));
    for step in 0..520 {
        let color = 0xff00_0000 | (step * 7919);
        bars.iter().for_each(|bar| shell.fill(bar, color));
        desk.advance(Duration::from_millis(1));
        if step == 20 {
            desk.control(&Command::Reset);
        }
    }
    let report = desk.report();
    [1, 2].map(|output| report.frames.iter().filter(|f| f.output == output).map(|f| (f.drawn_at, f.shown_at)).collect())
}

fn gaps(frames: &[(u64, u64)]) -> impl Iterator<Item = u64> {
    frames.windows(2).map(|pair| pair[1].1 - pair[0].1)
}

/// A frame takes half a millisecond of the thread and one and a half of the GPU.
fn never_on_the_gpu_together([a, b]: &[Vec<(u64, u64)>; 2]) -> bool {
    let gpu = |(drawn_at, _): &(u64, u64)| (drawn_at + MS / 2, drawn_at + 2 * MS);
    a.iter().map(gpu).all(|(start, end)| b.iter().map(gpu).all(|(from, to)| end <= from || to <= start))
}

#[test]
fn a_variable_panel_gives_way_to_a_fixed_monitor() {
    let frames = frames("640x480@120+vrr+takes=0.5x1.5", "640x480@144+takes=0.5x1.5");
    assert!(never_on_the_gpu_together(&frames), "{frames:?}");
    let [panel, monitor] = frames;
    let period = 1_000_000_000_000 / 144_000;
    assert!(monitor.len() >= 70, "{}", monitor.len());
    assert!(gaps(&monitor).all(|gap| gap == period), "a refresh was missed: {monitor:?}");
    assert!(panel.len() >= 55, "{}", panel.len());
    let shortest = 1_000_000_000_000 / 120_000;
    let uneven = gaps(&panel).filter(|gap| *gap != shortest).count();
    assert!(gaps(&panel).all(|gap| (shortest..=shortest + 2 * MS).contains(&gap)), "{panel:?}");
    assert!(uneven * 10 <= panel.len(), "{uneven} of {} frames were not in step", panel.len());
    let moved = panel.iter().filter(|(drawn_at, shown_at)| shown_at - drawn_at > 3 * MS).count();
    assert!(moved > 0, "no frame had to make room, so the test shows nothing");
}

#[test]
fn two_fixed_outputs_both_keep_their_rate() {
    let frames = frames("640x480@120+takes=0.5x1.5", "640x480@144+takes=0.5x1.5");
    assert!(never_on_the_gpu_together(&frames), "{frames:?}");
    for (frames, rate) in frames.iter().zip([120_000, 144_000]) {
        assert!(frames.len() >= rate as usize / 2000 - 2, "{} of {rate}", frames.len());
        assert!(gaps(frames).all(|gap| gap == 1_000_000_000_000 / rate), "a refresh was missed: {frames:?}");
    }
}
