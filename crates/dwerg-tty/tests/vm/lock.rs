//! The lock on displays of the kernel's, and with the logind that is there.

use std::fs;

use dwerg_comp::control::Command;
use dwerg_test::Client;

use crate::{
    seat::{Flips, Seat, run, until},
    vkms::Card,
};

const SIZE: (i32, i32) = (1280, 720);
const BLACK: u32 = 0xff00_0000;

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_black_screen_shows_the_lock_only_with_a_frame_of_its_own() {
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, &format!("{}=1280x720@60", card.connectors()[0]));
    seat.lit(1);
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("black", SIZE, BLACK);
    window.toplevel.set_fullscreen(None);
    app.acknowledge(&window);
    app.commit(&window.surface, SIZE, BLACK);
    app.sync();
    for time in 0..5 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let flips = Flips::trace();
        seat.act(&Command::Lock(true));
        until("the lock is seen", || seat.report().locked.1.then_some(()));
        assert!(!flips.take().is_empty(), "the kernel showed nothing new, {time}");
        seat.act(&Command::Lock(false));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn logind_locks_the_session_and_hears_of_it_but_can_not_unlock_it() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    // It never shows anything, and the session is locked all the same.
    seat.act(&Command::LockProgram(vec!["sleep".into(), "1000".into()]));
    let environment = fs::read(format!("/proc/{}/environ", Seat::pid().unwrap())).unwrap();
    let environment = String::from_utf8_lossy(&environment).into_owned();
    let session = environment.split('\0').find_map(|line| line.strip_prefix("XDG_SESSION_ID=")).unwrap();
    let hint = || run("loginctl", &["show-session", session, "--value", "-p", "LockedHint"]).trim().to_owned();
    assert_eq!(hint(), "no");
    for _ in 0..2 {
        run("loginctl", &["lock-session", session]);
        until("it is locked", || (seat.report().locked == (true, true)).then_some(()));
        until("logind knows", || (hint() == "yes").then_some(()));
        run("loginctl", &["unlock-session", session]);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(seat.report().locked.0);
        seat.act(&Command::Lock(false));
        until("logind knows that it is over", || (hint() == "no").then_some(()));
    }
}
