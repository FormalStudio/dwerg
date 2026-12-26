//! What the real shell keeps in memory with its popups ready, and what it gets for that. The surfaces are those of
//! `crates/dwerg-shell/examples/kept.rs`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dwerg_comp::{
    ClockKind,
    control::{Command, Surface},
};
use dwerg_test::{Desk, DeskOptions, Report, Role, budget, probe, program};

/// The first two are the shell's own, and the others stand in for those that are not made yet.
const POPUPS: [&str; 4] = ["emoji", "calendar", "quick-settings", "now-playing"];
const GREEN: [u8; 4] = [0x2e, 0xc2, 0x7e, 255];

/// The owner's displays, or one that is small. It comes back once all that is kept ready has a picture at its display's
/// scale, none of it opened yet: a first picture can be from before the surface hears of the scale.
fn start(outputs: &[&str], clock: ClockKind) -> (Desk, Report) {
    let outputs: Vec<String> = outputs.iter().map(ToString::to_string).collect();
    let osds = outputs.len();
    let desk = Desk::with(DeskOptions { outputs, clock, shell: vec![program("examples/kept").into()] });
    let kept = |report: &Report| {
        let roles = [Role::Popup, Role::Switcher, Role::Osd].map(u32::from);
        let is_sharp = |s: &&Surface| {
            let Some((picture, [_, _, wide, high])) = s.picture.zip(s.rect) else { return false };
            let scale = report.outputs.iter().find(|output| output.number == s.output).map(|output| output.scale);
            scale.is_some_and(|scale| picture == ((wide * scale).round() as u32, (high * scale).round() as u32))
        };
        report.surfaces.iter().filter(|s| roles.contains(&s.role) && !s.open).filter(is_sharp).count()
    };
    let report = desk.until("all are drawn at their display's scale", |report| kept(report) == POPUPS.len() + 1 + osds);
    (desk, report)
}

fn toggle(desk: &Desk, name: &str) {
    desk.control(&Command::Toggle { name: name.into() });
}

#[test]
fn seven_popups_that_are_kept_ready_take_little_memory() {
    let (desk, report) = start(&["3024x1964@60*2", "3840x2160@60*2"], ClockKind::Real);
    for name in POPUPS {
        let surface = report.surfaces.iter().find(|s| s.name == name).unwrap();
        assert!(surface.picture.unwrap().0 >= 720, "{name} is not at scale 2: {surface:?}");
        for _ in 0..2 {
            toggle(&desk, name);
            std::thread::sleep(Duration::from_millis(400));
        }
    }
    std::thread::sleep(Duration::from_secs(1));
    let shell = report.shell.unwrap();
    budget!("memory", "kept-popups", probe::memory(shell));
    // What is drawn in software is shared with the compositor. A GPU has it in its own memory.
    let buffers = || {
        let status = std::fs::read_to_string(format!("/proc/{shell}/status")).unwrap();
        let shared = status.lines().find_map(|line| line.strip_prefix("RssShmem:")?.trim().strip_suffix(" kB"));
        shared.unwrap().parse::<f64>().unwrap() / 1024.
    };
    budget!("memory", "kept-popups-buffers", buffers());
    // They draw something new eleven seconds after they closed, and keep what they drew it into for ten.
    std::thread::sleep(Duration::from_secs(22));
    // So does the bar when the clock begins a minute.
    let second = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() % 60;
    std::thread::sleep(Duration::from_secs(12_u64.saturating_sub(second)));
    budget!("memory", "kept-popups-buffers-at-rest", buffers());
    let name = POPUPS[2];
    toggle(&desk, name);
    std::thread::sleep(Duration::from_millis(400));
    let [x, y, ..] = desk.report().surfaces.iter().find(|s| s.name == name).unwrap().rect.unwrap();
    let at = |place: f64, corner: f64| ((place + corner) * 2.) as u32;
    assert_eq!(desk.capture(1).at(at(x, 6.), at(y, 100.)), GREEN, "{name} lost its picture with its buffers");
}

/// Each was closed for longer than a hidden window has its buffers, and has something new to show.
#[test]
fn a_popup_that_is_kept_ready_opens_on_the_next_frame_with_what_is_new() {
    let (desk, _) = start(&["1280x800@60"], ClockKind::Virtual);
    let rest = || desk.advance(Duration::from_millis(500));
    let stand_ins = &POPUPS[2..];
    for name in stand_ins {
        toggle(&desk, name);
        rest();
    }
    // The last one that opened closed the others.
    toggle(&desk, POPUPS[3]);
    rest();
    desk.control(&Command::Reset);
    let drew = |report: &Report, name: &str| report.commits.iter().any(|commit| commit.1 == name);
    desk.until("they draw what is new while they are closed", |report| stand_ins.iter().all(|name| drew(report, name)));
    for name in stand_ins {
        rest();
        let empty = desk.capture(1);
        toggle(&desk, name);
        desk.control(&Command::Reset);
        desk.frame();
        assert!(desk.report().frames[0].changed, "{name} is not there on the next frame");
        assert!(desk.capture(1) != empty, "{name} can not be seen");
        rest();
        let [x, y, ..] = desk.report().surfaces.iter().find(|s| s.name == *name).unwrap().rect.unwrap();
        assert_eq!(desk.capture(1).at(x as u32 + 6, y as u32 + 100), GREEN, "{name} shows what is old");
        toggle(&desk, name);
    }
}
