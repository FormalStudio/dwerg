//! Surfaces that open with the answer to an update: the OSD and the switcher.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Role, budget};

use super::{rest, toggle};
use crate::windows::{
    client::{App, Part},
    ms, rgba, shell,
};

const OLD: u32 = 0xffe0_1b24;
const NEW: u32 = 0xff2e_c27e;
const SIZE: (i32, i32) = (200, 40);
/// In the middle of an OSD on an output of 640 by 480, and of a switcher.
const OSD: (u32, u32) = (320, 401);
const SWITCHER: (u32, u32) = (320, 240);

fn osd(desk: &Desk) -> (App, Part) {
    let mut shell = shell(desk);
    let osd = shell.part(Role::Osd, "volume", Some(0), SIZE);
    shell.fill(&osd, SIZE, OLD);
    desk.advance(ms(500));
    (shell, osd)
}

fn switcher(desk: &Desk) -> (App, Part) {
    let mut shell = shell(desk);
    let switcher = shell.part(Role::Switcher, "switcher", None, SIZE);
    shell.fill(&switcher, SIZE, OLD);
    desk.advance(ms(500));
    (shell, switcher)
}

/// Draws the picture that answers the last update.
fn answer(shell: &mut App, part: &Part) {
    part.role.ready(shell.serial(&part.role));
    shell.fill(part, SIZE, NEW);
}

/// The serial of the last update, also when a configure came after that.
fn update(shell: &App, part: &Part) -> u32 {
    let told = shell.last(&part.role, "Update").unwrap();
    told.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap()
}

/// How far a pixel is from its value without a surface, to the red and to the green.
fn tint(desk: &Desk, before: [u8; 4], (x, y): (u32, u32)) -> (i32, i32) {
    let now = desk.capture(1).at(x, y);
    (i32::from(now[0]) - i32::from(before[0]), i32::from(now[1]) - i32::from(before[1]))
}

/// Goes frame by frame through a time and counts the ones that show the surface with its old picture.
fn stale(desk: &Desk, before: [u8; 4], at: (u32, u32), time: Duration) -> u32 {
    let frames = time.as_millis() / 16;
    (0..frames)
        .filter(|_| {
            desk.advance(ms(16));
            let (red, green) = tint(desk, before, at);
            red > green && red > 4
        })
        .count() as u32
}

/// Frames from now until the new picture is seen, a frame that has begun to fade in included.
fn frames_until_seen(desk: &Desk, before: [u8; 4], (x, y): (u32, u32)) -> u32 {
    desk.control(&Command::Reset);
    for _ in 0..200 {
        desk.advance(ms(1));
        if desk.capture(1).at(x, y) != before {
            return desk.report().frames.len() as u32;
        }
    }
    panic!("it is never seen");
}

#[test]
fn neither_opens_with_a_picture_from_before_the_key() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    let before = desk.capture(1).at(OSD.0, OSD.1);
    toggle(&desk, "volume");
    shell.sync();
    let mut old = stale(&desk, before, OSD, ms(80));
    assert!(!desk.report().surfaces[0].open, "it waits for the answer");
    answer(&mut shell, &osd);
    let first = frames_until_seen(&desk, before, OSD);
    old += stale(&desk, before, OSD, ms(300));
    assert_eq!(desk.capture(1).at(OSD.0, OSD.1), rgba(NEW));

    let desk = Desk::start(&["640x480"]);
    let (mut shell, part) = switcher(&desk);
    let before = desk.capture(1).at(SWITCHER.0, SWITCHER.1);
    toggle(&desk, "switcher");
    shell.sync();
    old += stale(&desk, before, SWITCHER, ms(200));
    assert!(!desk.report().surfaces[0].open);
    answer(&mut shell, &part);
    let second = frames_until_seen(&desk, before, SWITCHER);
    old += stale(&desk, before, SWITCHER, ms(100));
    assert_eq!(desk.capture(1).at(SWITCHER.0, SWITCHER.1), rgba(NEW));
    budget!("protocols", "serial-to-frame", first.max(second));
    budget!("protocols", "stale-frames", old);
}

/// What the shell drew for a key just before the lock is not for whoever sees that.
#[test]
fn over_the_lock_an_osd_only_opens_once_the_shell_has_heard_of_it() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    let seen = || {
        desk.advance(ms(300));
        (desk.report().surfaces[0].open, desk.capture(1).at(OSD.0, OSD.1))
    };
    osd.role.open();
    shell.fill(&osd, SIZE, OLD);
    assert_eq!(seen(), (true, rgba(OLD)));
    desk.control(&Command::Lock(true));
    assert_eq!(seen(), (false, rgba(0xff00_0000)));
    osd.role.open();
    shell.fill(&osd, SIZE, OLD);
    assert_eq!(seen(), (false, rgba(0xff00_0000)));
    osd.role.open();
    answer(&mut shell, &osd);
    assert_eq!(seen(), (true, rgba(NEW)));
    // One that is made meanwhile, as for a display that has just come, is no exception.
    osd.role.destroy();
    osd.surface.destroy();
    let osd = shell.part(Role::Osd, "volume", Some(0), SIZE);
    osd.role.open();
    shell.fill(&osd, SIZE, OLD);
    assert_eq!(seen(), (false, rgba(0xff00_0000)));
    osd.role.open();
    osd.role.ready(update(&shell, &osd));
    shell.fill(&osd, SIZE, NEW);
    assert_eq!(seen(), (true, rgba(NEW)));
}

/// A picture that the GPU still draws when the session is locked comes with nothing that was said after it.
#[test]
fn over_the_lock_an_osd_never_opens_with_a_picture_that_came_late() {
    const LATE: (i32, i32) = (200, 42);
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    let seen = || {
        desk.advance(ms(300));
        (desk.report().surfaces[0].open, desk.capture(1).at(OSD.0, OSD.1))
    };
    for size in [LATE, SIZE] {
        desk.control(&Command::Ready { size, ready: false });
    }
    shell.fill(&osd, LATE, OLD);
    desk.control(&Command::Lock(true));
    shell.sync();
    osd.role.open();
    answer(&mut shell, &osd);
    assert_eq!(desk.report().waiting, 2);
    desk.control(&Command::Ready { size: LATE, ready: true });
    assert_eq!(seen(), (false, rgba(0xff00_0000)));
    desk.control(&Command::Ready { size: SIZE, ready: true });
    assert_eq!(seen(), (true, rgba(NEW)));
}

/// As GPUI commits when it could not present.
#[test]
fn over_the_lock_an_osd_waits_for_a_new_picture_and_not_only_for_the_answer() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    let seen = || {
        desk.advance(ms(300));
        (desk.report().surfaces[0].open, desk.capture(1).at(OSD.0, OSD.1))
    };
    let nothing = (false, rgba(0xff00_0000));
    desk.control(&Command::Lock(true));
    // The last key before the lock.
    osd.role.open();
    osd.surface.commit();
    shell.sync();
    osd.role.ready(update(&shell, &osd));
    shell.fill(&osd, SIZE, NEW);
    assert_eq!(seen(), nothing);

    let lock_again = |shell: &mut App| {
        desk.control(&Command::Lock(false));
        desk.control(&Command::Lock(true));
        shell.sync();
        osd.role.ready(update(shell, &osd));
    };
    let opens_later = |shell: &mut App| {
        lock_again(shell);
        osd.role.open();
        osd.surface.commit();
        shell.sync();
        assert_eq!(seen(), nothing);
    };
    opens_later(&mut shell);
    osd.role.close();
    shell.fill(&osd, SIZE, NEW);
    assert_eq!(seen(), nothing, "it was closed before it had one");
    opens_later(&mut shell);
    lock_again(&mut shell);
    shell.fill(&osd, SIZE, NEW);
    assert_eq!(seen(), nothing, "that was for another lock");
    opens_later(&mut shell);
    shell.fill(&osd, SIZE, NEW);
    assert_eq!(seen(), (true, rgba(NEW)));
}

#[test]
fn over_the_lock_an_osd_shows_nothing_when_its_new_picture_cannot_be_read() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    desk.control(&Command::Lock(true));
    desk.control(&Command::Unread(0));
    shell.sync();
    osd.role.open();
    answer(&mut shell, &osd);
    desk.advance(ms(300));
    assert!(desk.report().surfaces[0].open);
    assert_eq!(desk.capture(1).bounds(rgba(OLD)), None);
}

#[test]
fn a_picture_without_the_answer_counts_as_stale_once_the_time_is_over() {
    let stale = |answers| {
        let desk = Desk::start(&["640x480"]);
        let (mut shell, osd) = osd(&desk);
        let cost = desk.cost(|| {
            toggle(&desk, "volume");
            shell.sync();
            if answers {
                answer(&mut shell, &osd);
            }
            desk.advance(ms(300));
        });
        cost.stale()
    };
    let error = budget::check("protocols", "stale-frames", stale(false).into()).unwrap_err();
    assert!(error.starts_with("over budget"), "{error}");
    budget!("protocols", "stale-frames", stale(true));
}

#[test]
fn an_osd_without_an_answer_opens_after_a_while_and_takes_the_answer_later() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    toggle(&desk, "volume");
    desk.advance(ms(99));
    assert!(!desk.report().surfaces[0].open);
    desk.advance(ms(2));
    assert!(desk.report().surfaces[0].open);
    rest(&desk);
    assert_eq!(desk.capture(1).at(OSD.0, OSD.1), rgba(OLD));
    shell.sync();
    answer(&mut shell, &osd);
    desk.frame();
    assert_eq!(desk.capture(1).at(OSD.0, OSD.1), rgba(NEW));
    shell.sync();
    assert_eq!(shell.last(&osd.role, "Opened"), Some("Opened { reason: Value(Key) }"));
}

#[test]
fn a_switcher_opens_150_ms_after_its_key_and_never_after_the_key_was_let_go() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, part) = switcher(&desk);
    let is_open = || desk.report().surfaces[0].open;
    toggle(&desk, "switcher");
    shell.sync();
    answer(&mut shell, &part);
    desk.advance(ms(149));
    assert!(!is_open());
    desk.advance(ms(2));
    assert!(is_open());
    toggle(&desk, "switcher");
    assert!(!is_open());
    rest(&desk);

    toggle(&desk, "switcher");
    desk.advance(ms(50));
    toggle(&desk, "switcher");
    shell.sync();
    answer(&mut shell, &part);
    rest(&desk);
    assert!(!is_open());
}

#[test]
fn of_several_updates_the_last_one_counts() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    toggle(&desk, "volume");
    shell.sync();
    let first = shell.serial(&osd.role);
    toggle(&desk, "volume");
    shell.sync();
    osd.role.ready(first);
    shell.fill(&osd, SIZE, OLD);
    desk.advance(ms(50));
    assert!(!desk.report().surfaces[0].open, "that picture is of the key before");
    answer(&mut shell, &osd);
    assert!(desk.report().surfaces[0].open);
    osd.role.ready(shell.serial(&osd.role).wrapping_add(1000));
    assert_eq!(shell.error(), ("dwerg_surface_v1".into(), 2));
}

#[test]
fn a_surface_that_owes_a_picture_may_draw_at_once() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, osd) = osd(&desk);
    let callback = osd.surface.frame(&shell.handle, ());
    osd.surface.commit();
    shell.sync();
    desk.advance(ms(50));
    shell.sync();
    assert!(shell.told(&callback).is_empty(), "a hidden one draws ten times a second");
    toggle(&desk, "volume");
    desk.advance(ms(1));
    shell.sync();
    assert_eq!(shell.told(&callback).len(), 1);
}
