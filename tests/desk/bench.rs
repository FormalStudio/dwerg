//! The bench itself: input that arrives, and planted mistakes that are caught.

use std::{
    process::Command as Process,
    sync::atomic::{AtomicBool, Ordering},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{
    Client, Desk, DeskOptions, Image, Motion, Role, RoleSurface, ScriptedClient, Swipe, Touch, budget, golden, probe,
};
use wayland_client::{
    WEnum,
    protocol::{wl_pointer, wl_touch},
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_swipe_v1 as swipe;

const BLUE: u32 = 0xff35_84e4;
const PANEL: Motion<'_> = Motion::Commits(Role::Panel, "");
/// Of an output with 60 a second.
const REFRESH: Duration = Duration::from_nanos(1_000_000_000 / 60);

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
        Event::Axis { axis: WEnum::Value(Axis::HorizontalScroll), value: x, .. },
        Event::Frame,
        Event::AxisSource { axis_source: WEnum::Value(AxisSource::Wheel) },
        Event::AxisValue120 { axis: WEnum::Value(Axis::VerticalScroll), value120: 240 },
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
    desk.control(&Command::Settings { toml: "bar.displays = \"all\"".into() });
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
    // Three and four are the desktop's own.
    desk.swipe(Swipe::Begin { fingers: 5 });
    desk.swipe_by((-100., 0.), ms(80));
    app.sync();
    desk.swipe(Swipe::End { cancelled: false });
    app.sync();
    let [Event::Begin { surface, fingers: 5, time: begun, .. }, moves @ .., Event::End { cancelled: 0, .. }] =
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
    not_the_golden("panel", &right, &wrong, "1 pixels are different, by 1 at most, the first at 200,20");
}

/// Compares a planted picture with the golden one, without a file a person would take for a failure.
fn not_the_golden(name: &str, golden: &Image, planted: &Image, what: &str) {
    let error = golden::compare(golden, planted).expect_err("the planted mistake was not caught").what;
    assert!(error.contains(what), "{error}");
    let marked = format!("artifacts/golden/bench/{}/{name}.different.png", std::env::consts::ARCH);
    assert!(!dwerg_test::root().join(&marked).exists(), "{marked}");
}

/// A window of 512x512 pixels is 1 MB. By the window over eight of them, since compiling the shaders leaves memory free
/// that the first ones are put into.
#[test]
fn one_megabyte_more_is_caught() {
    let more = |size| {
        const WINDOWS: u32 = 8;
        let desk = Desk::start(&["1280x960"]);
        let mut app = desk.connect();
        app.window("org.example.First", (16, 16), BLUE);
        desk.advance(ms(500));
        let before = desk.memory();
        for n in 0..WINDOWS {
            app.window(&format!("org.example.Measured{n}"), (size, size), BLUE);
        }
        desk.advance(ms(500));
        (desk.memory() - before) / f64::from(WINDOWS)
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
fn one_commit_too_many_is_caught() {
    let (desk, mut shell, panel) = with_panel("640x480@60");
    let mut commits = |color, times| {
        let cost = desk.cost(|| {
            for _ in 0..times {
                shell.fill(&panel, color);
                desk.frame();
            }
            desk.advance(ms(100));
        });
        cost.commits()
    };
    over_budget("commits-for-one-change", commits(BLUE, 2));
    budget!("bench", "commits-for-one-change", commits(0xff00_ff00, 1));
}

/// Each has more commits behind it than it gets in the run.
#[test]
fn commits_count_when_a_surface_moves_or_goes_or_is_made_again() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let make = |shell: &mut ScriptedClient, pictures: u32| {
        let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
        (0..pictures).for_each(|n| shell.fill(&popup, BLUE + n));
        popup
    };
    let popup = make(&mut shell, 5);
    desk.advance(ms(500));
    let is_on = || desk.report().surfaces[0].output;
    assert_eq!(is_on(), 1);
    let cost = desk.cost(|| {
        desk.control(&Command::Pointer { x: 900., y: 300. });
        desk.advance(ms(500));
    });
    assert_eq!((is_on(), cost.commits()), (2, 0), "it only moved");

    let cost = desk.cost(|| {
        shell.fill(&popup, BLUE);
        shell.fill(&popup, BLUE);
        popup.role.destroy();
        popup.surface.destroy();
        shell.sync();
    });
    assert!(desk.report().surfaces.is_empty());
    assert_eq!(cost.commits(), 2, "it is gone");

    let popup = make(&mut shell, 1);
    let cost = desk.cost(|| {
        popup.role.destroy();
        popup.surface.destroy();
        make(&mut shell, 3);
    });
    assert_eq!(cost.commits(), 1 + 3, "it was made again, which is a commit without a picture first");
    assert_eq!(cost.commits.len(), 1);
}

/// In the same frame, where a count of frames does not see it.
#[test]
fn one_more_pass_in_a_frame_is_caught() {
    let cost = |output| {
        let (desk, mut shell, panel) = with_panel(output);
        let cost = desk.cost(|| {
            shell.fill(&panel, BLUE);
            desk.advance(ms(100));
        });
        assert_eq!(cost.frames.iter().filter(|frame| frame.changed).count(), 1);
        cost.passes()
    };
    over_budget("passes-for-one-change", cost("640x480@60+passes=2"));
    budget!("bench", "passes-for-one-change", cost("640x480@60"));
}

/// 16x32 pixels, and 19x27, which is one more.
#[test]
fn one_more_damaged_pixel_is_caught() {
    let damaged = |size| {
        let desk = Desk::start(&["640x480"]);
        let mut app = desk.connect();
        let window = app.window("org.example.App", size, BLUE);
        desk.advance(ms(500));
        let cost = desk.cost(|| {
            app.commit(&window.surface, size, 0xff00_ff00);
            desk.advance(ms(100));
        });
        cost.damaged() as u32
    };
    over_budget("damage-of-a-small-window", damaged((19, 27)));
    budget!("bench", "damage-of-a-small-window", damaged((16, 32)));
}

/// A picture for each of 20 refreshes, but for the ones that are left out.
#[test]
fn late_frames_are_caught_at_the_start_in_the_middle_and_at_the_end() {
    let missed = |late: &[u32]| {
        let (desk, mut shell, panel) = with_panel("640x480@60");
        let cost = desk.cost(|| {
            for step in 0..20 {
                if !late.contains(&step) {
                    shell.fill(&panel, 0xff00_0000 | (step + 1));
                }
                desk.advance(REFRESH);
            }
        });
        // A picture that is there 1 ms before a refresh is still in time for it.
        cost.missed(1, PANEL, ms(2)..REFRESH * 20)
    };
    assert_eq!([&[0, 1, 2][..], &[10], &[17, 18, 19]].map(missed), [3, 1, 3]);
    over_budget("late-frames", missed(&[0]));
    over_budget("late-frames", missed(&[10]));
    over_budget("late-frames", missed(&[19]));
    budget!("bench", "late-frames", missed(&[]));
}

/// The popup leaves one refresh out, and an app draws in just that one.
#[test]
fn a_late_popup_is_not_hidden_by_an_app() {
    let (desk, mut shell, _) = with_panel("640x480@60");
    let mut app = desk.connect();
    let window = app.window("org.example.App", (400, 300), BLUE);
    let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
    shell.fill(&popup, BLUE);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    desk.advance(ms(500));
    let cost = desk.cost(|| {
        for step in 0..20 {
            if step == 10 {
                app.commit(&window.surface, (400, 300), 0xff00_ff00);
            } else {
                shell.fill(&popup, 0xff00_0000 | (step + 1));
            }
            desk.advance(REFRESH);
        }
    });
    assert_eq!(cost.frames.iter().filter(|frame| frame.changed).count(), 20);
    assert_eq!(cost.missed(1, Motion::Commits(Role::Popup, "calendar"), ms(2)..REFRESH * 20), 1);
}

#[test]
fn a_motion_of_the_compositor_that_does_not_happen_is_late() {
    let (desk, ..) = with_panel("640x480@60");
    let cost = desk.cost(|| desk.advance(REFRESH * 10));
    assert_eq!(cost.missed(1, Motion::Compositor, Duration::ZERO..REFRESH * 10), 10);
}

#[test]
#[should_panic(expected = "\"org.example.App\")] committed on output 1, so its frames say nothing")]
fn a_commit_during_a_motion_of_the_compositor_ends_the_test() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = desk.connect();
    let window = app.window("org.example.App", (400, 300), BLUE);
    desk.advance(ms(500));
    let cost = desk.cost(|| {
        app.commit(&window.surface, (400, 300), 0xff00_ff00);
        desk.advance(REFRESH * 10);
    });
    cost.missed(1, Motion::Compositor, Duration::ZERO..REFRESH * 10);
}

#[test]
#[should_panic(expected = "the shell was sent no update in this run")]
fn a_run_without_an_update_has_no_answer_to_what_is_stale() {
    let (desk, mut shell, panel) = with_panel("640x480");
    let cost = desk.cost(|| {
        shell.fill(&panel, BLUE);
        desk.frame();
    });
    cost.stale();
}

/// The shell draws by itself: the next of some pictures at each callback, all of them different.
fn animate(mut shell: ScriptedClient, panel: RoleSurface, pictures: u32) -> JoinHandle<()> {
    shell.sync();
    let before = shell.heard.frames;
    std::thread::spawn(move || {
        for n in 1..=pictures {
            shell.draw(&panel.surface, (640, 32), 0xff00_0000 | n);
            while shell.heard.frames < before + n {
                shell.wait();
            }
        }
    })
}

#[test]
fn a_client_that_draws_at_its_callbacks_is_late_for_none() {
    let (desk, shell, panel) = with_panel("640x480@60");
    let mut drawing = None;
    let cost = desk.cost(|| {
        drawing = Some(animate(shell, panel, 6));
        desk.advance(ms(120));
    });
    assert!(drawing.is_some_and(|drawing| drawing.is_finished()), "it still waits for a callback");
    assert_eq!((cost.commits(), cost.passes(), cost.missed(1, PANEL, ms(2)..ms(90))), (6, 6, 0));

    let (desk, shell, panel) = with_panel("640x480@60");
    animate(shell, panel, 60);
    let strip = desk.strip(1, Some((0, 0, 10, 10)), &[20, 70, 120]);
    // Three refreshes from one to the next.
    let first = strip.at(5, 5)[2];
    assert_eq!([strip.at(23, 5)[2], strip.at(41, 5)[2]], [first + 3, first + 6]);
}

/// It computes for 300 ms and answers at once by the clock, which stands still meanwhile.
#[test]
fn a_slow_machine_makes_no_picture_late() {
    let (desk, mut shell, panel) = with_panel("640x480@60");
    desk.control(&Command::Pointer { x: 10., y: 10. });
    std::thread::spawn(move || {
        while !shell.heard.pointer.iter().any(|event| matches!(event, wl_pointer::Event::Axis { .. })) {
            shell.wait();
        }
        let begin = Instant::now();
        while begin.elapsed() < ms(300) {}
        shell.fill(&panel, BLUE);
    });
    let latency = desk.latency(1, || desk.wheel(0., 1.), |picture| picture.at(10, 10) == [0x35, 0x84, 0xe4, 255]);
    assert_eq!(latency, 1);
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
    not_the_golden("popup", &right, &stale, "pixels are different");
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
    assert_eq!(asserting(&workspace), [""; 0]);
}

/// The profiles that are not for development and all the same compile something with debug assertions, by themselves,
/// through a profile they inherit from, or for one package. A build script never becomes part of what is shipped.
fn asserting(workspace: &str) -> Vec<String> {
    let workspace: toml::Table = workspace.parse().unwrap();
    let none = toml::Table::new();
    let profiles = workspace.get("profile").map_or(&none, |profiles| profiles.as_table().unwrap());
    let mut wrong = Vec::new();
    for name in profiles.keys().filter(|name| !matches!(name.as_str(), "dev" | "test")) {
        let mut chain = vec![name.as_str()];
        while let Some(from) = profiles.get(chain[chain.len() - 1]).and_then(|profile| profile.get("inherits")) {
            chain.push(from.as_str().unwrap());
        }
        let on = |of: &toml::Value| of.get("debug-assertions").and_then(toml::Value::as_bool);
        let set = chain.iter().filter_map(|profile| profiles.get(*profile)).collect::<Vec<_>>();
        let last = matches!(chain[chain.len() - 1], "dev" | "test");
        if set.iter().find_map(|profile| on(profile)).unwrap_or(last) {
            wrong.push(name.clone());
        }
        let packages = set.iter().filter_map(|profile| profile.get("package")?.as_table()).flatten();
        wrong.extend(packages.filter(|(_, of)| on(of) == Some(true)).map(|(package, _)| format!("{name}: {package}")));
    }
    wrong
}

#[test]
fn a_profile_with_debug_assertions_is_caught_however_it_gets_them() {
    let good = "[profile.dev]\ndebug-assertions = true\n[profile.release]\nlto = \"thin\"\n";
    let planted = |more: &str| asserting(&format!("{good}{more}"));
    assert_eq!(planted("[profile.dist]\ninherits = \"release\""), [""; 0]);
    assert_eq!(planted("[profile.dist]\ninherits = \"dev\"\ndebug-assertions = false"), [""; 0]);
    assert_eq!(planted("[profile.dist]\ninherits = \"dev\""), ["dist"]);
    assert_eq!(planted("[profile.a]\ninherits = \"b\"\n[profile.b]\ninherits = \"test\""), ["a", "b"]);
    assert_eq!(planted("[profile.bench]\ndebug-assertions = true"), ["bench"]);
    let package = "[profile.release.package.dwerg-comp]\ndebug-assertions = true\n";
    assert_eq!(planted(package), ["release: dwerg-comp"]);
    let inherited = format!("{package}[profile.dist]\ninherits = \"release\"");
    assert_eq!(planted(&inherited), ["dist: dwerg-comp", "release: dwerg-comp"]);
}

#[test]
fn bless_takes_tests_by_name_or_expression_and_nothing_else() {
    let takes = |filters: &[&str]| {
        let mut check = Process::new("just");
        check.arg("_tests-by-name").args(filters).current_dir(dwerg_test::root());
        check.output().unwrap().status.success()
    };
    assert!(takes(&["roles::"]));
    assert!(takes(&["wheel", "-E", "test(/strip|panel/)"]));
    for wrong in [&[][..], &[""], &[" "], &["--no-capture"], &["--"], &["wheel", "--run-ignored=all"], &["-E", ""]] {
        assert!(!takes(wrong), "{wrong:?}");
    }
    let bless = Process::new("just").args(["--show", "bless"]).current_dir(dwerg_test::root()).output().unwrap();
    assert!(String::from_utf8(bless.stdout).unwrap().contains("_tests-by-name \"$@\""));
}

/// The features `dwerg-comp` has when a package is built alone.
fn features_for(package: &str) -> Vec<String> {
    let output = Process::new(env!("CARGO"))
        .args(["tree", "--locked", "--offline", "--edges=normal", "--prefix=none", "--format={p}|{f}", "--package"])
        .arg(package)
        .current_dir(dwerg_test::root())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let tree = String::from_utf8(output.stdout).unwrap();
    let line = tree.lines().find(|line| line.starts_with("dwerg-comp ")).expect("it does not depend on dwerg-comp");
    let features = line.trim_end_matches(" (*)").rsplit_once('|').unwrap().1;
    features.split(',').filter(|feature| !feature.is_empty()).map(str::to_owned).collect()
}

#[test]
fn the_shipped_compositor_is_built_without_the_control_socket() {
    assert_eq!(features_for("dwerg"), [""; 0]);
    assert_eq!(features_for("dwerg-test"), ["test-control"]);
}
