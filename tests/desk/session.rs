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
    desk.control(&Command::Reset);
    kill_process(Pid::from_raw(pid as i32).unwrap(), Signal::KILL).unwrap();
    check(Some(pid));
}
