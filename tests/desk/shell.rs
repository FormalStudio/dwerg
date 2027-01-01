//! A GPUI shell that the compositor starts itself: `crates/dwerg-shell/examples/fixture.rs`, with a panel on every output and
//! a popup.

use std::time::{Duration, Instant};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Client, Desk, DeskOptions, Report, Role, ScriptedClient, budget, golden, probe, program};

/// Longer than a shell has to answer.
const HANGS: Duration = Duration::from_secs(6);
/// What a shell has to come to the desktop's own protocol.
const STARTS: Duration = Duration::from_secs(10);
/// `BTN_LEFT`.
const LEFT: u32 = 0x110;
/// Longer than a popup takes to open.
const OPENING: Duration = Duration::from_millis(500);

fn start(clock: ClockKind) -> Desk {
    let desk = Desk::with(DeskOptions {
        outputs: vec!["640x480@60".into(), "1280x960@60*2+notch=200x64".into()],
        clock,
        shell: vec![program("examples/fixture").into()],
    });
    desk.control(&Command::Settings { toml: "bar.displays = \"all\"".into() });
    desk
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
    desk.advance(OPENING);
    golden!("core", "shell-1x", desk.capture(1));

    toggle();
    desk.control(&Command::Pointer { x: 900., y: 300. });
    toggle();
    desk.until("the popup is sharp on the other output", |r| popup(r) == Some((2, (600, 400))));
    desk.advance(OPENING);
    golden!("core", "shell-2x", desk.capture(2));
}

#[test]
fn neither_process_wakes_up_at_rest() {
    let desk = start(ClockKind::Real);
    let report = desk.until("everything is drawn", drawn);
    let shell = report.shell.unwrap();
    let of = |pid| {
        let woken = probe::wakeups(&[pid]);
        println!("{pid}: {woken:?}");
        woken.values().sum::<u64>() as u32
    };
    let compositor = desk.pid();
    let (compositor, shell) = std::thread::scope(|both| {
        let compositor = both.spawn(|| of(compositor));
        (compositor.join().unwrap(), of(shell))
    });
    budget!("core", "compositor-wakeups", compositor);
    budget!("core", "shell-wakeups", shell);
}

/// The compositor moves it, so the shell draws once for each motion and not for its steps.
#[test]
fn a_shell_commits_once_when_a_popup_opens_and_once_when_it_closes() {
    let desk = start(ClockKind::Virtual);
    desk.control(&Command::Pointer { x: 320., y: 300. });
    desk.until("everything is drawn", |r| drawn(r) && popup(r) == Some((1, (300, 200))));
    desk.advance(OPENING);
    let motion = || {
        let cost = desk.cost(|| {
            desk.control(&Command::Toggle { name: "quick-settings".into() });
            desk.advance(OPENING);
        });
        assert!(cost.frames.iter().filter(|frame| frame.changed).count() > 5, "nothing moved");
        println!("{:?}", cost.commits);
        cost.commits()
    };
    let (opens, closes) = (motion(), motion());
    budget!("core", "shell-commits-for-a-motion", opens.max(closes));
}

#[test]
fn the_panels_stay_when_the_shell_is_killed() {
    let desk = start(ClockKind::Virtual);
    let shell = desk.until("everything is drawn", drawn).shell.unwrap();
    desk.frame();
    let before = [desk.capture(1), desk.capture(2)];
    std::process::Command::new("kill").args(["-9", &shell.to_string()]).status().unwrap();
    // There is another one at once, whose panels take longer.
    desk.until("the shell is gone", |r| r.shell != Some(shell));
    desk.frame();
    assert!([desk.capture(1), desk.capture(2)] == before);
}

/// A popup is 6 px under what the panel keeps free.
#[test]
fn a_panel_gives_its_edge_back_unless_its_shell_died() {
    const BLUE: [u8; 4] = [0x35, 0x84, 0xe4, 255];
    let desk = Desk::start(&["640x480"]);
    let popup_is_at = |shell: &mut ScriptedClient, y: u32| {
        let popup = shell.surface(Role::Popup, "calendar", None, (300, 200));
        shell.fill(&popup, 0xff35_84e4);
        popup.role.open();
        popup.surface.commit();
        shell.sync();
        desk.advance(Duration::from_millis(500));
        let picture = desk.capture(1);
        assert_eq!((picture.at(320, y - 1) == BLUE, picture.at(320, y)), (false, BLUE));
        popup.role.destroy();
        popup.surface.destroy();
        shell.sync();
    };
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    popup_is_at(&mut shell, 38);
    panel.surface.attach(None, 0, 0);
    panel.surface.commit();
    popup_is_at(&mut shell, 6);

    shell.fill(&panel, 0xff00_0000);
    popup_is_at(&mut shell, 38);
    drop(shell);
    desk.until("the shell is gone", |r| r.surfaces.is_empty());
    popup_is_at(&mut desk.connect_as(Client::Shell), 38);
}

/// Presses on the middle of the first panel.
fn press_the_panel(desk: &Desk) {
    desk.control(&Command::Pointer { x: 320., y: 16. });
    for pressed in [true, false] {
        desk.control(&Command::Button { code: LEFT, pressed });
    }
}

#[test]
fn a_shell_that_hangs_is_replaced_once_it_is_used() {
    let desk = start(ClockKind::Real);
    let shell = desk.until("everything is drawn", drawn).shell.unwrap();
    std::process::Command::new("kill").args(["-STOP", &shell.to_string()]).status().unwrap();
    std::thread::sleep(HANGS);
    assert_eq!(desk.report().shell, Some(shell), "it was asked at rest");
    press_the_panel(&desk);
    let used = Instant::now();
    desk.until("there is another shell", |r| r.shell.is_some_and(|pid| pid != shell) && drawn(r));
    println!("replaced after {:?}", used.elapsed());
}

#[test]
fn a_shell_that_still_starts_has_the_time_it_takes() {
    let begin = Instant::now();
    let desk = Desk::with(DeskOptions {
        outputs: vec!["640x480@60".into()],
        clock: ClockKind::Real,
        shell: vec!["sleep".into(), "1000".into()],
    });
    let shell = desk.until("it runs", |r| r.shell.is_some()).shell;
    // It stands for the program above, and answers nothing.
    let mut starts = desk.connect_as_a_shell_that_starts();
    starts.window("a", (400, 300), 0xff00_ff00);
    desk.until("it has a window", |r| r.windows.len() == 1);
    desk.control(&Command::Pointer { x: 320., y: 240. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.until("it is ended", |r| r.shell != shell);
    assert!(begin.elapsed() >= STARTS, "after {:?}", begin.elapsed());
}

#[test]
fn a_shell_that_answers_stays() {
    let desk = start(ClockKind::Real);
    let shell = desk.until("everything is drawn", drawn).shell;
    press_the_panel(&desk);
    std::thread::sleep(HANGS);
    assert_eq!(desk.report().shell, shell);
}

/// Another session can have the displays before this one has drawn on any.
#[test]
fn the_shell_stays_without_a_display_and_has_a_panel_on_the_next() {
    let shell = vec![program("dwerg-shell").into()];
    let desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock: ClockKind::Real, shell });
    let panel = |report: &Report| {
        let is_there = report.surfaces.iter().any(|s| s.role == u32::from(Role::Panel) && s.picture.is_some());
        report.shell.filter(|_| is_there)
    };
    let first = desk.until("it has a panel", |report| panel(report).is_some()).shell.unwrap();
    desk.control(&Command::Disconnect { output: 1 });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(desk.report().shell, Some(first), "it ended with its panel");

    std::process::Command::new("kill").args(["-9", &first.to_string()]).status().unwrap();
    let begun = desk.until("there is another", |report| report.shell.is_some_and(|shell| shell != first)).shell;
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(desk.report().shell, begun, "it ended without a panel");
    desk.control(&Command::Connect { output: "640x480".into() });
    desk.until("the display has a panel", |report| panel(report) == begun);
}

#[test]
fn shell_at_logout() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static ENDS: AtomicBool = AtomicBool::new(false);
    extern "C" fn end(_: libc::c_int) {
        ENDS.store(true, Ordering::Relaxed);
    }

    let Ok(mode) = std::env::var("DWERG_TEST_SHELL_EXIT") else { return };
    // SAFETY: this process runs only this test, and the handler only stores into a static atomic.
    unsafe { libc::signal(libc::SIGTERM, end as *const () as libc::sighandler_t) };
    let mut shell = ScriptedClient::new(wayland_client::Connection::connect_to_env().unwrap());
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    shell.sync();
    let begin = Instant::now();
    while !ENDS.load(Ordering::Relaxed) {
        assert!(begin.elapsed() < STARTS);
        std::thread::sleep(Duration::from_millis(2));
    }
    shell.sync();
    eprintln!("Wayland answered after SIGTERM");
    if mode == "hang" {
        std::thread::sleep(HANGS);
    }
}

#[test]
fn logout_serves_the_shell_until_it_exits_or_ignores_the_request() {
    for mode in ["leave", "hang"] {
        let shell = vec![
            "env".into(),
            format!("DWERG_TEST_SHELL_EXIT={mode}").into(),
            std::env::current_exe().unwrap().into_os_string(),
            "--exact".into(),
            "shell::shell_at_logout".into(),
            "--nocapture".into(),
        ];
        let mut desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock: ClockKind::Real, shell });
        desk.until("the shell is ready", |r| r.surfaces.iter().any(|s| s.picture.is_some()));
        desk.control(&Command::Lock(true));
        let begin = Instant::now();
        desk.control(&Command::Terminate);
        assert!(desk.ends());
        assert!(begin.elapsed() < Duration::from_secs(3));
        let log = desk.log();
        assert_eq!(log.matches("Wayland answered after SIGTERM").count(), 1, "{log}");
        assert_eq!(log.contains("the shell did not leave"), mode == "hang", "{log}");
        assert!(!log.contains("the shell ended"), "{log}");
    }
}

#[test]
fn a_shell_that_exits_during_logout_is_not_a_crash() {
    let mut desk = start(ClockKind::Virtual);
    let shell = desk.until("the panels are ready", drawn).shell.unwrap();
    desk.control(&Command::Terminate);
    std::process::Command::new("kill").arg(shell.to_string()).status().unwrap();
    let begin = Instant::now();
    while desk.report().shell.is_some() {
        assert!(begin.elapsed() < STARTS);
        std::thread::yield_now();
    }
    assert!(desk.ends_within(Duration::from_secs(3)));
    let log = desk.log();
    assert!(!log.contains("the shell ended"), "{log}");
}
