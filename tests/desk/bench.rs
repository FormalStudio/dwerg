//! The bench itself: input that arrives, and planted mistakes that are caught.

use std::{
    process::Command as Process,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{
    Client, Desk, DeskOptions, Image, Role, RoleSurface, ScriptedClient, Swipe, Touch, budget, golden, probe,
};
use wayland_client::{
    WEnum,
    protocol::{wl_pointer, wl_touch},
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_swipe_v1 as swipe;

const BLUE: u32 = 0xff35_84e4;

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

#[test]
fn the_wheel_scrolls_what_is_under_the_pointer() {
    use wl_pointer::{Axis, AxisSource, Event};

    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    app.window("org.example.App", (400, 300), BLUE);
    desk.frame();
    desk.wheel(0., 1.);
    app.sync();
    assert!(app.heard.pointer.is_empty(), "the pointer is not over the window");

    desk.control(&Command::Pointer { x: 320., y: 256. });
    desk.wheel(-0.5, 2.);
    app.sync();
    let [
        Event::Enter { .. },
        Event::Frame,
        Event::AxisSource { axis_source: WEnum::Value(AxisSource::Wheel) },
        Event::AxisValue120 { axis: WEnum::Value(Axis::HorizontalScroll), value120: -60 },
        Event::AxisValue120 { axis: WEnum::Value(Axis::VerticalScroll), value120: 240 },
        Event::Axis { axis: WEnum::Value(Axis::HorizontalScroll), value: x, .. },
        Event::Axis { axis: WEnum::Value(Axis::VerticalScroll), value: y, .. },
        Event::Frame,
    ] = &app.heard.pointer[..]
    else {
        panic!("{:#?}", app.heard.pointer)
    };
    assert_eq!((*x, *y), (-5., 20.));
}

#[test]
fn a_finger_belongs_to_the_surface_it_was_put_on() {
    use wl_touch::Event;

    let desk = Desk::start(&["640x480", "640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(1), (0, 32));
    shell.fill(&panel, BLUE);
    desk.frame();
    desk.touch(Touch::Down { finger: 3, x: 740., y: 10. });
    desk.touch(Touch::Move { finger: 3, x: 750., y: 200. });
    desk.touch(Touch::Up { finger: 3 });
    desk.touch(Touch::Down { finger: 0, x: 740., y: 200. });
    desk.touch(Touch::Up { finger: 0 });
    desk.touch(Touch::Down { finger: 1, x: 700., y: 10. });
    desk.touch(Touch::Cancel);
    shell.sync();
    let [
        Event::Down { surface, id: 3, x, y, .. },
        Event::Frame,
        Event::Motion { id: 3, x: to_x, y: to_y, .. },
        Event::Frame,
        Event::Up { id: 3, .. },
        Event::Frame,
        Event::Down { id: 1, .. },
        Event::Frame,
        Event::Cancel,
    ] = &shell.heard.touch[..]
    else {
        panic!("{:#?}", shell.heard.touch)
    };
    assert_eq!(*surface, panel.surface);
    assert_eq!([(*x, *y), (*to_x, *to_y)], [(100., 10.), (110., 200.)]);
}

#[test]
fn a_swipe_moves_with_the_clock_until_the_fingers_are_lifted() {
    use swipe::Event;

    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    let window = app.window("org.example.App", (400, 300), BLUE);
    desk.frame();
    desk.control(&Command::Pointer { x: 320., y: 256. });
    desk.swipe(Swipe::Begin { fingers: 3 });
    desk.swipe_by((-100., 0.), ms(80));
    app.sync();
    desk.swipe(Swipe::End { cancelled: false });
    app.sync();
    let [Event::Begin { surface, fingers: 3, time: begun, .. }, moves @ .., Event::End { cancelled: 0, .. }] =
        &app.heard.swipes[..]
    else {
        panic!("{:#?}", app.heard.swipes)
    };
    assert_eq!(*surface, window.surface);
    let moves = moves.iter().map(|event| match event {
        Event::Update { time, dx, dy } => (time - begun, *dx, *dy),
        other => panic!("{other:?}"),
    });
    assert_eq!(moves.collect::<Vec<_>>(), (1..=10).map(|n| (n * 8, -10., 0.)).collect::<Vec<_>>());
}

#[test]
fn a_strip_has_the_moments_of_one_run_in_their_order() {
    let desk = Desk::start(&["640x480@60"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    desk.frame();
    let part = Some((0, 0, 100, 48));
    let before = desk.strip(1, part, &[0]);
    // Seen at the refresh after the commit, 14 ms from here.
    shell.fill(&panel, BLUE);
    let strip = desk.strip(1, part, &[0, 1, 34]);
    assert_eq!((strip.width, strip.height), (3 * 100 + 2 * 8, 48));
    let picture = |n: u32| strip.part((n * 108, 0, 100, 48));
    assert_eq!([picture(0), picture(1)], [before.clone(), before]);
    assert_eq!(picture(2).at(50, 10), [0x35, 0x84, 0xe4, 255]);
    assert_eq!(strip, Image::row(&[picture(0), picture(1), picture(2)]));
    golden!("bench", "strip", strip);
}

/// A desk with a panel, drawn and at rest.
fn with_panel(output: &str) -> (Desk, ScriptedClient, RoleSurface) {
    let desk = Desk::start(&[output]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    desk.advance(ms(500));
    (desk, shell, panel)
}

fn over_budget(name: &str, measured: impl Into<f64>) {
    let error = budget::check("bench", name, measured.into()).expect_err("the planted mistake was not caught");
    assert!(error.starts_with("over budget"), "{error}");
}

#[test]
fn one_wrong_pixel_is_caught() {
    let (desk, mut shell, panel) = with_panel("640x480");
    let mut buffer = shell.pixels((640, 32), |x, y| if (x, y) == (200, 20) { 0xff00_0001 } else { 0xff00_0000 });
    let mut picture = || {
        panel.surface.attach(Some(&buffer), 0, 0);
        panel.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        panel.surface.commit();
        shell.sync();
        desk.frame();
        buffer = shell.pixels((640, 32), |_, _| 0xff00_0000);
        desk.capture(1).part((0, 0, 640, 48))
    };
    let (wrong, right) = (picture(), picture());
    assert_eq!((wrong.at(200, 20), right.at(200, 20)), ([0, 0, 1, 255], [0, 0, 0, 255]));
    golden!("bench", "panel", right);
    if std::env::var_os("DWERG_BLESS").is_none() {
        let error = golden::check("bench", "panel", &wrong).unwrap_err();
        assert!(error.contains("1 pixels are different, by 1 at most, the first at 200,20"), "{error}");
        golden!("bench", "panel", right);
    }
}

/// A window of 512x512 pixels is 1 MB.
#[test]
fn one_megabyte_more_is_caught() {
    let more = |size| {
        let desk = Desk::start(&["1280x960"]);
        let mut app = desk.connect();
        app.window("org.example.First", (16, 16), BLUE);
        desk.advance(ms(500));
        let before = desk.memory();
        app.window("org.example.Second", (size, size), BLUE);
        desk.advance(ms(500));
        desk.memory() - before
    };
    over_budget("memory-of-a-small-window", more(512));
    budget!("bench", "memory-of-a-small-window", more(16));
}

#[test]
fn one_wakeup_is_caught() {
    let clock = ClockKind::Real;
    let desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock, shell: Vec::new() });
    let mut app = desk.connect();
    app.window("org.example.App", (400, 300), BLUE);
    let woken = || probe::wakeups(&[desk.pid()]).values().sum::<u64>() as u32;
    let done = AtomicBool::new(false);
    let planted = std::thread::scope(|both| {
        both.spawn(|| {
            // Once in the 20 seconds that are measured, wherever they begin.
            for tick in 1.. {
                std::thread::sleep(ms(100));
                if done.load(Ordering::Relaxed) {
                    return;
                }
                if tick % 150 == 0 {
                    app.sync();
                }
            }
        });
        let planted = woken();
        done.store(true, Ordering::Relaxed);
        planted
    });
    over_budget("wakeups-with-a-client-at-rest", planted);
    budget!("bench", "wakeups-with-a-client-at-rest", woken());
}

#[test]
fn one_commit_and_one_pass_too_many_are_caught() {
    let (desk, mut shell, panel) = with_panel("640x480@60");
    let mut change = |color, times| {
        desk.cost(|| {
            for _ in 0..times {
                shell.fill(&panel, color);
                desk.frame();
            }
            desk.advance(ms(100));
        })
    };
    let planted = change(BLUE, 2);
    let good = change(0xff00_ff00, 1);
    let of = |cost: &dwerg_test::Cost| (cost.commits(), cost.passes());
    println!("{:?} and {:?}", of(&planted), of(&good));
    over_budget("commits-for-one-change", planted.commits());
    budget!("bench", "commits-for-one-change", good.commits());
    over_budget("passes-for-one-change", planted.passes());
    budget!("bench", "passes-for-one-change", good.passes());
}

#[test]
fn one_late_frame_is_caught() {
    let missed = |late: Option<u32>| {
        let (desk, mut shell, panel) = with_panel("640x480@60");
        let cost = desk.cost(|| {
            for step in 0..20 {
                if Some(step) != late {
                    shell.fill(&panel, 0xff00_0000 | (step + 1));
                }
                desk.advance(Duration::from_nanos(1_000_000_000 / 60));
            }
        });
        cost.missed(1)
    };
    assert_eq!(missed(Some(10)), 1);
    over_budget("late-frames", missed(Some(10)));
    budget!("bench", "late-frames", missed(None));
}

/// Drawing takes 17 ms, which is more than there is from one refresh to the next.
#[test]
fn a_picture_that_is_seen_a_refresh_later_is_caught() {
    let latency = |output| {
        let (desk, mut shell, panel) = with_panel(output);
        desk.latency(1, || shell.fill(&panel, BLUE), |picture| picture.at(10, 10) == [0x35, 0x84, 0xe4, 255])
    };
    over_budget("latency", latency("640x480@60+takes=1x16"));
    budget!("bench", "latency", latency("640x480@60+takes=1x4"));
}

/// The shell draws the popup's first view when it opens, which is too late, and then as it has to: when it closed.
#[test]
fn a_stale_picture_in_a_popup_is_caught() {
    let (desk, mut shell, _) = with_panel("640x480");
    let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
    let mut open = |before: u32| {
        shell.fill(&popup, before);
        popup.role.open();
        popup.surface.commit();
        shell.sync();
        desk.advance(ms(500));
        let picture = desk.capture(1).part((150, 0, 340, 260));
        popup.role.close();
        popup.surface.commit();
        shell.sync();
        desk.advance(ms(500));
        picture
    };
    let (stale, right) = (open(0xff00_ff00), open(BLUE));
    golden!("bench", "popup", right);
    if std::env::var_os("DWERG_BLESS").is_none() {
        let error = golden::check("bench", "popup", &stale).unwrap_err();
        assert!(error.contains("pixels are different"), "{error}");
        golden!("bench", "popup", right);
    }
}

#[test]
fn a_release_build_with_the_control_socket_does_not_compile() {
    let refused = |assertions: &str| {
        let out = tempfile::tempdir().unwrap();
        let output = Process::new("rustc")
            .args(["--edition=2024", "--crate-type=lib", "--emit=metadata", "--cfg=feature=\"test-control\""])
            .arg(format!("-Cdebug-assertions={assertions}"))
            .arg("--out-dir")
            .arg(out.path())
            .arg(dwerg_test::root().join("crates/dwerg-comp/src/lib.rs"))
            .output()
            .unwrap();
        // Either way it fails, since it is compiled without its dependencies.
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stderr).contains("so no release build may have it")
    };
    assert!(refused("no"));
    assert!(!refused("yes"));
    let workspace = std::fs::read_to_string(dwerg_test::root().join("Cargo.toml")).unwrap();
    let workspace: toml::Table = workspace.parse().unwrap();
    for (name, profile) in workspace["profile"].as_table().unwrap() {
        assert!(name == "dev" || profile.get("debug-assertions").is_none(), "[profile.{name}] turns them on");
    }
}
