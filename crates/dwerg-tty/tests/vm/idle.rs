//! Displays that go off since nobody is there, by what the kernel says of them, and a gamepad that says somebody is.

use std::time::{Duration, Instant};

use dwerg_comp::control::Command as Do;
use dwerg_test::Client;

use crate::{
    power::pipes,
    seat::{Seat, run, until},
    uinput::{Device, KEY, STEP},
    vkms::Card,
};

/// Marks the display as an OLED, with these lines under `[power]`.
fn oled(seat: &Seat, card: &Card, power: &str) {
    let toml = format!("[[display]]\nconnector = \"{}\"\noled = true\n[power]\n{power}\n", card.connectors()[0]);
    seat.act(&Do::Settings { toml });
}

fn tap(device: &mut Device, key: u16) {
    device.begin();
    [1, 0].into_iter().for_each(|down| device.say(&[(KEY, key, down)], STEP));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn an_oled_that_nobody_looks_at_has_no_pipe_until_a_key_is_pressed() {
    let card = Card::new(1, &[]);
    let mut keyboard = Device::keyboard("Test Keyboard");
    run("udevadm", &["settle"]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    oled(&seat, &card, "screensaver = 2\nscreen-off = 5");
    for _ in 0..2 {
        tap(&mut keyboard, 30);
        std::thread::sleep(Duration::from_millis(3500));
        assert_eq!((pipes(&card), seat.report().locked.0), (vec![true], false), "only the screensaver is there");
        until("it is off", || (pipes(&card) == [false]).then_some(()));
        until("nothing of the session is seen", || (seat.report().locked == (true, true)).then_some(()));
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(pipes(&card), [false], "the lock switches it on again");
        tap(&mut keyboard, 30);
        until("it is on", || (pipes(&card) == [true]).then_some(()));
        assert!(seat.report().locked.0);
        seat.act(&Do::Lock(false));
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_game_keeps_an_oled_on_while_its_gamepad_is_used() {
    const SOUTH: u16 = 0x130;
    let card = Card::new(1, &[]);
    let mut pad = Device::gamepad("Test Gamepad");
    run("udevadm", &["settle"]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    let size = (1024, 768);
    let mut game = seat.connect_as(Client::Sandboxed);
    let window = game.window("steam_app_620", size, 0xff00_8000);
    window.toplevel.set_fullscreen(None);
    game.acknowledge(&window);
    game.commit(&window.surface, size, 0xff00_8000);
    game.sync();
    oled(&seat, &card, "screensaver = 0\nscreen-off = 4\ngame-idle = 8");
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(25) {
        tap(&mut pad, SOUTH);
        assert_eq!(pipes(&card), [true], "after {:?}", begin.elapsed());
        std::thread::sleep(Duration::from_millis(500));
    }
    until("it is off", || (pipes(&card) == [false]).then_some(()));
    let paused = begin.elapsed() - Duration::from_secs(25);
    assert!(paused < Duration::from_secs(16), "{paused:?}");
}
