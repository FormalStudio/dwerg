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
    let desk = start(&["800x600"], "power.screensaver-text = 'Été'\nmotion.reduced = true");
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
fn the_ascii_effect_animates_unless_motion_is_reduced() {
    for reduced in [true, false] {
        let desk = start(&["800x600"], &format!("power.screensaver = 4\nmotion.reduced = {reduced}"));
        wait(&desk, 5);
        visible(&desk);
        let first = desk.capture(1);
        // Some ttfx effects start with several identical frames.
        let mut changed = false;
        for _ in 0..100 {
            desk.advance(Duration::from_millis(32));
            if desk.capture(1) != first {
                changed = true;
                break;
            }
        }
        assert_eq!(changed, !reduced);
        touch(&desk);
        wait(&desk, 1);
        assert!(on(&desk) == [true]);
    }
}

#[test]
fn a_truncated_effect_rests_on_the_letters_and_starts_again() {
    let letters = {
        let desk = start(&["800x600"], "power.screensaver = 4\nmotion.reduced = true");
        wait(&desk, 5);
        visible(&desk);
        desk.capture(1)
    };
    let desk = Desk::short_effect();
    wait(&desk, 5);
    visible(&desk);
    // Each run emits one frame, then restores the banner on the next request.
    let ink = |pixels: &[u8]| pixels.as_chunks::<4>().0.iter().filter(|p| p[2] > 0).count();
    let expected = ink(&letters.pixels);
    for cycle in 0..8 {
        desk.advance(Duration::from_millis(100));
        desk.until("the finished lettering after the cut", |_| ink(&desk.capture(1).pixels).abs_diff(expected) < 20);
        let still = desk.capture(1);
        if cycle == 0 {
            assert!(still == letters);
        }
        // Request end-of-stream, then check the rest and the next cycle.
        desk.advance(Duration::from_millis(100));
        wait(&desk, 2);
        assert!(desk.capture(1) == still);
        eprintln!("at rest after cycle {cycle}, {:.2} MB", desk.memory());
        // The next run begins five seconds after the last one, and what it shows can be over with the next refresh. So
        // the clock stops before that, and then goes on by less than a refresh at a time.
        wait(&desk, 2);
        let begin = Instant::now();
        while desk.capture(1) == still {
            assert!(begin.elapsed() < patience(), "no first frame from the next ttfx worker");
            desk.advance(Duration::from_millis(16));
        }
    }
}

#[test]
fn the_screensaver_corner_obeys_lock_even_with_the_idle_timer_disabled() {
    let desk = start(
        &["800x600"],
        "overview.bottom-right = 'screensaver'\npower.screensaver = 0\nlock.on-screensaver = true\nmotion.reduced = true",
    );
    desk.control(&Command::Pointer { x: 799., y: 599. });
    for _ in 0..12 {
        desk.control(&Command::PointerBy { x: 12., y: -1. });
        desk.advance(ms(8));
    }
    wait(&desk, 2);
    assert!(desk.report().locked.0);
    visible(&desk);
    touch(&desk);
    assert!(desk.report().locked.0);
}

#[test]
fn the_font_can_stay_fixed_between_starts() {
    let desk = start(&["800x600"], "power.screensaver = 4\npower.shuffle-font = false\nmotion.reduced = true");
    let show = || {
        touch(&desk);
        wait(&desk, 6);
        visible(&desk);
        desk.capture(1).pixels
    };
    assert!(show() == show());
}

#[test]
fn the_ascii_banner_starts_centered_on_a_fractional_display() {
    let desk = start(&["1800x1200*1.5"], "power.screensaver = 4\nmotion.reduced = true");
    wait(&desk, 5);
    visible(&desk);
    let frame = desk.capture(1);
    let (mut left, mut top, mut right, mut bottom) = (frame.width, frame.height, 0, 0);
    for (i, pixel) in frame.pixels.as_chunks::<4>().0.iter().enumerate() {
        if pixel[2] > 40 {
            let (x, y) = (i as u32 % frame.width, i as u32 / frame.width);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    assert!(right - left > frame.width / 2);
    assert!((left + right).abs_diff(frame.width) < 50);
    assert!((top + bottom).abs_diff(frame.height) < 60);
    if let Some(dir) = std::env::var_os("DWERG_SAVER_SHOTS") {
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)
            .unwrap()
            .save(std::path::Path::new(&dir).join("ascii.png"))
            .unwrap();
    }
}
