//! The search entry in the overview.

use dwerg_comp::control::Command;
use dwerg_test::{Image, golden};

use crate::stage::*;

/// Letters of `linux/input-event-codes.h`.
const A: u32 = 30;
const C: u32 = 46;
const E: u32 = 18;
const N: u32 = 49;
const O: u32 = 24;
const T: u32 = 20;
const CONTROL: u32 = 29;
const BACKSPACE: u32 = 14;
const HOME: u32 = 102;

const PINS: &str = "dock.pinned = [\"org.example.Browser\"]\nappearance.style = \"dark\"\n";

fn scene<'a>() -> Scene<'a> {
    Scene { outputs: &["960x640"], settings: PINS, apps: &[("Browser", "text-html")], ..Scene::default() }
}

impl Stage {
    /// The highest rows of the output, in which the entry is.
    fn head(&self) -> Image {
        crop(&self.desk.capture(1), 0, 110)
    }

    fn write(&self, letters: &[u32]) {
        letters.iter().for_each(|code| self.press(*code));
        self.rest(|_| true);
    }

    /// Writes as an input method does: what it is done with, and what it is not.
    fn compose(&self, done: Option<&str>, open: Option<&str>) -> Image {
        self.desk.control(&Command::Compose { done: done.map(Into::into), open: open.map(Into::into) });
        self.rest(|_| true);
        self.head()
    }
}

#[test]
fn the_entry_is_where_gnomes_is() {
    let stage = Scene { outputs: &["1920x1080"], ..scene() }.open();
    let before = stage.head();
    stage.overview(1);
    let entry = gnome("overview-1", ".search-entry")[0];
    let ours = stage.head();
    // The workspace begins under it.
    let places = (34..90).flat_map(|y| (700..1220).map(move |x| (x, y)));
    let ground = ours.at(700, 89);
    near("the entry", around(places.filter(|(x, y)| ours.at(*x, *y) != ground)), entry);
    stage.key(ESCAPE);
    assert!(stage.head() == before, "Escape closes the overview");
}

#[test]
fn what_is_typed_in_the_overview_is_in_the_entry() {
    let stage = scene().open();
    stage.overview(1);
    let empty = stage.head();
    golden!("shell", "search", empty);
    stage.write(&[N, O, T, E]);
    let written = stage.head();
    golden!("shell", "search-written", written);

    stage.press(HOME);
    stage.write(&[A, BACKSPACE, C, BACKSPACE]);
    stage.key(RIGHT);
    assert!(stage.head() != written, "the caret is after the first letter");
    stage.key(ESCAPE);
    assert!(stage.head() == empty, "Escape empties it first");

    stage.write(&[N, O, T, E]);
    stage.point(645., 62.);
    stage.click(LEFT);
    assert!(stage.head() == empty, "so does its button");
}

#[test]
fn the_keyboard_goes_from_the_entry_to_the_dash_and_back_with_a_letter() {
    let stage = scene().open();
    // The usual pointer position is over a result when the entry expands.
    stage.point(20., 100.);
    stage.overview(1);
    let desk = &stage.desk;
    let rest = desk.capture(1);
    let empty = desk.report().caret.expect("the entry has the keyboard");

    // Get the reference from the entry itself, before the dash borrows the keyboard.
    stage.write(&[N, O]);
    let written = desk.capture(1);
    let end = desk.report().caret.expect("the caret after both letters");
    assert!(end[0] > empty[0]);
    let clear = || {
        stage.press(ESCAPE);
        stage.rest(|r| r.caret == Some(empty));
    };
    let tab = || {
        stage.press(TAB);
        stage.rest(|r| r.caret.is_none());
    };
    clear();
    tab();
    let dash = |picture: &Image| crop(picture, picture.height - 100, 100);
    assert!(dash(&desk.capture(1)) != dash(&rest), "the first item of the dash has the ring");

    // Either key can already be in flight when the compositor hands focus back.
    stage.press(N);
    stage.press(O);
    stage.rest(|r| r.caret == Some(end));
    assert!(desk.capture(1) == written, "the letters are in the entry and the ring is gone");

    clear();
    tab();
    stage.key(ENTER);
    stage.starts("Browser");
    stage.overview(1);
    assert!(desk.capture(1) == rest, "no ring the next time");
    stage.write(&[N, O]);
    assert!(desk.capture(1) == written);
    clear();
    stage.key(ESCAPE);
    stage.overview(1);
    assert!(desk.capture(1) == rest);
}

#[test]
fn a_text_that_is_longer_than_the_entry_and_one_from_the_right() {
    let stage = scene().open();
    stage.overview(1);
    for _ in 0..16 {
        stage.write(&[N, O, T, E]);
    }
    golden!("shell", "search-long", stage.head());
    stage.desk.control(&Command::Key { code: CONTROL, pressed: true });
    stage.press(A);
    stage.desk.control(&Command::Key { code: CONTROL, pressed: false });
    stage.press(N);
    stage.write(&[BACKSPACE]);
    let settings = format!("{PINS}fonts.scale = 2.0");
    let large = Scene { settings: &settings, language: "ar_EG.UTF-8", ..scene() }.open();
    large.overview(1);
    golden!("shell", "search-large-rtl", crop(&large.desk.capture(1), 0, 200));
    large.write(&[N, O, T, E]);
    golden!("shell", "search-written-large-rtl", crop(&large.desk.capture(1), 0, 200));
}

#[test]
fn the_caret_goes_by_sight_in_a_text_from_the_right() {
    let stage = scene().open();
    stage.overview(1);
    let caret = || stage.desk.report().caret.unwrap()[0];
    let keys = |code: u32| {
        let mut places = vec![caret()];
        loop {
            stage.key(code);
            match caret() {
                at if at == *places.last().unwrap() => return places,
                at => places.push(at),
            }
        }
    };
    let mut pictures = Vec::new();
    // One direction, a sign for two letters, and both directions with a number.
    for (text, places, picture) in [
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd}", 5, true),
        ("\u{633}\u{644}\u{627}\u{645}", 5, true),
        ("\u{5e9}\u{5dc} note 12 \u{5d5}", 13, false),
    ] {
        stage.compose(Some(text), None);
        let end = caret();
        let right = keys(RIGHT);
        assert!(right.is_sorted() && right.len() == places, "{text}: {right:?}");
        let mut left = keys(LEFT_KEY);
        left.reverse();
        assert_eq!(left, right, "{text}: the way back is the same one");
        assert_eq!(right[0], end, "{text}: it is after the last letter, which is the leftmost");
        if picture {
            pictures.push(stage.head());
        }
        stage.key(ESCAPE);
    }
    golden!("shell", "search-from-right", Image::row(&pictures));
}

#[test]
fn what_is_selected_in_a_text_of_both_directions_is_in_several_places() {
    let stage = scene().open();
    stage.overview(1);
    stage.compose(Some("note \u{5e9}\u{5dc}\u{5d5}\u{5dd} note"), None);
    let [end, ..] = stage.desk.report().caret.unwrap();
    // From the first word into the middle of the second.
    let [from, to] = [end - 74., end - 49.];
    stage.point(from, 62.);
    stage.desk.control(&Command::Button { code: LEFT, pressed: true });
    stage.point(to, 62.);
    stage.desk.control(&Command::Button { code: LEFT, pressed: false });
    let selected = stage.head();
    let twice = |stage: &Stage| {
        for pressed in [true, false, true, false] {
            stage.desk.control(&Command::Button { code: LEFT, pressed });
        }
        stage.rest(|_| true);
    };
    twice(&stage);
    golden!("shell", "search-selected", Image::row(&[selected, stage.head()]));

    stage.key(ESCAPE);
    stage.compose(Some("note"), None);
    let [end, ..] = stage.desk.report().caret.unwrap();
    stage.compose(Some(" no"), None);
    stage.point(end - 2., 62.);
    twice(&stage);
    let replaced = stage.compose(Some("a"), None);
    stage.key(ESCAPE);
    stage.compose(Some("a no"), None);
    for _ in 0..3 {
        stage.key(LEFT_KEY);
    }
    assert!(stage.head() == replaced, "the word of the letter under the pointer, not the space after it");
}

#[test]
fn what_an_input_method_is_not_done_with_is_underlined_and_changes_in_its_place() {
    let stage = scene().open();
    let caret = || stage.desk.report().caret.unwrap();
    stage.overview(1);
    stage.write(&[N, O, T, E]);
    let written = stage.head();
    stage.key(ESCAPE);
    let empty = caret();
    stage.write(&[N, O]);
    let (before, start) = (stage.head(), caret());
    assert!(start[0] > empty[0] + 10. && start[1..] == empty[1..], "from {empty:?} to {start:?}");
    let first = stage.compose(None, Some("tie"));
    assert_eq!(caret(), start, "a list of choices stays where the word begins");
    let second = stage.compose(None, Some("ti\u{1ebf}ng"));
    golden!("shell", "search-composed", Image::row(&[first, second]));
    assert!(stage.compose(None, None) == before, "it is taken back");

    stage.compose(None, Some("te"));
    assert!(stage.compose(Some("te"), None) == written);
    stage.key(ESCAPE);
    stage.write(&[N]);
    stage.compose(None, Some("o"));
    // One word is done and the next has begun.
    stage.compose(Some("ot"), Some("i"));
    assert!(stage.compose(Some("e"), None) == written);
}
