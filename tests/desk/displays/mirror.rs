//! Displays that show what the primary one does.

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image, Role};

use super::{
    BLUE,
    comes::{GREEN, PAPER, come, count, outputs, pictures, stage},
    heard, lose_and, ms, on, place, two,
};
use crate::windows::{app, rgba, shell, window_at};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const MIRROR: &str = "[[display]]\nmodel = 'Headless 2'\nuse = 'mirror'\n";

fn say(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

fn is_same(desk: &Desk) -> bool {
    let [one, two]: [Image; 2] = [1, 2].map(|output| desk.capture(output));
    one.pixels == two.pixels
}

#[test]
fn a_display_mirrors_the_primary_one_and_its_windows_go_there_and_back() {
    let (desk, mut app, window) = two();
    let mut shell = shell(&desk);
    let before = place(&desk);
    say(&desk, MIRROR);
    assert_eq!((outputs(&desk), on(&desk)), (vec![1], 1));
    desk.advance(ms(1000));
    assert!(desk.capture(2).bounds(rgba(BLUE)).is_some() && is_same(&desk));
    assert_eq!(count(&mut app), 1, "it is no display to an app");
    assert!(desk.report().offers.iter().all(|offer| offer.mode.is_some() && offer.shown));
    // What moves there moves here, the pointer as well.
    app.paint(&window.surface, (300, 200), GREEN);
    window.surface.commit();
    app.sync();
    desk.control(&Command::Pointer { x: 700., y: 500. });
    desk.advance(ms(100));
    assert!(desk.capture(2).bounds(rgba(GREEN)).is_some() && is_same(&desk));

    say(&desk, "");
    assert_eq!(outputs(&desk), [1], "it has no panel yet");
    assert!(is_same(&desk));
    shell.sync();
    desk.advance(ms(600));
    assert_eq!((outputs(&desk), place(&desk)), (vec![1, 2], before));
    desk.advance(ms(1000));
    assert!(desk.capture(2).bounds(rgba(GREEN)).is_some() && desk.capture(1).bounds(rgba(GREEN)).is_none());
}

#[test]
fn a_mirror_of_another_size_is_black_beside_the_picture() {
    let (desk, _shell) = stage();
    say(&desk, &format!("windows.round-corners = false\nappearance.wallpaper = \"#203040\"\n{MIRROR}"));
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (1080., 700.), (300, 200), BLUE);
    desk.control(&Command::Pointer { x: 100., y: 100. });
    desk.advance(ms(1000));
    app.sync();
    app.forget();
    come(&desk, "640x480");
    assert_eq!(pictures(&desk), [(2, true)], "it waits for no panel");
    let first = desk.capture(2);
    assert_eq!([first.at(300, 45), first.at(300, 300)], [GREEN, PAPER].map(rgba));
    assert_eq!([first.at(300, 39), first.at(300, 440)], [BLACK; 2]);
    assert_eq!(first.bounds(rgba(BLUE)), None, "no window is in the first picture");
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(100));
    // Half as large, and cut off where the display that it mirrors ends.
    let [left, top, width, height] = place(&desk).map(|at| at / 2.);
    let seen = desk.capture(2).bounds(rgba(BLUE)).unwrap();
    assert_eq!(seen, [left, 40. + top, width.min(640. - left), height.min(400. - top)]);
    assert_eq!((outputs(&desk), count(&mut app)), (vec![1], 1));
    assert_eq!(app.told(&app.outputs[0]), [""; 0]);
    desk.control(&Command::Disconnect { output: 2 });
    desk.advance(ms(100));
    assert_eq!((outputs(&desk), desk.report().first_pictures.len()), (vec![1], 1));
}

#[test]
fn a_mirror_shows_the_lock_and_never_what_was_there_before() {
    for lit in [false, true] {
        let (desk, _shell) = stage();
        say(&desk, MIRROR);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
        desk.control(&Command::LockProgram(vec!["true".into()]));
        come(&desk, "640x480");
        assert_eq!(pictures(&desk).len(), 1);
        if lit {
            desk.control(&Command::Lit { output: 2 });
            desk.advance(ms(100));
            assert!(desk.capture(2).bounds(rgba(BLUE)).is_some());
        }
        desk.control(&Command::Lock(true));
        assert_eq!(desk.report().locked, (true, false));
        if !lit {
            assert_eq!(pictures(&desk).len(), 2, "the first picture was of the session");
            desk.control(&Command::Lit { output: 2 });
        }
        desk.advance(ms(100));
        assert_eq!(desk.report().locked, (true, true));
        let picture = desk.capture(2);
        assert!([BLUE, GREEN, PAPER].iter().all(|color| picture.bounds(rgba(*color)).is_none()));
        desk.control(&Command::Lock(false));
        desk.advance(ms(1000));
        assert!(desk.capture(2).bounds(rgba(BLUE)).is_some());
    }
}

/// An OSD that has opened over one lock is still open at the next.
#[test]
fn the_first_picture_of_a_mirror_under_a_lock_is_without_the_osd() {
    let (desk, mut shell) = stage();
    say(&desk, MIRROR);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    let osd = shell.part(Role::Osd, "volume", Some(0), (200, 40));
    shell.fill(&osd, (200, 40), BLUE);
    desk.advance(ms(100));
    desk.control(&Command::Lock(true));
    shell.sync();
    osd.role.ready(shell.serial(&osd.role));
    osd.role.open();
    shell.fill(&osd, (200, 40), BLUE);
    desk.advance(ms(300));
    assert!(desk.capture(1).bounds(rgba(BLUE)).is_some());
    desk.control(&Command::Lock(false));
    desk.advance(ms(100));
    come(&desk, "1280x800");
    assert_eq!(pictures(&desk).len(), 1);
    desk.control(&Command::Lock(true));
    assert_eq!(pictures(&desk).len(), 2);
    assert_eq!(desk.capture(2).bounds(rgba(BLUE)), None);
}

#[test]
fn the_only_display_there_is_mirrors_nothing() {
    let (desk, mut app, window) = two();
    say(&desk, MIRROR);
    desk.advance(ms(1000));
    heard(&mut app, &window);
    app.forget();
    desk.control(&Command::Lose { output: 1 });
    assert_eq!(outputs(&desk), [1], "its windows wait for it");
    desk.advance(ms(1000));
    assert!(desk.capture(2).bounds(rgba(BLUE)).is_some(), "and can be seen meanwhile");
    desk.advance(ms(1000));
    assert_eq!(outputs(&desk), [2]);
    desk.control(&Command::Return { output: 1 });
    desk.advance(ms(1000));
    assert_eq!(outputs(&desk), [1]);
    assert!(is_same(&desk));

    // Both of them would mirror the other one.
    say(&desk, &format!("[[display]]\nmodel = 'Headless 1'\nuse = 'mirror'\n{MIRROR}"));
    desk.advance(ms(1000));
    assert_eq!(outputs(&desk), [1]);
    assert!(is_same(&desk));
}

#[test]
fn a_held_display_that_is_to_mirror_is_waited_for_no_more() {
    let (desk, _app, _window) = two();
    lose_and(&desk, &Command::Settings { toml: MIRROR.into() });
    assert_eq!((outputs(&desk), on(&desk)), (vec![1], 1));
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(1000));
    assert_eq!(outputs(&desk), [1]);
    assert!(desk.capture(2).bounds(rgba(BLUE)).is_some() && is_same(&desk));
}

#[test]
fn a_mirror_goes_dark_with_the_display_it_shows() {
    let (desk, mut app, window) = two();
    say(&desk, MIRROR);
    desk.advance(ms(1000));
    let mut frames = |color| {
        desk.control(&Command::Reset);
        app.paint(&window.surface, (300, 200), color);
        window.surface.commit();
        app.sync();
        desk.advance(ms(100));
        desk.report().frames.len()
    };
    assert_eq!(frames(GREEN), 2, "one for each");
    desk.control(&Command::Power { output: 1, on: false });
    assert_eq!(frames(BLUE), 0);
    desk.control(&Command::Power { output: 1, on: true });
    desk.advance(ms(100));
    assert_eq!(frames(GREEN), 2);
    assert!(is_same(&desk));
}
