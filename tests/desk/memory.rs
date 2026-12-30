//! What the real shell keeps in memory with its popups ready, and what it gets for that. The surfaces are those of
//! `crates/dwerg-shell/examples/kept.rs`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dwerg_comp::{
    ClockKind,
    control::{Command, Surface},
};
use dwerg_test::{Desk, DeskOptions, Report, Role, budget, probe, program};

/// The first four are the shell's own, and the last stands in for one that is only there while something plays.
const POPUPS: [&str; 5] = ["emoji", "calendar", "quick-settings", "clipboard", "now-playing"];
const GREEN: [u8; 4] = [0x2e, 0xc2, 0x7e, 255];

/// The owner's displays, or one that is small. It comes back once all that is kept ready has a picture, none of it opened
/// yet, and the first of each has to be at its display's scale.
fn start(outputs: &[&str], clock: ClockKind) -> (Desk, Report) {
    let outputs: Vec<String> = outputs.iter().map(ToString::to_string).collect();
    let osds = outputs.len();
    let desk = Desk::with(DeskOptions { outputs, clock, shell: vec![program("examples/kept").into()] });
    let kept = |report: &Report| {
        let roles = [Role::Popup, Role::Switcher, Role::Osd].map(u32::from);
        let kept = report.surfaces.iter().filter(|s| roles.contains(&s.role) && !s.open);
        kept.filter(|s| s.picture.is_some()).cloned().collect::<Vec<Surface>>()
    };
    let report = desk.until("all of them are drawn", |report| kept(report).len() == POPUPS.len() + 1 + osds);
    for s in kept(&report).iter().filter(|s| POPUPS.contains(&&*s.name)) {
        let scale = report.outputs.iter().find(|output| output.number == s.output).unwrap().scale;
        let [_, _, wide, high] = s.rect.unwrap().map(|side| (side * scale).round() as u32);
        let mut drawn = report.drawn.iter().filter(|(name, ..)| *name == s.name).map(|(_, size, _)| *size);
        assert!(drawn.all(|size| size == (wide, high)), "{} was drawn at another scale: {:?}", s.name, report.drawn);
    }
    (desk, report)
}

fn toggle(desk: &Desk, name: &str) {
    desk.control(&Command::Toggle { name: name.into() });
}

#[test]
fn eight_popups_that_are_kept_ready_take_little_memory() {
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
    let name = POPUPS[4];
    toggle(&desk, name);
    std::thread::sleep(Duration::from_millis(400));
    let [x, y, ..] = desk.report().surfaces.iter().find(|s| s.name == name).unwrap().rect.unwrap();
    let at = |place: f64, corner: f64| ((place + corner) * 2.) as u32;
    assert_eq!(desk.capture(1).at(at(x, 6.), at(y, 100.)), GREEN, "{name} lost its picture with its buffers");
}

/// One that is asked for while the shell starts opens with its first picture, and every one after that can be seen too.
#[test]
fn a_popup_that_is_wanted_at_once_is_never_seen_at_another_scale() {
    for name in ["emoji", "calendar", "quick-settings"] {
        let shell = vec![program("examples/kept").into()];
        // With room for all of each: on a small one they get smaller themselves.
        let outputs = vec!["2560x1600@60*2".into()];
        let desk = Desk::with(DeskOptions { outputs, clock: ClockKind::Virtual, shell });
        desk.until("the shell is there", |report| report.shell.is_some());
        toggle(&desk, name);
        let of = |report: &Report| report.surfaces.iter().find(|s| s.name == name).cloned();
        desk.until("it is open", |report| of(report).is_some_and(|s| s.open));
        let end = desk.report().now + 1_000_000_000;
        let report = desk.until("it has been open for a while", |report| report.now >= end);
        let [_, _, wide, high] = of(&report).unwrap().rect.unwrap().map(|side| (side * 2.).round() as u32);
        let seen: Vec<_> = report.drawn.iter().filter(|(of, _, open)| of == name && *open).map(|it| it.1).collect();
        assert!(!seen.is_empty() && seen.iter().all(|size| *size == (wide, high)), "{name}: {:?}", report.drawn);
    }
}

/// Each was closed for longer than a hidden window has its buffers, and has something new to show.
#[test]
fn a_popup_that_is_kept_ready_opens_on_the_next_frame_with_what_is_new() {
    let (desk, _) = start(&["1280x800@60"], ClockKind::Virtual);
    let rest = || desk.advance(Duration::from_millis(500));
    let stand_ins = &POPUPS[4..];
    for name in stand_ins {
        toggle(&desk, name);
        rest();
    }
    toggle(&desk, POPUPS[4]);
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
