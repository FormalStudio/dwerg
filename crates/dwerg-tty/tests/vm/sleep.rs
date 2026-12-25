//! The machine really sleeps, and its own clock wakes it.

use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    os::fd::AsRawFd,
    path::Path,
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use dwerg_comp::control::Command as Do;
use dwerg_test::Client;

use crate::{
    hands::{ALT, CTRL, F6, plugged, press},
    seat::{OTHER, OURS, Seat, run, switch, terminal, until},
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
    set_alarm_in(NIGHT);
}

fn set_alarm_in(seconds: u32) {
    let alarm = "/sys/class/rtc/rtc0/wakealarm";
    fs::write(alarm, "0").unwrap();
    fs::write(alarm, format!("+{seconds}")).unwrap();
}

/// A program that holds one of logind's inhibitors until this is dropped.
struct Holds(Child);

impl Holds {
    fn start(what: &str, mode: &str) -> Self {
        let options = [format!("--what={what}"), format!("--mode={mode}"), "--who=a program".to_owned()];
        let program = Command::new("systemd-inhibit").args(options).args(["sleep", "1000"]).spawn().unwrap();
        until("a program holds an inhibitor", || inhibits("a program", mode).then_some(()));
        Self(program)
    }
}

impl Drop for Holds {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Whether somebody has an inhibitor for this, or of this mode.
fn inhibits(who: &str, what: &str) -> bool {
    let all = run("systemd-inhibit", &["--list", "--no-legend", "--no-pager"]);
    all.lines().any(|line| line.contains(who) && line.contains(what))
}

/// logind with a setting of its own, until this is dropped.
struct Logind;

impl Logind {
    const FILE: &str = "/run/systemd/logind.conf.d/test.conf";

    fn with(setting: &str) -> Self {
        fs::create_dir_all(Path::new(Self::FILE).parent().unwrap()).unwrap();
        fs::write(Self::FILE, format!("[Login]\n{setting}\n")).unwrap();
        run("systemctl", &["reload", "systemd-logind"]);
        Self
    }
}

impl Drop for Logind {
    fn drop(&mut self) {
        let _ = fs::remove_file(Self::FILE);
        run("systemctl", &["reload", "systemd-logind"]);
    }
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
    // At the other terminal the session's own does not count, and logind would have the machine sleep.
    let _holds = Holds::start("handle-lid-switch", "block");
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
    let greeter = Holds::start("handle-lid-switch", "block");
    let mut lid = Device::lid("lid");
    lid.begin();
    lid.say(&[(SW, 0, 1)], STEP);
    run("udevadm", &["settle"]);
    let before = sleeps();
    let seat = Seat::start(&card, "");
    seat.lit(1);
    until("the session has the lid", || inhibits("Dwerg", "handle-lid-switch").then_some(()));
    drop(greeter);
    std::thread::sleep(Duration::from_secs(2));
    let (locked, slept) = (seat.report().locked.0, sleeps() - before);
    // logind has the lid again when the session ends, and would let the machine sleep with no alarm set.
    lid.begin();
    lid.say(&[(SW, 0, 0)], STEP);
    assert!(!locked);
    assert_eq!(slept, 0);
}

/// A laptop in a bag, with a program that wants it to stay awake.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_closed_lid_without_a_monitor_has_the_machine_sleep_after_each_wake() {
    let card = Card::new(1, &[]);
    // In which a dock has the time to light its monitor. It begins with a sleep, and the clock goes on in this machine's.
    let _logind = Logind::with("HoldoffTimeoutSec=15s");
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    let _program = Holds::start("sleep", "block");
    let mut lid = Device::lid("lid");
    run("udevadm", &["settle"]);
    card.plug(0, false);
    until("logind has the lid", || (!inhibits("Dwerg", "handle-lid-switch")).then_some(()));
    assert!(!seat.report().locked.0);
    let mut before = sleeps();
    set_alarm();
    lid.begin();
    lid.say(&[(SW, 0, 1)], STEP);
    night(before);
    for _ in 0..2 {
        before = sleeps();
        // An alarm that comes before the sleep wakes nobody.
        set_alarm_in(15);
        assert!(seat.report().locked.0);
        night(before);
    }
    before = sleeps();
    set_alarm_in(90);
    card.plug(0, true);
    seat.lit(1);
    std::thread::sleep(Duration::from_secs(16));
    let slept = sleeps() - before;
    lid.begin();
    lid.say(&[(SW, 0, 0)], STEP);
    assert_eq!(slept, 0, "its monitor is back");
}

/// Another program holds the sleep up for longer than the hands are away.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_sleep_that_takes_long_to_begin_gives_the_keyboard_back_and_lets_nobody_in() {
    let card = Card::new(1, &[]);
    let _logind = Logind::with("InhibitDelayMaxSec=60s");
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let seat = Seat::start(&card, "");
    seat.lit(1);
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    let unlock = || {
        let client = seat.connect_as(Client::Lock);
        client.shell.as_ref().unwrap().get_lock(&client.handle, ()).unlock();
        client.connection.flush().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        seat.report().locked.0
    };
    let program = Holds::start("sleep", "delay");
    let before = sleeps();
    set_alarm_in(90);
    run("systemctl", &["suspend", "--no-block"]);
    until("the desktop lets it sleep", || (seat.report().asleep && !inhibits("Dwerg", "delay")).then_some(()));
    until("the keys lead to the other terminal", || {
        for (key, down) in [(CTRL, true), (ALT, true), (F6, true), (F6, false), (ALT, false), (CTRL, false)] {
            press(&mut keyboard, key, down);
        }
        std::thread::sleep(Duration::from_millis(100));
        (terminal() == OTHER).then_some(())
    });
    std::thread::sleep(Duration::from_secs(1));
    switch(OURS);
    until("the lock is seen", || seat.report().locked.1.then_some(()));
    assert!(unlock() && seat.report().asleep, "the session would be seen when the machine wakes");
    set_alarm();
    drop(program);
    night(before);
    until("the desktop knows that it is awake", || (!seat.report().asleep).then_some(()));
    assert!(!unlock());
}

/// Has the kernel draw the other terminal on the virtual card until this is dropped, as it does on the first card there is. On
/// any other one the last picture of a session stays until another session draws there.
struct Console(File);

impl Console {
    /// `FBIOPUT_CON2FBMAP` of `linux/fb.h`.
    const MAP: libc::c_ulong = 0x4610;

    fn on_virtual_card() -> Self {
        let all = fs::read_to_string("/proc/fb").unwrap();
        let number = all.lines().find_map(|line| line.strip_suffix(" vkmsdrmfb")?.parse().ok()).unwrap();
        let console = Self(File::open("/dev/fb0").unwrap());
        console.map(number);
        console
    }

    fn map(&self, card: u32) {
        // SAFETY: it reads two numbers, that of the terminal and that of the card.
        assert_eq!(unsafe { libc::ioctl(self.0.as_raw_fd(), Self::MAP, &[OTHER, card]) }, 0);
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.map(0);
    }
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn from_another_terminal_the_machine_sleeps_at_once_and_the_lock_is_the_first_that_comes_back() {
    let card = Card::new(1, &[]);
    let _logind = Logind::with("InhibitDelayMaxSec=60s");
    let seat = Seat::start(&card, &format!("{}=1280x720@60", card.connectors()[0]));
    seat.lit(1);
    seat.act(&Do::LockProgram(vec!["sleep".into(), "1000".into()]));
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("secret", SIZE, 0xffe0_1b24);
    window.toplevel.set_fullscreen(None);
    app.acknowledge(&window);
    app.commit(&window.surface, SIZE, 0xffe0_1b24);
    app.sync();
    let pictures = Pictures::watch(&card);
    let secret = pictures.still();
    let _console = Console::on_virtual_card();
    switch(OTHER);
    std::thread::sleep(Duration::from_millis(500));
    pictures.take();
    let program = Holds::start("sleep", "delay");
    let before = sleeps();
    set_alarm_in(90);
    run("systemctl", &["suspend", "--no-block"]);
    until("the session is locked", || seat.report().locked.0.then_some(()));
    until("the desktop lets it sleep", || (!inhibits("Dwerg", "delay")).then_some(()));
    set_alarm();
    drop(program);
    night(before);
    std::thread::sleep(Duration::from_secs(1));
    switch(OURS);
    until("the lock is seen", || (seat.report().locked == (true, true)).then_some(()));
    std::thread::sleep(Duration::from_secs(1));
    let all = pictures.take();
    assert!(all.len() > 60, "{} pictures", all.len());
    assert!(all.iter().all(|picture| picture.sum != secret), "the session was seen");
}
