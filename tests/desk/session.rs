//! The compositor as a unit of systemd. What takes a login screen is in `dev/vm/session`.

use std::{
    os::unix::net::UnixDatagram,
    process::{Command, Stdio},
    time::Duration,
};

use dwerg_test::program;
use rustix::process::{Pid, Signal, kill_process};

#[test]
fn it_says_once_that_the_desktop_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let systemd = UnixDatagram::bind(&path).unwrap();
    let mut child = Command::new(program("dwerg"))
        .args([
            "--backend",
            "headless",
            "--output",
            "640x480",
            "--output",
            "320x240",
            "--socket",
            "wayland-test",
            "--lock",
        ])
        .arg(program("dwerg-shell"))
        .arg("--shell")
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("NOTIFY_SOCKET", &path)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let said = |patience| {
        systemd.set_read_timeout(Some(Duration::from_secs(patience))).unwrap();
        let mut word = [0; 64];
        systemd.recv(&mut word).ok().map(|length| String::from_utf8_lossy(&word[..length]).into_owned())
    };
    let words = [said(60), said(1)];
    kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(words, [Some("READY=1".into()), None]);
}

/// The unit is ready before the bar. Until it has a picture, nothing of the desktop is shown.
#[test]
fn the_bar_starts_the_login() {
    use crate::windows::{ms, shell};
    use dwerg_test::{Desk, Role};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let systemd = UnixDatagram::bind(&path).unwrap();
    let desk = Desk::at_login("640x480", &path);
    desk.frame();
    let mut word = [0; 64];
    systemd.set_read_timeout(Some(ms(1000))).unwrap();
    let length = systemd.recv(&mut word).unwrap();
    assert_eq!(&word[..length], b"READY=1");
    let first = desk.capture(1);
    assert_ne!(first.at(50, 50), [0, 0, 0, 255]);
    let mut bar = shell(&desk);
    let panel = bar.part(Role::Panel, "", Some(0), (0, 32));
    desk.advance(ms(400));
    assert_eq!(desk.capture(1), first);
    bar.fill(&panel, (640, 32), 0xfffc_1010);
    bar.sync();
    let steps: Vec<_> = (0..35)
        .map(|_| {
            desk.frame();
            desk.capture(1).at(320, 28)[0]
        })
        .collect();
    assert!(steps[0] < 60 && steps[14] > 200 && steps[34] == 252, "{steps:?}");
    assert_eq!(desk.report().pointer, (320., 240.), "login starts outside the overview corner");
}

/// An absent shell cannot hold the session up. A late bar still fades in.
#[test]
fn the_desktop_comes_after_one_second_even_without_the_bar() {
    use crate::windows::{app, ms, shell, window_at};
    use dwerg_test::{Desk, Role};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let _systemd = UnixDatagram::bind(&path).unwrap();
    let desk = Desk::at_login("640x480", &path);
    desk.frame();
    let mut app = app(&desk);
    let _window = window_at(&desk, &mut app, "work", (0., 0.), (640, 480), 0xfffc_1010);
    desk.advance(ms(900));
    let red = || desk.capture(1).at(300, 240)[0];
    assert!(red() < 60);
    desk.advance(ms(700));
    assert_eq!(red(), 252);
    let mut bar = shell(&desk);
    let panel = bar.part(Role::Panel, "", Some(0), (0, 32));
    bar.fill(&panel, (640, 32), 0xff10_10fc);
    bar.sync();
    let blue = || desk.capture(1).at(300, 10)[2];
    desk.frame();
    assert!(blue() < 220);
    desk.advance(ms(500));
    assert_eq!(blue(), 252);
}

/// A single light edge far from the centre makes a second, enlarged copy visible even through the blur.
#[test]
fn the_wallpaper_keeps_its_edge_halfway_through_a_reduced_login() {
    use crate::{
        overview::wallpaper,
        windows::{ms, shell},
    };
    use dwerg_comp::control::Command;
    use dwerg_test::{Desk, Role};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let _systemd = UnixDatagram::bind(&path).unwrap();
    let desk = Desk::at_login("960x480", &path);
    desk.control(&Command::Settings { toml: "motion.reduced = true".into() });
    wallpaper::hang(&desk, "edge.png", (960, 480), |x, _| if x < 160 { [0, 0, 0, 255] } else { [255; 4] });
    let began = std::time::Instant::now();
    while desk.report().wallpapers == 0 {
        assert!(began.elapsed() < Duration::from_secs(30));
        desk.advance(ms(0));
    }
    desk.advance(ms(550));
    let before = desk.capture(1);
    let mut bar = shell(&desk);
    let panel = bar.part(Role::Panel, "", Some(0), (0, 32));
    bar.fill(&panel, (960, 32), 0xfffc_1010);
    bar.sync();
    desk.advance(ms(100));
    let halfway = desk.capture(1);
    desk.advance(ms(120));
    let after = desk.capture(1);
    let white = |picture: &dwerg_test::Image| picture.at(300, 240)[0];
    assert!(white(&before) < white(&halfway) && white(&halfway) < white(&after));
    assert_eq!(white(&after), 255);
    for picture in [before, halfway, after] {
        let dark = picture.at(88, 240)[0];
        assert!(dark < 12, "a second edge on the dark side of the picture: {dark}");
    }
}

/// Two displays that come at a login whose wallpaper takes a while.
fn two_come(notify: &std::path::Path, settings: &str) -> dwerg_test::Desk {
    use dwerg_comp::ClockKind;
    use dwerg_test::{Desk, DeskOptions};

    let options = DeskOptions { outputs: vec![], clock: ClockKind::Virtual, shell: vec![] };
    Desk::start_with(options, Some(notify), settings)
}

/// Both are lit after half a second with what there is.
fn light_two(desk: &dwerg_test::Desk) {
    use crate::windows::ms;
    use dwerg_comp::control::Command;

    for output in ["320x200", "400x300"] {
        desk.control(&Command::Come { output: output.into() });
    }
    desk.advance(ms(499));
    assert_eq!(desk.report().first_pictures, []);
    desk.advance(ms(2));
    assert_eq!(desk.report().first_pictures, [(1, true), (2, true)]);
    for output in [1, 2] {
        desk.control(&Command::Lit { output });
    }
}

/// The desktop never begins over a dark display, and the wallpaper is this late after they are lit.
fn wallpaper_comes_late(settings: &str, late: u64) {
    use crate::{
        overview::wallpaper,
        windows::{app, ms, window_at},
    };
    use dwerg_test::{Image, golden};

    const COLOR: [u8; 4] = [240, 200, 160, 255];
    const RED: [u8; 4] = [252, 16, 16, 255];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let _systemd = UnixDatagram::bind(&path).unwrap();
    let desk = two_come(&path, settings);
    let picture = desk.dir().join("late.png");
    golden::write(&picture, &Image { width: 64, height: 48, pixels: COLOR.repeat(64 * 48) }).unwrap();
    let let_go = wallpaper::hold(&desk, picture);
    light_two(&desk);
    let look = || [desk.capture(1).at(20, 180), desk.capture(2).at(20, 280)];
    let first = look();
    assert!(first.iter().all(|colour| colour[0] > 0), "{first:?}");

    let mut app = app(&desk);
    let _window = window_at(&desk, &mut app, "work", (100., 50.), (100, 100), 0xfffc_1010);
    let there = || desk.capture(1).at(150, 100) == RED;
    desk.advance(ms(late));
    let mut last = look();
    if late < 1000 {
        assert!(!there() && last == first, "{last:?}");
    }
    let_go();
    let begin = std::time::Instant::now();
    while desk.report().wallpapers < 2 {
        assert!(begin.elapsed() < Duration::from_secs(60), "it does not come");
        desk.advance(ms(0));
    }
    for step in 0..45 {
        desk.advance(ms(16));
        let now = look();
        for (was, is) in last.iter().zip(&now) {
            let most = was.iter().zip(is).map(|(was, is)| was.abs_diff(*is)).max().unwrap();
            assert!(most <= 40, "{late}, step {step}: {was:?} to {is:?}");
        }
        last = now;
    }
    desk.advance(ms(1500));
    assert_eq!(look(), [COLOR; 2], "{late}");
    assert!(there());
}

/// While the login waits, while the desktop comes in, and long after that.
#[test]
fn a_late_wallpaper_leaves_no_display_dark_at_login_and_fades_in() {
    [100, 1060, 2500].into_iter().for_each(|late| wallpaper_comes_late("", late));
}

#[test]
fn a_late_wallpaper_fades_in_with_reduced_motion() {
    wallpaper_comes_late("motion.reduced = true", 1060);
}

/// While the login waits, and while the desktop comes in.
#[test]
fn a_wallpaper_that_cannot_be_read_leaves_its_colour_at_login() {
    use crate::{overview::wallpaper, windows::ms};

    for late in [200, 1060] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notify");
        let _systemd = UnixDatagram::bind(&path).unwrap();
        let desk = two_come(&path, "[appearance]\nbackground-colour = '#204060'");
        let broken = desk.dir().join("broken.png");
        std::fs::write(&broken, b"\x89PNG\r\n\x1a\nno more").unwrap();
        let let_go = wallpaper::hold(&desk, broken);
        light_two(&desk);
        desk.advance(ms(late));
        let look = || [1, 2].map(|output| desk.capture(output).at(160, 100));
        let mut last = look();
        let_go();
        let begin = std::time::Instant::now();
        while !desk.log().contains("could not be read") {
            assert!(begin.elapsed() < Duration::from_secs(30), "no word of it");
            desk.advance(ms(0));
        }
        for step in 0..45 {
            desk.advance(ms(16));
            let now = look();
            let steady = last.iter().zip(&now).all(|(was, is)| was[2].abs_diff(is[2]) <= 12);
            assert!(steady, "{late}, step {step}: {last:?} to {now:?}");
            last = now;
        }
        desk.advance(ms(1500));
        let near = |colour: [u8; 4]| colour.iter().zip([32, 64, 96, 255]).all(|(is, it)| is.abs_diff(it) <= 1);
        assert!(look().into_iter().all(near), "{late}: {:?}", look());
    }
}

/// A closed dialog or the labels in the overview must not make the desktop wait for its bar.
#[test]
fn the_panels_draw_first_at_login_and_after_a_crash() {
    use dwerg_comp::{ClockKind, control::Command};
    use dwerg_test::{Desk, DeskOptions, Report, Role, budget};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let systemd = UnixDatagram::bind(&path).unwrap();
    let settings = "bar.displays = 'all'";
    std::fs::create_dir(dir.path().join("dwerg")).unwrap();
    std::fs::write(dir.path().join("dwerg/settings.toml"), settings).unwrap();
    let shell =
        vec!["env".into(), format!("XDG_CONFIG_HOME={}", dir.path().display()).into(), program("dwerg-shell").into()];
    let options = DeskOptions { outputs: vec!["640x480".into(), "960x720*1.5".into()], clock: ClockKind::Real, shell };
    let desk = Desk::start_with(options, Some(&path), settings);
    let mut word = [0; 64];
    systemd.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let length = systemd.recv(&mut word).unwrap();
    assert_eq!(&word[..length], b"READY=1");

    let check = |old| {
        let drawn = |r: &Report| {
            r.shell != old
                && r.surfaces.iter().any(|s| s.name == "authentication" && s.picture.is_some())
                && r.surfaces.iter().any(|s| s.role == u32::from(Role::Dash) && s.picture.is_some())
        };
        let report = desk.until("the other surfaces follow", drawn);
        let panel = u32::from(Role::Panel);
        let other = report.commits.iter().position(|(role, ..)| *role != panel).unwrap();
        for output in [1, 2] {
            let &(index, at) = report
                .first_buffers
                .iter()
                .find(|&&(i, _)| {
                    let (role, _, on) = report.commits[i];
                    role == panel && on == output
                })
                .unwrap();
            assert!(index < other, "panel {output} at {index}, first other surface at {other}");
            if old.is_none() && output == 1 {
                let ready = report.frames.iter().map(|frame| frame.seen_at).min().unwrap();
                budget!("arrival", "panel-ms", at.saturating_sub(ready) as f64 / 1e6);
            }
        }
        report.shell.unwrap()
    };
    let pid = check(None);
    // It still draws a while after its first pictures, and none of those may count for the next one.
    let shell = Pid::from_raw(pid as i32).unwrap();
    kill_process(shell, Signal::STOP).unwrap();
    let mut last = desk.report().commits.len();
    desk.until("what it sent is taken in", |report| std::mem::replace(&mut last, report.commits.len()) == last);
    desk.control(&Command::Reset);
    kill_process(shell, Signal::KILL).unwrap();
    check(Some(pid));
}
