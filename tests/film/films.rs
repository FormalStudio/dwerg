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

films!(hero, layouts, switcher, lock);

mod arrival {
    use std::time::Duration;

    use super::*;

    #[test]
    fn rise() {
        take("a");
    }

    #[test]
    fn sides() {
        take("b");
    }

    fn take(name: &str) {
        let mut set = Set::on(true, "[keyboard]\nrepeat = false", "Dec 25\u{2002}10:10 AM", "1600x1000@240*1.25");
        set.has_lock();
        set.furnish();
        let frame = Duration::from_nanos(1_000_000_000 / 240);
        let roll = |set: &mut Set, frames| {
            for _ in 0..frames {
                set.step(frame * 4);
            }
        };
        set.roll_at(&format!("lock-{name}"), "60");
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
        set.roll_at(&format!("typing-{name}"), "60");
        roll(&mut set, 12);
        for key in [31, 18, 30, 31, 23, 32, 18] {
            set.key(key, true);
            roll(&mut set, 4);
            set.key(key, false);
            roll(&mut set, 5);
        }
        roll(&mut set, 15);
        set.cut();
        set.roll_at(&format!("unlock-{name}"), "240");
        for _ in 0..48 {
            set.step(frame);
        }
        set.key(ENTER, true);
        set.key(ENTER, false);
        // Waiting for PAM with Desk::until can skip the first 18 ms of the unlock.
        let start = std::time::Instant::now();
        while set.desk.report().locked.0 {
            assert!(start.elapsed() < Duration::from_secs(60), "the lock never answered");
            std::thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..252 {
            set.step(frame);
        }
        set.cut();
    }
}
