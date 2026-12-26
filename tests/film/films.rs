//! What is played in each film.

use dwerg_test::Role;

use super::{ALT, ENTER, L, REST, SUPER, Set, T, TAB};

/// Up into the overview, back on the way because the hand changes its mind, and out of it by a window.
fn hero(style: &str) {
    let mut set = Set::new(style == "dark", "");
    set.furnish();
    set.roll(&format!("hero-{style}"));
    set.hold(700);
    set.swipe(3, &[(0., -190., 500), (0., 110., 360), (0., -320., 560)]);
    set.hold(900);
    set.still(&format!("overview-{style}"));
    set.go((930., 330.), 600);
    set.hold(350);
    set.go((420., 400.), 700);
    set.hold(250);
    set.click();
    set.hold(900);
    set.go(REST, 600);
    set.hold(300);
    set.cut();
}

/// Through the layouts and back.
fn layouts(style: &str) {
    let mut set = Set::new(style == "dark", "[tiling]\ngap = 8\nouter-gap = 8\n");
    set.furnish();
    set.roll(&format!("layouts-{style}"));
    set.hold(600);
    let choose = |set: &mut Set| {
        set.key(SUPER, true);
        set.tap(T);
        set.hold(500);
        set.key(SUPER, false);
        set.hold(1300);
    };
    choose(&mut set);
    set.still(&format!("dwindle-{style}"));
    choose(&mut set);
    set.swipe(3, &[(195., 0., 380)]);
    set.hold(900);
    set.still(&format!("strip-{style}"));
    set.swipe(3, &[(-195., 0., 380)]);
    set.hold(900);
    choose(&mut set);
    set.cut();
}

/// From app to app with Alt held.
fn switcher(style: &str) {
    let mut set = Set::new(style == "dark", "");
    set.furnish();
    set.roll(&format!("switcher-{style}"));
    set.hold(500);
    set.key(ALT, true);
    for _ in 0..3 {
        set.tap(TAB);
        set.hold(500);
        set.still(&format!("switcher-{style}"));
    }
    set.key(ALT, false);
    set.hold(900);
    set.cut();
}

/// Locked by its key, and unlocked with a password.
fn lock(style: &str) {
    let mut set = Set::at(style == "dark", "[keyboard]\nrepeat = false", "Dec 25\u{2002}10:10 AM");
    set.has_lock();
    set.furnish();
    set.roll(&format!("lock-{style}"));
    set.hold(700);
    set.key(SUPER, true);
    set.key(L, true);
    set.hold(60);
    set.key(L, false);
    set.key(SUPER, false);
    set.hold(700);
    set.desk.until("the lock is drawn", |report| {
        report.surfaces.iter().any(|on| on.role == Role::Lock as u32 && on.picture.is_some())
    });
    set.hold(1000);
    set.still(&format!("lock-{style}"));
    for key in [31, 18, 30, 31, 23, 32, 18] {
        set.tap(key);
        set.hold(60);
    }
    set.hold(400);
    set.still(&format!("prompt-{style}"));
    set.key(ENTER, true);
    set.key(ENTER, false);
    set.desk.until("it is unlocked", |report| !report.locked.0);
    set.hold(1500);
    set.cut();
}

macro_rules! films {
    ($($film:ident),*) => {
        $(mod $film {
            #[test]
            fn dark() {
                super::$film("dark");
            }

            #[test]
            fn light() {
                super::$film("light");
            }
        })*
    };
}

films!(hero, layouts, switcher, lock, arrival);

fn arrival(name: &str) {
    use std::time::Duration;

    let mut set = Set::screen(
        name == "dark",
        "[keyboard]\nrepeat = false",
        "Dec 25\u{2002}10:10 AM",
        "1600x1000@240*1.25",
        &[],
        &[],
    );
    set.has_lock();
    set.furnish();
    let frame = Duration::from_nanos(1_000_000_000 / 240);
    let roll = |set: &mut Set, frames| {
        for _ in 0..frames {
            set.step(frame * 4);
        }
    };
    set.record(&format!("leaving-{name}"), "60", "null");
    roll(&mut set, 12);
    set.key(SUPER, true);
    set.key(L, true);
    roll(&mut set, 4);
    set.key(L, false);
    set.key(SUPER, false);
    roll(&mut set, 56);
    set.cut();
    set.desk.until("the lock is drawn", |report| {
        report.surfaces.iter().any(|on| on.role == Role::Lock as u32 && on.picture.is_some())
    });
    set.wait(500);
    set.record(&format!("typing-{name}"), "60", "null");
    roll(&mut set, 12);
    for key in [31, 18, 30, 31, 23, 32, 18] {
        set.key(key, true);
        roll(&mut set, 4);
        set.key(key, false);
        roll(&mut set, 5);
    }
    roll(&mut set, 15);
    set.cut();
    set.record(&format!("accepted-{name}"), "240", "null");
    for _ in 0..48 {
        set.step(frame);
    }
    set.key(ENTER, true);
    set.key(ENTER, false);
    wait_for_unlock(&set);
    for _ in 0..252 {
        set.step(frame);
    }
    set.cut();
}

mod close_up {
    use crate::close_up::{emoji, music, notifications};

    films!(music, notifications, emoji);
}

/// A slow process must not take frames from the beginning of a motion.
fn wait_for(set: &Set, what: &str, ready: impl Fn(&dwerg_test::Report) -> bool) -> dwerg_test::Report {
    use std::time::{Duration, Instant};

    let start = Instant::now();
    loop {
        set.desk.advance(Duration::ZERO);
        let report = set.desk.report();
        if ready(&report) {
            return report;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_unlock(set: &Set) {
    wait_for(set, "the lock never answered", |report| !report.locked.0);
}

mod session {
    use super::{L, Role, SUPER, Set, wait_for, wait_for_unlock};
    use dwerg_protocol::client::dwerg_desktop_v1::End;

    films!(unlock, login, logout, shutdown);

    fn wait_for_clock(set: &Set) -> u32 {
        wait_for(set, "the clock never came", |report| {
            report.surfaces.iter().any(|on| on.role == Role::Lock as u32 && on.picture.is_some())
        })
        .lock
        .unwrap()
    }

    fn unlock(style: &str) {
        use std::fs;

        let mut set = Set::at(style == "dark", "[keyboard]\nrepeat = false", "Dec 25\u{2002}10:10 AM");
        set.has_lock();
        let proof = dwerg_test::root().join("tests/desk/lock/proof.sh");
        let finger =
            format!("auth required pam_exec.so quiet {} finger\naccount required pam_permit.so\n", proof.display());
        fs::write("/etc/pam.d/dwerg-fingerprint", finger).unwrap();
        set.furnish();
        set.roll(&format!("unlock-{style}"));
        set.hold(940);
        set.key(SUPER, true);
        set.key(L, true);
        let pid = wait_for_clock(&set);
        set.hold(60);
        set.key(L, false);
        set.key(SUPER, false);
        set.hold(1580);
        fs::write(format!("/tmp/dwerg-finger-{pid}"), "right").unwrap();
        wait_for_unlock(&set);
        set.hold(1540);
        set.cut();
    }

    fn login(style: &str) {
        let mut set = Set::start(style == "dark", "", "Dec 25\u{2002}10:10 AM", crate::OUTPUT, &[], &[], true);
        set.roll(&format!("login-{style}"));
        set.step(std::time::Duration::ZERO);
        set.hold(1980);
        set.cut();
    }

    fn end(style: &str, name: &str, how: End) {
        let mut set = Set::at(style == "dark", "", "Dec 25\u{2002}10:10 AM");
        set.has_lock();
        set.furnish();
        let mut shell = set.desk.connect_as(dwerg_comp::control::Client::Shell);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        set.roll(&format!("{name}-{style}"));
        set.hold(840);
        model.end_session(how);
        shell.sync();
        wait_for_clock(&set);
        set.hold(1560);
        assert!(set.desk.report().holding_session);
        set.cut();
    }

    fn logout(style: &str) {
        end(style, "logout", End::LogOut);
    }

    fn shutdown(style: &str) {
        end(style, "shutdown", End::PowerOff);
    }
}
