//! Check pixels on a real headless output. Only layout and upload run outside the virtual clock.
use super::*;

fn visible(desk: &Desk) {
    desk.until("the screensaver picture, with the desktop fully covered", |_| {
        let image = desk.capture(1);
        let pixels = image.pixels.as_chunks::<4>().0;
        let ink = pixels.iter().filter(|pixel| **pixel != [0, 0, 0, 255]).count();
        ink > 200 && ink < pixels.len() / 2 && !pixels.contains(&[0xe0, 0x1b, 0x24, 255])
    });
}

#[test]
fn the_default_banner_changes_face_and_moves_without_uncovering_the_app() {
    let desk = start(&["800x600"], "power.screensaver-text = 'Été'");
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    touch(&desk);
    wait(&desk, 179);
    assert!(red(&desk, 1));
    wait(&desk, 3);
    visible(&desk);
    wait(&desk, 1);
    let first = desk.capture(1);
    wait(&desk, 17);
    assert!(!red(&desk, 1) && !is_black(&desk, 1));
    assert!(desk.capture(1) != first);
    touch(&desk);
    wait(&desk, 1);
    assert!(red(&desk, 1));
    wait(&desk, 181);
    visible(&desk);
    wait(&desk, 1);
    let second = desk.capture(1);
    let ink =
        |pixels: &[u8]| pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[3] != 0 && pixel[0] > 0).collect::<Vec<_>>();
    assert!(ink(&first.pixels) != ink(&second.pixels), "the lettering changed, not just its colour");
}

#[test]
fn art_over_the_lock_goes_away_without_accepting_the_wake_as_authentication() {
    for style in ["ascii", "clock", "ribbons"] {
        let desk = start(
            &["800x600"],
            &format!("power.screensaver = 4\npower.screensaver-style = '{style}'\nlock.on-screensaver = true"),
        );
        let mut app = app(&desk);
        window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
        touch(&desk);
        wait(&desk, 6);
        assert!(desk.report().locked.0);
        visible(&desk);
        touch(&desk);
        wait(&desk, 1);
        assert!(desk.report().locked.0 && !red(&desk, 1));
        desk.control(&Command::Lock(false));
        wait(&desk, 1);
        assert!(red(&desk, 1));
    }
}

#[test]
fn an_already_locked_session_can_rest_and_wakes_locked() {
    let desk = start(&["640x480"], "power.screensaver = 4\npower.screen-off = 60");
    desk.control(&Command::Lock(true));
    wait(&desk, 6);
    visible(&desk);
    wait(&desk, 56);
    assert_eq!(on(&desk), [false]);
    touch(&desk);
    wait(&desk, 1);
    assert_eq!(on(&desk), [true]);
    assert!(desk.report().locked.0);
}

#[test]
fn a_long_screen_timeout_uses_five_minutes_unless_the_saver_is_disabled() {
    let desk = start(&["640x480"], "power.screen-off = 600\npower.screensaver-style = 'blank'");
    wait(&desk, 299);
    assert!(!is_black(&desk, 1));
    wait(&desk, 3);
    assert!(is_black(&desk, 1));
    touch(&desk);
    settings(&desk, "power.screen-off = 600\npower.screensaver = 0");
    wait(&desk, 350);
    assert!(!is_black(&desk, 1));
}

#[test]
fn the_ascii_effect_animates_then_rests_and_respects_reduced_motion() {
    let mut finished = None;
    for reduced in [true, false] {
        let desk = start(&["800x600"], &format!("power.screensaver = 4\nmotion.reduced = {reduced}"));
        wait(&desk, 5);
        visible(&desk);
        let first = desk.capture(1);
        desk.advance(Duration::from_millis(700));
        if reduced {
            assert!(desk.capture(1) == first);
        } else {
            desk.until("the lettering changes before moving to another place", |_| desk.capture(1) != first);
        }
        // Use the static rendering as the exact end frame. Leave room for the worker
        // to upload it before starting the five-second rest.
        if reduced {
            finished = Some(first.clone());
        }
        for _ in 0..20 {
            desk.advance(Duration::from_millis(100));
        }
        desk.until("the reveal reaches the static lettering", |_| Some(&desk.capture(1)) == finished.as_ref());
        let still = desk.capture(1);
        wait(&desk, 1);
        assert!(desk.capture(1) == still);
        wait(&desk, 5);
        if reduced {
            assert!(desk.capture(1) == first);
        } else {
            desk.until("another reveal starts after resting", |_| desk.capture(1) != still);
        }
        touch(&desk);
        wait(&desk, 1);
        assert!(on(&desk) == [true]);
    }
}
