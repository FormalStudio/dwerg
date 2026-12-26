//! The lock's process: it is started, ends in every state it can be in, hangs, and leaves.

use std::time::{Duration, Instant};

use dwerg_comp::{ClockKind, control::Command};
use dwerg_test::{Desk, DeskOptions, Report, golden, program};
use rustix::process::{Pid, Signal, kill_process};

use super::{A, ENTER, RED, is_black, tap};
use crate::windows::{
    app,
    client::{App, Window},
    ms, window_at,
};

const GREEN: [u8; 4] = [0x2e, 0xc2, 0x7e, 255];

pub(super) struct Locked {
    dir: tempfile::TempDir,
    pub(super) desk: Desk,
    pub(super) app: App,
    pub(super) windows: Vec<Window>,
}

impl Locked {
    /// Locks a desk with a red window on each display, whose lock does this.
    fn start(mode: &str) -> Self {
        let locked = Self::open(mode);
        locked.desk.control(&Command::AskLock);
        locked
    }

    /// The same before it is locked.
    pub(super) fn open(mode: &str) -> Self {
        Self::open_on(mode, ["640x480"; 2])
    }

    pub(super) fn open_on(mode: &str, outputs: [&str; 2]) -> Self {
        let desk = Desk::with(DeskOptions {
            outputs: outputs.map(Into::into).into(),
            clock: ClockKind::Virtual,
            shell: Vec::new(),
        });
        let mut app = app(&desk);
        let windows = [0., 640.].map(|x| window_at(&desk, &mut app, "secret", (x, 0.), (640, 480), RED)).into();
        desk.frame();
        Self::with(mode, desk, app, windows)
    }

    pub(super) fn with(mode: &str, desk: Desk, app: App, windows: Vec<Window>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let locked = Self { dir, desk, app, windows };
        locked.set(mode);
        let program = program("dwerg-lock").display().to_string();
        let dir = locked.dir.path().display().to_string();
        locked.desk.control(&Command::LockProgram(vec![program, dir]));
        locked
    }

    fn set(&self, mode: &str) {
        std::fs::write(self.dir.path().join("mode"), mode).unwrap();
    }

    fn starts(&self) -> usize {
        self.lines("starts")
    }

    fn lines(&self, file: &str) -> usize {
        std::fs::read_to_string(self.dir.path().join(file)).map_or(0, |text| text.lines().count())
    }

    /// Waits for what its process does now, at a time that stands still: it has only so long.
    pub(super) fn at_once(&self, what: &str, so: impl Fn(&Report) -> bool) -> Report {
        let begin = Instant::now();
        loop {
            let report = self.desk.report();
            if so(&report) {
                return report;
            }
            assert!(begin.elapsed() < Duration::from_secs(60), "never so: {what}. {report:#?}");
            std::thread::sleep(ms(5));
        }
    }

    /// Lets time pass until something is so, and sees to it that no frame on the way shows the window.
    pub(super) fn until(&self, what: &str, so: impl Fn(&Report) -> bool) -> Report {
        self.desk.until(what, |report| {
            if report.locked.1 {
                assert!(
                    [1, 2].iter().all(|output| self.desk.capture(*output).bounds([0xe0, 0x1b, 0x24, 255]).is_none())
                );
            }
            so(report)
        })
    }

    pub(super) fn is_green(&self) -> bool {
        [1, 2].iter().all(|output| self.desk.capture(*output).at(300, 200) == GREEN)
    }

    /// The user gets in after all.
    fn gets_in(&self) {
        self.until("the lock is there", |report| report.lock.is_some() && self.is_green());
        tap(&self.desk, ENTER);
        self.at_once("it is unlocked", |report| !report.locked.0);
        self.desk.advance(ms(1000));
        assert_eq!(self.desk.capture(1).at(300, 200), [0xe0, 0x1b, 0x24, 255]);
    }
}

fn signal(pid: Option<u32>, signal: Signal) {
    kill_process(Pid::from_raw(pid.unwrap() as i32).unwrap(), signal).unwrap();
}

#[test]
fn a_lock_shows_on_every_display_and_lets_the_user_in_again() {
    let locked = Locked::start("works");
    locked.gets_in();
    locked.at_once("its process has ended", |report| report.lock.is_none());
    assert_eq!(locked.starts(), 1, "and no other one is started");
    // A second time.
    locked.desk.control(&Command::AskLock);
    locked.desk.control(&Command::AskLock);
    locked.gets_in();
    assert_eq!(locked.starts(), 2);
}

#[test]
fn one_that_ends_before_or_after_it_connects_is_started_until_one_works() {
    for mode in ["early", "connected"] {
        let locked = Locked::start(mode);
        locked.until("it has been tried", |_| locked.starts() >= 4);
        assert!(locked.desk.report().locked.0, "{mode}");
        locked.set("works");
        locked.gets_in();
    }
}

#[test]
fn one_that_shows_nothing_is_ended_later_each_time() {
    let locked = Locked::start("silent");
    locked.desk.advance(ms(40));
    for (count, seconds) in [10, 20, 40].into_iter().enumerate() {
        let old = locked.at_once("it is there", |report| report.lock.is_some() && locked.starts() == count + 1).lock;
        locked.desk.advance(ms(seconds * 1000 - 500));
        assert_eq!(locked.desk.report().lock, old, "after {seconds}");
        if seconds == 40 {
            locked.set("works");
        }
        locked.desk.advance(ms(600));
        locked.until("it is gone", |report| report.lock != old);
    }
    locked.gets_in();
}

#[test]
fn a_killed_one_leaves_black_and_is_there_again() {
    let locked = Locked::start("works");
    for _ in 0..3 {
        let old = locked.until("it shows", |_| locked.is_green()).lock;
        signal(old, Signal::KILL);
        locked.until("it is gone", |report| report.lock != old);
        locked.until("another one is there", |report| report.lock.is_some() && report.lock != old);
    }
    locked.gets_in();
}

#[test]
fn one_that_leaves_a_display_black_is_replaced() {
    let locked = Locked::start("half");
    locked.desk.advance(ms(40));
    let first = locked.at_once("it is there", |report| report.lock.is_some() && report.surfaces.len() == 1).lock;
    locked.desk.advance(ms(9500));
    assert_eq!(locked.desk.report().lock, first);
    locked.set("works");
    locked.desk.advance(ms(600));
    let second = locked.until("it is on both", |report| report.lock != first && locked.is_green()).lock;
    locked.desk.advance(ms(60_000));
    assert_eq!(locked.desk.report().lock, second, "one that is whole stays");
    // This one does nothing about a display that comes.
    locked.desk.control(&Command::Connect { output: "640x480".into() });
    locked.desk.advance(ms(19_000));
    assert_eq!(locked.desk.report().lock, second);
    locked.desk.advance(ms(1100));
    locked.until("it is on the third", |report| report.lock != second && locked.desk.capture(3).at(300, 200) == GREEN);
    locked.gets_in();
}

#[test]
fn another_process_has_what_is_left_of_the_wait() {
    let locked = Locked::start("wrong");
    let old = locked.until("it shows", |_| locked.is_green()).lock;
    for count in 1..=5 {
        tap(&locked.desk, A);
        locked.at_once("it was wrong", |_| locked.lines("keys") == count);
    }
    locked.desk.advance(ms(4000));
    signal(old, Signal::KILL);
    locked.until("another one is there", |report| report.lock.is_some_and(|pid| Some(pid) != old));
    locked.at_once("it knows", |_| locked.lines("waits") == 2);
    let waits = std::fs::read_to_string(locked.dir.path().join("waits")).unwrap();
    let waits: Vec<u64> = waits.lines().map(|wait| wait.parse().unwrap()).collect();
    assert_eq!(waits[0], 0);
    assert!((5000..=6000).contains(&waits[1]), "{waits:?}");
    locked.gets_in();
}

#[test]
fn black_is_seen_before_its_process_is_started() {
    let locked = Locked::start("works");
    assert_eq!((locked.desk.report().lock, locked.desk.report().locked), (None, (true, false)));
    locked.until("it is started", |report| {
        assert!(report.locked.1 || report.lock.is_none());
        report.lock.is_some()
    });
    locked.gets_in();
}

/// An update puts another one in its place, which may not know what this compositor speaks, or nothing for a moment.
#[test]
fn the_program_is_the_one_from_when_the_session_began() {
    let locked = Locked::start("works");
    locked.gets_in();
    let folder = tempfile::tempdir_in(program("dwerg-lock").parent().unwrap()).unwrap();
    let ours = folder.path().join("lock");
    std::fs::hard_link(program("dwerg-lock"), &ours).unwrap();
    let dir = locked.dir.path().display().to_string();
    locked.desk.control(&Command::LockProgram(vec![ours.display().to_string(), dir]));
    std::fs::remove_file(&ours).unwrap();
    std::fs::write(&ours, "no program").unwrap();
    for _ in 0..2 {
        locked.desk.control(&Command::AskLock);
        locked.gets_in();
    }
}

/// It goes on asking to unlock, which gives it no more time.
#[test]
fn one_that_stays_is_ended_after_two_seconds() {
    let locked = Locked::start("stays");
    locked.until("it shows", |_| locked.is_green());
    tap(&locked.desk, ENTER);
    let old = locked.at_once("it is unlocked", |report| !report.locked.0).lock;
    for _ in 0..19 {
        locked.desk.advance(ms(100));
        std::thread::sleep(ms(60));
        assert_eq!(locked.desk.report().lock, old);
    }
    locked.desk.advance(ms(200));
    locked.at_once("it is ended", |report| report.lock.is_none());
}

#[test]
fn many_ends_are_told_of_and_do_not_keep_the_machine_busy() {
    let locked = Locked::start("early");
    locked.until("it has ended often", |_| locked.starts() >= 3);
    locked.until("something is said", |_| !is_black(&locked.desk.capture(1)));
    locked.desk.advance(ms(1000));
    let before = locked.starts();
    golden!("lock", "stopped", locked.desk.capture(1));
    locked.desk.advance(ms(5000));
    let more = locked.starts() - before;
    assert!((2..=6).contains(&more), "{more} starts in five seconds");
}

#[test]
fn one_that_is_stopped_is_replaced_once_somebody_types() {
    let locked = Locked::start("works");
    let old = locked.until("it shows", |_| locked.is_green()).lock;
    locked.desk.advance(ms(500));
    tap(&locked.desk, A);
    locked.at_once("it has answered", |_| locked.lines("keys") == 1);
    locked.desk.advance(ms(20_000));
    assert_eq!(locked.desk.report().lock, old, "it answers, and so it stays");
    signal(old, Signal::STOP);
    locked.desk.advance(ms(20_000));
    assert_eq!(locked.desk.report().lock, old, "nobody is asked at rest");
    tap(&locked.desk, A);
    locked.desk.advance(ms(5100));
    locked.until("there is another", |report| report.lock.is_some() && report.lock != old);
    locked.gets_in();
}

#[test]
fn one_that_stays_after_the_lock_shows_nothing_and_is_ended() {
    let locked = Locked::start("stays");
    locked.until("it shows", |_| locked.is_green());
    tap(&locked.desk, ENTER);
    let old = locked.at_once("it is unlocked", |report| !report.locked.0).lock;
    assert!(old.is_some());
    for _ in 0..20 {
        locked.desk.control(&Command::Pointer { x: 1., y: 1. });
        std::thread::sleep(ms(20));
        let report = locked.desk.report();
        assert!(report.surfaces.is_empty(), "{:?}", report.surfaces);
    }
    // It asks to unlock all the time, and is not the lock any more when there is another one.
    locked.desk.frame();
    locked.set("works");
    locked.desk.control(&Command::AskLock);
    locked.until("the new one shows", |report| report.lock.is_some() && report.lock != old && locked.is_green());
    std::thread::sleep(ms(200));
    assert!(locked.desk.report().locked.0);
    locked.gets_in();
}

#[test]
fn without_a_program_nothing_is_locked() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::AskLock);
    assert_eq!(desk.report().locked, (false, false));
    desk.control(&Command::LockProgram(vec!["/nowhere/at/all".into()]));
    desk.control(&Command::AskLock);
    desk.advance(ms(5000));
    assert_eq!(desk.report().locked, (true, true), "one that is only not there now can come");
}
