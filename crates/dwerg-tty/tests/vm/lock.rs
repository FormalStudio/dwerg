//! The lock on displays of the kernel's, and with the logind that is there.

use std::{fs, thread::sleep, time::Duration};

use dwerg_comp::control::Command;
use dwerg_test::Client;

use crate::{
    hands::{ALT, CTRL, F6, plugged, press},
    power::pipes,
    seat::{Flips, OTHER, OURS, Seat, run, switch, terminal, until},
    uinput::Device,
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
        sleep(Duration::from_millis(500));
        let flips = Flips::trace();
        seat.act(&Command::Lock(true));
        until("the lock is seen", || seat.report().locked.1.then_some(()));
        assert!(!flips.take().is_empty(), "the kernel showed nothing new, {time}");
        // One that was off is counted again once it has a new one.
        seat.act(&Command::Power { output: 1, on: false });
        until("it is dark", || (!pipes(&card).contains(&true)).then_some(()));
        seat.act(&Command::Power { output: 1, on: true });
        until("the lock is seen again", || (pipes(&card).contains(&true) && seat.report().locked.1).then_some(()));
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
        sleep(Duration::from_millis(500));
        assert!(seat.report().locked.0);
        seat.act(&Command::Lock(false));
        until("logind knows that it is over", || (hint() == "no").then_some(()));
    }
    // Whoever goes back to a session waits for that before anything of it is seen.
    switch(OTHER);
    run("loginctl", &["lock-session", session]);
    until("logind knows while another session is seen", || (hint() == "yes").then_some(()));
    assert_eq!(seat.report().locked, (true, false));
    switch(OURS);
    until("the lock is seen", || (seat.report().locked == (true, true)).then_some(()));
}

/// What a driver does not show it may still show once it has set the mode.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_display_that_takes_no_frame_of_the_lock_is_off_until_it_does() {
    let card = Card::new(1, &[]);
    let seat = Seat::start_with(&card, "", &["DWERG_TROUBLE=frames=bad-frames"], &[]);
    seat.lit(1);
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("secret", SIZE, 0xffe0_1b24);
    app.commit(&window.surface, SIZE, 0xffe0_1b24);
    app.sync();
    for _ in 0..3 {
        sleep(Duration::from_millis(300));
        fs::write(seat.file("bad-frames"), "").unwrap();
        seat.act(&Command::Lock(true));
        sleep(Duration::from_millis(500));
        assert_eq!((seat.report().locked, pipes(&card)), ((true, false), vec![true]));
        // The kernel has it off a moment before the compositor hears of that.
        until("it is off, and counts as hidden", || {
            (pipes(&card) == [false] && seat.report().locked == (true, true)).then_some(())
        });
        until("it is on again, with the lock", || (pipes(&card) == [true] && seat.report().locked.1).then_some(()));
        assert!(!seat.file("bad-frames").exists());
        seat.act(&Command::Lock(false));
    }
}

/// Nobody is without a way out of a lock that is of no use, and the session is as locked afterwards.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_keys_of_the_terminals_work_while_the_session_is_locked() {
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Command::LockProgram(vec!["sleep".into(), "1000".into()]));
    seat.act(&Command::Lock(true));
    until("the lock is seen", || seat.report().locked.1.then_some(()));
    for _ in 0..2 {
        until("the keys lead to the other terminal", || {
            for (key, down) in [(CTRL, true), (ALT, true), (F6, true), (F6, false), (ALT, false), (CTRL, false)] {
                press(&mut keyboard, key, down);
            }
            sleep(Duration::from_millis(100));
            (terminal() == OTHER).then_some(())
        });
        // libseat tells nothing of a seat that is lost and back before it was heard of.
        sleep(Duration::from_secs(1));
        assert!(seat.report().locked.0);
        switch(OURS);
        until("the lock is seen again", || (seat.report().locked == (true, true)).then_some(()));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_session_is_not_called_hidden_while_its_last_picture_may_be_seen() {
    let card = Card::new(2, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(2);
    seat.act(&Command::LockProgram(vec!["sleep".into(), "1000".into()]));
    switch(OTHER);
    seat.act(&Command::Lock(true));
    sleep(Duration::from_secs(1));
    assert_eq!(seat.report().locked, (true, false), "the other session may have drawn nothing yet");
    switch(OURS);
    until("the lock is seen", || seat.report().locked.1.then_some(()));

    for _ in 0..5 {
        seat.act(&Command::Lock(false));
        card.plug(1, false);
        until("the display is gone", || (seat.report().outputs.len() == 1).then_some(()));
        seat.act(&Command::Lock(true));
        until("the lock is seen on what is left", || seat.report().locked.1.then_some(()));
        assert_eq!(pipes(&card).iter().filter(|on| **on).count(), 1, "the other pipe still has a picture");
        card.plug(1, true);
        seat.lit(2);
    }
}
