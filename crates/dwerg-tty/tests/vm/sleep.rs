//! The machine really sleeps, and its own clock wakes it.

use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use dwerg_comp::control::Command as Do;
use dwerg_test::Client;

use crate::{
    seat::{OTHER, OURS, Seat, run, switch, until},
    uinput::{Device, KEY, STEP, SW},
    vkms::Card,
};

const SIZE: (i32, i32) = (1280, 720);
/// How long it sleeps.
const NIGHT: u32 = 4;

/// The checksum of every picture that a pipe sends to its display, from the kernel.
struct Pictures(Arc<Mutex<Vec<Picture>>>);

/// One, and when it was read. Nothing is read while the machine sleeps.
struct Picture {
    sum: String,
    at: Instant,
}

impl Pictures {
    fn watch(card: &Card) -> Self {
        let dir = format!("/sys/kernel/debug/dri/{}/crtc-0/crc", card.number);
        fs::write(format!("{dir}/control"), "auto").unwrap();
        let data = BufReader::new(File::open(format!("{dir}/data")).unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let all = seen.clone();
        std::thread::spawn(move || {
            for line in data.lines().map_while(Result::ok) {
                let sum = line.split_whitespace().last().unwrap().to_owned();
                all.lock().unwrap().push(Picture { sum, at: Instant::now() });
            }
        });
        Self(seen)
    }

    /// Those since the last call.
    fn take(&self) -> Vec<Picture> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    /// The one that stays.
    fn still(&self) -> String {
        std::thread::sleep(Duration::from_millis(500));
        self.take();
        until("the picture stands still", || {
            std::thread::sleep(Duration::from_millis(200));
            let mut seen: Vec<_> = self.take().into_iter().map(|picture| picture.sum).collect();
            seen.dedup();
            (seen.len() == 1).then(|| seen.remove(0))
        })
    }
}

/// How often the machine has slept and woken. No clock says so on a processor that has no deeper rest than its ordinary one:
/// they all go on.
fn sleeps() -> u32 {
    fs::read_to_string("/sys/power/suspend_stats/success").unwrap().trim().parse().unwrap()
}

/// Waits until it has slept, after something that makes it.
fn night(before: u32) {
    until("it has slept", || (sleeps() > before).then_some(()));
}

fn set_alarm() {
    let alarm = "/sys/class/rtc/rtc0/wakealarm";
    fs::write(alarm, "0").unwrap();
    fs::write(alarm, format!("+{NIGHT}")).unwrap();
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn no_picture_of_the_session_is_on_a_display_after_the_machine_has_slept() {
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, &format!("{}=1280x720@60", card.connectors()[0]));
    seat.lit(1);
    // It never draws anything, so all that the lock shows is black.
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("secret", SIZE, 0xffe0_1b24);
    window.toplevel.set_fullscreen(None);
    app.acknowledge(&window);
    app.commit(&window.surface, SIZE, 0xffe0_1b24);
    app.sync();
    let pictures = Pictures::watch(&card);
    let secret = pictures.still();
    seat.act(&Do::Lock(true));
    let black = pictures.still();
    assert_ne!(secret, black);
    seat.act(&Do::Lock(false));
    assert_eq!(pictures.still(), secret);

    let mut lid = Device::lid("lid");
    run("udevadm", &["settle"]);
    seat.act(&Do::Settings { toml: "[power]\nlid-docked = \"suspend\"".into() });
    for by_lid in [false, true, false] {
        set_alarm();
        let before = sleeps();
        if by_lid {
            lid.begin();
            lid.say(&[(SW, 0, 1)], STEP);
        } else {
            run("systemctl", &["suspend"]);
        }
        night(before);
        std::thread::sleep(Duration::from_secs(1));
        let all = pictures.take();
        let slept = all.windows(2).position(|two| two[1].at - two[0].at > Duration::from_secs(1)).unwrap();
        let after = &all[slept + 1..];
        assert!(after.len() > 30, "{} pictures after the wake", after.len());
        assert!(after.iter().all(|picture| picture.sum == black), "the session was seen");
        assert_eq!(seat.report().locked, (true, true));
        if by_lid {
            lid.begin();
            lid.say(&[(SW, 0, 0)], STEP);
        }
        seat.act(&Do::Lock(false));
        assert_eq!(pictures.still(), secret);
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_lid_that_was_opened_at_another_terminal_is_open() {
    let card = Card::new(1, &[]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    let mut lid = Device::lid("lid");
    run("udevadm", &["settle"]);
    seat.act(&Do::Settings { toml: "[power]\nlid-docked = \"lock\"".into() });
    let mut say = |closed: bool| {
        lid.begin();
        lid.say(&[(SW, 0, closed.into())], STEP);
    };
    for _ in 0..2 {
        say(true);
        until("the lid locks", || seat.report().locked.0.then_some(()));
        seat.act(&Do::Lock(false));
        switch(OTHER);
        say(false);
        switch(OURS);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!seat.report().locked.0);
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_super_key_that_is_held_while_the_machine_goes_to_sleep_does_nothing() {
    const SUPER: u16 = 125;
    let card = Card::new(1, &[]);
    let mut keyboard = Device::keyboard("Test Keyboard");
    run("udevadm", &["settle"]);
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    let mut press = |down: bool| {
        keyboard.begin();
        keyboard.say(&[(KEY, SUPER, down.into())], STEP);
    };
    seat.act(&Do::Reset);
    press(true);
    std::thread::sleep(Duration::from_millis(200));
    set_alarm();
    let before = sleeps();
    run("systemctl", &["suspend"]);
    night(before);
    press(false);
    std::thread::sleep(Duration::from_millis(500));
    seat.act(&Do::Lock(false));
    assert_eq!(seat.report().actions, [""; 0]);
    until("the keyboard is back, and a tap does what it did", || {
        press(true);
        press(false);
        (!seat.report().actions.is_empty()).then_some(())
    });
}

/// A laptop that is started in its dock. The keyboards are there before the displays.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_lid_that_is_closed_from_the_start_was_not_closed_now() {
    let card = Card::new(1, &[]);
    // Until the session has the lid, the login screen has it.
    let hold = ["--what=handle-lid-switch", "--who=login screen", "sleep", "1000"];
    let mut greeter = Command::new("systemd-inhibit").args(hold).spawn().unwrap();
    let has_lid = |who: &str| {
        let all = run("systemd-inhibit", &["--list", "--no-legend", "--no-pager"]);
        all.lines().any(|line| line.contains(who) && line.contains("handle-lid-switch")).then_some(())
    };
    until("the login screen has the lid", || has_lid("login screen"));
    let mut lid = Device::lid("lid");
    lid.begin();
    lid.say(&[(SW, 0, 1)], STEP);
    run("udevadm", &["settle"]);
    let before = sleeps();
    let seat = Seat::start(&card, "");
    seat.lit(1);
    until("the session has the lid", || has_lid("Dwerg"));
    greeter.kill().unwrap();
    greeter.wait().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let (locked, slept) = (seat.report().locked.0, sleeps() - before);
    // logind has the lid again when the session ends, and would let the machine sleep with no alarm set.
    lid.begin();
    lid.say(&[(SW, 0, 0)], STEP);
    assert!(!locked);
    assert_eq!(slept, 0);
}
