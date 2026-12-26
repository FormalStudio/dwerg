//! The shell's process ends, and there is another one.

use std::{os::unix::fs::PermissionsExt, process::Command as Process, time::Instant};

use dwerg_comp::ClockKind;
use dwerg_protocol::client::dwerg_desktop_v1::End;
use dwerg_test::{Desk, DeskOptions, Report, golden, program};

use super::rest;
use crate::{
    costs::{self, Real},
    windows::{ms, shell},
};

const WITHOUT: &str = "--no-plugins";

/// The fixture as a shell, behind a script that takes the flag it does not know and writes down each start.
fn start(dir: &std::path::Path) -> Desk {
    let script = dir.join("shell");
    let (starts, fixture) = (dir.join("starts"), program("examples/fixture"));
    let text = format!("#!/bin/sh\necho \"$$ $*\" >> '{}'\nexec '{}'\n", starts.display(), fixture.display());
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    Desk::with(DeskOptions {
        outputs: vec!["640x480".into()],
        clock: ClockKind::Virtual,
        shell: vec![script.into(), "--given".into()],
    })
}

fn starts(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("starts")).unwrap().lines().map(ToString::to_string).collect()
}

/// Its panel has a picture.
fn drawn(report: &Report) -> bool {
    report.shell.is_some() && report.surfaces.iter().any(|surface| surface.picture == Some((640, 32)))
}

/// Ends the shell the hard way, and waits for another one.
fn kill(desk: &Desk) -> u32 {
    let old = desk.until("there is a shell", drawn).shell.unwrap();
    assert!(Process::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    let is_new = |report: &Report| report.shell.is_some_and(|pid| pid != old) && drawn(report);
    desk.until("the shell is back", is_new).shell.unwrap()
}

/// The session's end takes the shell as well, and a new one would only be in its way.
#[test]
fn no_shell_starts_while_the_session_ends() {
    let end = |desk: &Desk| {
        let mut asks = shell(desk);
        asks.shell.as_ref().unwrap().get_desktop(&asks.handle, ()).end_session(End::LogOut);
        asks.sync();
    };
    for ended_before in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = start(dir.path());
        // The next one after these is not started at once.
        for _ in 0..3 {
            kill(&desk);
        }
        let last = desk.until("there is a shell", drawn).shell.unwrap();
        if !ended_before {
            end(&desk);
        }
        assert!(Process::new("kill").args(["-9", &last.to_string()]).status().unwrap().success());
        desk.until("it is gone", |report| report.shell.is_none());
        if ended_before {
            end(&desk);
        }
        desk.advance(ms(9000));
        assert!(desk.is_alive());
        assert_eq!((desk.report().shell, starts(dir.path()).len()), (None, 4), "{ended_before}");
    }
}

#[test]
fn a_killed_shell_is_back_with_its_panel() {
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    desk.until("there is a shell", drawn);
    desk.frame();
    let before = desk.capture(1);
    let new = kill(&desk);
    rest(&desk);
    assert!(desk.capture(1) == before, "the panel is the same");
    let starts = starts(dir.path());
    assert_eq!((starts.len(), starts[1].as_str()), (2, format!("{new} --given").as_str()));
}

#[test]
fn the_third_end_in_a_minute_takes_the_plugins_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    // Two, a minute of peace, and two more are not three.
    for wait in [1, 61_000, 1, 1] {
        kill(&desk);
        desk.advance(ms(wait));
    }
    assert!(starts(dir.path()).iter().all(|start| !start.contains(WITHOUT)));
    let before = desk.capture(1);
    kill(&desk);
    assert!(starts(dir.path())[5].ends_with(&format!("--given {WITHOUT}")));
    // The words come from the worker.
    let begin = Instant::now();
    while desk.capture(1) == before {
        assert!(begin.elapsed() < ms(30_000), "nothing is said");
        desk.advance(ms(16));
    }
    rest(&desk);
    golden!("desktop", "without-plugins", desk.capture(1));
    desk.advance(ms(12_000));
    assert!(desk.capture(1) == before, "it goes again");

    // It stays that way, and one that ends at once does not keep the machine busy.
    let old = desk.report().shell.unwrap();
    assert!(Process::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    desk.until("it is gone", |report| report.shell.is_none());
    desk.advance(ms(4900));
    assert_eq!(starts(dir.path()).len(), 6);
    desk.advance(ms(200));
    desk.until("it is back", drawn);
    assert!(starts(dir.path())[6].contains(WITHOUT));
}

/// Puts a `systemd-run` where the compositor finds it, and a systemd beside it.
pub fn systemd_run(desk: &Desk, text: &str) {
    std::fs::create_dir_all(desk.dir().join("systemd/private")).unwrap();
    std::fs::create_dir_all(desk.dir().join("bin")).unwrap();
    let file = desk.dir().join("bin/systemd-run");
    // Another process of the test's may be between fork and exec with the file open.
    let new = file.with_extension("new");
    std::fs::write(&new, text).unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(new, file).unwrap();
}

/// The options end with `--`, and the program comes after that.
const GIVES: &str = "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift\n";

/// A systemd that gives no scope costs a line in the log and not the shell.
#[test]
fn a_shell_without_a_scope_runs_all_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    desk.until("there is a shell", drawn);
    systemd_run(&desk, "#!/bin/sh\nexit 1\n");
    for _ in 0..2 {
        kill(&desk);
        desk.advance(ms(1));
    }
    let starts = starts(dir.path());
    assert_eq!(starts.len(), 3);
    assert!(!starts[2].contains(WITHOUT), "a refusal is no crash");
    assert_eq!(desk.log().matches("no scope of its own").count(), 1);
}

/// It ends as `systemd-run` does without a scope, and as soon.
#[test]
fn a_shell_that_fails_at_once_in_its_scope_is_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    desk.until("there is a shell", drawn);
    let fails = dir.path().join("fails");
    std::fs::write(&fails, "").unwrap();
    let text =
        format!("{GIVES}if [ -e '{}' ]; then set -- \"$1\" \"$2\" \"$3\" false; fi\nexec \"$@\"\n", fails.display());
    systemd_run(&desk, &text);
    let old = desk.report().shell.unwrap();
    assert!(Process::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    // The third end takes the plugins, and the fourth start waits.
    let begin = Instant::now();
    while !desk.log().contains("third time in a minute") {
        assert!(begin.elapsed() < ms(30_000), "{}", desk.log());
        desk.advance(ms(1));
    }
    assert!(!desk.log().contains("no scope of its own"));
    std::fs::remove_file(&fails).unwrap();
    desk.advance(ms(6000));
    desk.until("it is back", drawn);
    assert!(starts(dir.path())[1].contains(WITHOUT));
}

/// Its manager hangs, and it would wait for that much longer than anyone does for a desktop.
#[test]
fn a_systemd_that_does_not_answer_costs_one_wait_and_no_crash() {
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    let old = desk.until("there is a shell", drawn).shell.unwrap();
    systemd_run(&desk, "#!/bin/sh\nexec sleep 1000\n");
    assert!(Process::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    let waits = |report: &Report| report.shell.is_some_and(|pid| pid != old);
    let waiting = desk.until("systemd is asked", waits).shell;
    desk.advance(ms(9900));
    assert_eq!(desk.report().shell, waiting);
    desk.advance(ms(200));
    desk.until("the shell is back", |report| report.shell != waiting && drawn(report));
    // With the wait these would be three.
    kill(&desk);
    let starts = starts(dir.path());
    assert_eq!(starts.len(), 3);
    assert!(starts.iter().all(|start| !start.contains(WITHOUT)), "{starts:?}");
    assert_eq!(desk.log().matches("no scope of its own").count(), 1);
}

/// What systemd took is not taken from the shell's own time.
#[test]
fn the_shell_has_its_whole_time_after_a_slow_systemd() {
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    let old = desk.until("there is a shell", drawn).shell.unwrap();
    let (slow, runs) = (dir.path().join("slow"), dir.path().join("runs"));
    std::fs::write(&slow, "").unwrap();
    // The shell in the scope hangs.
    let text = format!(
        "{GIVES}while [ -e '{}' ]; do sleep 0.01; done\nexec \"$1\" \"$2\" \"$3\" sh -c 'echo > \"{}\"; exec sleep 1000'\n",
        slow.display(),
        runs.display()
    );
    systemd_run(&desk, &text);
    assert!(Process::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    let waits = |report: &Report| report.shell.is_some_and(|pid| pid != old);
    let slow_one = desk.until("systemd is asked", waits).shell;
    desk.advance(ms(8000));
    std::fs::remove_file(&slow).unwrap();
    desk.until("it runs", |_| runs.exists());
    desk.advance(ms(9900));
    assert_eq!(desk.report().shell, slow_one, "it has had 9.9 s");
    desk.advance(ms(200));
    desk.until("it is ended", |report| report.shell != slow_one);
    assert!(!desk.log().contains("no scope of its own"), "that is a crash");
}

/// What a start leaves open would be in the shell for as long as it runs.
#[test]
fn a_shell_has_one_socket_also_when_systemd_run_is_missing() {
    let sockets = |desk: &Desk| {
        let pid = desk.report().shell.unwrap();
        let files = std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap();
        let of = |file: std::io::Result<std::fs::DirEntry>| std::fs::read_link(file.ok()?.path()).ok();
        files.filter_map(of).filter(|to| to.to_string_lossy().starts_with("socket:")).count()
    };
    let dir = tempfile::tempdir().unwrap();
    let desk = start(dir.path());
    desk.until("there is a shell", drawn);
    let before = sockets(&desk);
    systemd_run(&desk, &format!("{GIVES}exec \"$@\"\n"));
    kill(&desk);
    assert_eq!(sockets(&desk), before, "in a scope");
    // It is there, and cannot be started.
    systemd_run(&desk, "#!/nowhere/sh\n");
    kill(&desk);
    assert!(desk.log().contains("no scope of its own"));
    assert_eq!(sockets(&desk), before, "without one");
}

#[test]
fn a_shell_that_never_connects_is_ended_and_started_again() {
    let dir = tempfile::tempdir().unwrap();
    let hangs = dir.path().join("hangs");
    std::fs::write(&hangs, "").unwrap();
    let script = dir.path().join("fixture-or-not");
    let fixture = program("examples/fixture");
    let text = format!("#!/bin/sh\n[ -e '{}' ] && exec sleep 1000\nexec '{}'\n", hangs.display(), fixture.display());
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let desk = Desk::with(DeskOptions {
        outputs: vec!["640x480".into()],
        clock: ClockKind::Virtual,
        shell: vec![script.into()],
    });
    let first = desk.report().shell.unwrap();
    desk.advance(ms(9900));
    assert_eq!(desk.report().shell, Some(first));
    std::fs::remove_file(&hangs).unwrap();
    desk.advance(ms(200));
    let is_new = |report: &Report| report.shell.is_some_and(|pid| pid != first) && drawn(report);
    let second = desk.until("another one is there", is_new).shell;
    // That one has connected, and nobody asks again.
    desk.advance(ms(30_000));
    assert_eq!(desk.report().shell, second);
}

/// The shell that is shipped, which has to know the argument.
#[test]
fn the_real_shell_comes_back_without_plugins_and_a_refused_scope_is_no_crash() {
    let Real { desk, shell, folder: _folder } = costs::start(&[]);
    let kill = |old: u32| {
        assert!(Process::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
        let is_new = |report: &Report| report.shell.is_some_and(|pid| pid != old) && costs::drawn(report);
        let new = desk.until("the shell is back", is_new).shell.unwrap();
        let command = std::fs::read(format!("/proc/{new}/cmdline")).unwrap();
        (new, String::from_utf8(command).unwrap().contains(WITHOUT))
    };
    systemd_run(&desk, "#!/bin/sh\nexit 1\n");
    let (second, plain) = kill(shell);
    assert!(!plain);
    assert!(desk.log().contains("no scope of its own"));
    let (third, plain) = kill(second);
    assert!(!plain, "two ends and a refusal are not three ends");
    let (_, plain) = kill(third);
    assert!(plain);
}
