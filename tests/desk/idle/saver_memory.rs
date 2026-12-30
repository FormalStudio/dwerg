//! What the compositor's own pictures take of a GPU when one takes the place of another on every frame, as those of the text
//! effect do. GL is asked for the textures it has, since what was let go of is not deleted at once.
use dwerg_comp::desktop::Uploads;
use dwerg_test::{Image, golden, probe::children};

use super::*;

const SIZE: (u64, u64) = (1280, 800);

fn animate(style: &str) -> Desk {
    let toml = format!(
        "power.screensaver = 4\npower.screen-off = 0\npower.screensaver-style = '{style}'\nlock.on-screensaver = true"
    );
    let desk = start(&["1280x800"], &toml);
    // Of one that ends again and again the compositor says so, in a picture of its own.
    desk.control(&Command::LockProgram(vec!["sleep".into(), "60".into()]));
    wait(&desk, 5);
    desk.until("the first picture of the screensaver", |report| report.uploads.pictures > 0);
    assert!(desk.report().locked.0);
    desk
}

/// The picture that is seen, the one on its way and one that is free, none much larger than the display.
fn check(what: &str, uploads: Uploads) {
    let (count, bytes) = uploads.held;
    let most = 3 * 4 * SIZE.0.next_multiple_of(256) * SIZE.1.next_multiple_of(256);
    assert!(count <= 3 && bytes <= most, "{what}: {uploads:?}, and {most} bytes are enough");
}

#[test]
fn an_effect_goes_on_in_the_textures_it_has() {
    let desk = animate("ascii");
    let first = desk.report().uploads;
    let begin = Instant::now();
    let mut last = first;
    while last.pictures < first.pictures + 300 {
        assert!(begin.elapsed() < 4 * patience(), "the effect stands still: {last:?}");
        desk.frame();
        last = desk.report().uploads;
        check("while the effect plays", last);
    }
    eprintln!("the effect: {last:?}, {:.1} MB", desk.memory());
    // It has a larger one a few times while the letters spread over the display.
    assert!(last.made <= 30, "{last:?}");
    touch(&desk);
    wait(&desk, 3);
    let after = desk.report().uploads;
    assert_eq!(after.held.0, 0, "the last ones are freed with the screensaver: {after:?}");
}

/// The programs that make the effect.
fn helpers(desk: &Desk) -> usize {
    let plays = |pid: &u32| {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        line.split(|byte| *byte == 0).any(|word| word == b"--dwerg-ttfx")
    };
    children(desk.pid()).iter().filter(|pid| plays(pid)).count()
}

#[test]
fn an_effect_ends_while_another_session_has_the_displays() {
    let desk = animate("ascii");
    assert_eq!(helpers(&desk), 1);
    desk.control(&Command::Away(true));
    let begin = Instant::now();
    while helpers(&desk) > 0 {
        assert!(begin.elapsed() < patience(), "its program goes on unseen");
        std::thread::sleep(ms(10));
    }
    // A picture can have been on its way.
    desk.advance(ms(18));
    let before = desk.report().uploads;
    for _ in 0..300 {
        desk.advance(ms(18));
    }
    let after = desk.report().uploads;
    assert_eq!((after.pictures, helpers(&desk)), (before.pictures, 0), "it goes on unseen");
    check("behind another session", after);
    desk.control(&Command::Away(false));
    desk.until("it goes on in front", |report| report.uploads.pictures > after.pictures + 10);
    assert_eq!(helpers(&desk), 1);
    check("in front again", desk.report().uploads);
}

#[test]
fn artwork_that_comes_by_the_clock_waits_for_the_displays() {
    let desk = animate("ribbons");
    desk.control(&Command::Away(true));
    let before = desk.report().uploads;
    for _ in 0..20 {
        desk.advance(ms(15_100));
    }
    let after = desk.report().uploads;
    assert!(after.pictures - before.pictures <= 1, "it goes on unseen: {after:?}");
    desk.control(&Command::Away(false));
    desk.until("it goes on in front", |report| report.uploads.pictures > after.pictures);
}

/// Nothing is drawn meanwhile, and it is the end of a frame that deletes textures.
#[test]
fn pictures_that_come_while_another_session_has_the_displays_do_not_pile_up() {
    let desk = Desk::start(&["320x200"]);
    let files = [[200, 160, 80, 255], [20, 30, 90, 255]].map(|color: [u8; 4]| {
        let file = desk.dir().join(format!("{}.png", color[0]));
        golden::write(&file, &Image { width: 320, height: 200, pixels: color.repeat(320 * 200) }).unwrap();
        file
    });
    desk.control(&Command::Away(true));
    let before = desk.report().uploads.pictures;
    for change in 0..16 {
        settings(&desk, &format!("appearance.wallpaper = {:?}", files[change % 2]));
        desk.until("the wallpaper is on the GPU", |report| report.uploads.pictures > before + change);
        // The one before fades out.
        desk.advance(ms(1500));
        let uploads = desk.report().uploads;
        assert!(uploads.held.0 <= 3, "after {} wallpapers: {uploads:?}", change + 1);
    }
}
