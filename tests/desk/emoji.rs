//! The picker for emoji, with an app that has a text field.

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_comp::control::Command;
use dwerg_test::{Image, budget, golden};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{ContentHint, ContentPurpose, ZwpTextInputV3},
};

use zbus::{connection::Builder, zvariant::Value};

use crate::{
    protocols::activation::token,
    stage::*,
    windows::{
        app,
        client::{App, Window},
    },
};

/// Codes of `linux/input-event-codes.h`.
const BACKSPACE: u32 = 14;
const CONTROL: u32 = 29;
const SHIFT: u32 = 42;
const SUPER: u32 = 125;
const PERIOD: u32 = 52;
const PAGE_DOWN: u32 = 109;
const ONE: u32 = 2;
const P: u32 = 25;

/// Letters on an American keyboard.
fn codes(text: &str) -> Vec<u32> {
    let rows = [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];
    let code = |letter: char| {
        let found = rows.iter().find_map(|(first, row)| row.find(letter).map(|at| first + at as u32));
        if letter == ' ' { 57 } else { found.unwrap() }
    };
    text.chars().map(code).collect()
}

/// An editor with a caret in its field, and the desktop round it.
struct Writing {
    stage: Stage,
    app: App,
    input: ZwpTextInputV3,
    _window: Window,
}

const SIZE: (i32, i32) = (700, 600);

const PLAIN: (ContentHint, ContentPurpose) = (ContentHint::None, ContentPurpose::Normal);

fn writing(output: &str, settings: &str, (hint, purpose): (ContentHint, ContentPurpose)) -> Writing {
    let stage = Scene { outputs: &[output], settings, windows: &[], ..Scene::default() }.open();
    let mut app = app(&stage.desk);
    let manager: ZwpTextInputManagerV3 = app.bind();
    let input = manager.get_text_input(&app.seat, &app.handle, ());
    let window = app.window(SIZE, 0xff80_8080);
    app.sync();
    input.enable();
    input.set_content_type(hint, purpose);
    input.set_cursor_rectangle(100, 60, 2, 20);
    input.commit();
    app.sync();
    app.forget();
    stage.settle();
    Writing { stage, app, input, _window: window }
}

fn dark() -> Writing {
    writing("900x800", "appearance.style = \"dark\"", PLAIN)
}

impl Writing {
    /// Presses keys together, the last one last.
    fn chord(&self, held: &[u32], code: u32) {
        held.iter().for_each(|code| self.hold(*code, true));
        self.stage.press(code);
        held.iter().rev().for_each(|code| self.hold(*code, false));
        self.stage.rest(|_| true);
    }

    fn hold(&self, code: u32, pressed: bool) {
        self.stage.desk.control(&Command::Key { code, pressed });
    }

    fn open(&self) {
        self.chord(&[SUPER], PERIOD);
        assert!(self.is_open());
    }

    fn write(&self, text: &str) {
        codes(text).into_iter().for_each(|code| self.stage.press(code));
        self.stage.rest(|_| true);
    }

    fn surface(&self) -> dwerg_comp::control::Surface {
        self.stage.desk.report().surfaces.into_iter().find(|surface| surface.name == "emoji").unwrap()
    }

    fn is_open(&self) -> bool {
        self.surface().open
    }

    /// Left, top, width and height of the picker on the desktop.
    fn place(&self) -> [f64; 4] {
        self.surface().rect.unwrap()
    }

    /// The picker as the screen has it.
    fn picture(&self) -> Image {
        self.stage.desk.frame();
        let whole = self.stage.desk.capture(1);
        let report = self.stage.desk.report();
        let scale = report.outputs[0].scale;
        let [left, top, width, height] = self.place().map(|side| (side * scale).round() as usize);
        let rows = (top..top + height).flat_map(|y| {
            let start = (y * whole.width as usize + left) * 4;
            whole.pixels[start..start + width * 4].to_vec()
        });
        Image { width: width as u32, height: height as u32, pixels: rows.collect() }
    }

    /// Points at a cell in view, by its column and its row.
    fn point(&self, column: u32, row: u32) {
        let [left, top, ..] = self.place();
        self.stage.point(left + 13. + 40. * (f64::from(column) + 0.5), top + 49. + 40. * (f64::from(row) + 0.5));
    }

    /// What the app was told to type, and how many bytes to delete.
    fn typed(&mut self) -> Vec<String> {
        self.app.sync();
        let told = self.app.told(&self.input).into_iter().filter_map(|event| {
            let text = event.strip_prefix("CommitString { text: Some(\"").and_then(|text| text.strip_suffix("\") }"));
            let deleted = || event.strip_prefix("DeleteSurroundingText { before_length: ")?.split(',').next();
            // It is written as Rust writes it, with the joiners as numbers.
            let text = text.map(|text| text.replace("\\u{fe0f}", "\u{fe0f}").replace("\\u{200d}", "\u{200d}"));
            text.or_else(|| Some(format!("-{}", deleted()?)))
        });
        told.collect()
    }
}

#[test]
fn it_opens_under_the_caret_in_both_schemes() {
    for (scheme, output) in
        [("dark", "900x800"), ("light", "900x800"), ("dark", "1800x1600@60*2"), ("light", "1800x1600@60*2")]
    {
        let writing = writing(output, &format!("appearance.style = \"{scheme}\""), PLAIN);
        writing.open();
        let [left, top, _, high] = writing.stage.desk.report().caret.unwrap();
        assert_eq!(writing.place(), [left - 20., top + high + 8., 386., 386.]);
        let scale = if output.contains('*') { "2x" } else { "1x" };
        golden!("2I", &format!("picker-{scheme}-{scale}"), writing.picture());
    }
}

#[test]
fn it_is_on_the_screen_with_the_frame_after_the_key() {
    let writing = dark();
    let desk = &writing.stage.desk;
    // Where nothing of the picker comes to lie under it.
    writing.stage.point(5., 790.);
    let before = writing.surface().commits;
    writing.hold(SUPER, true);
    desk.control(&Command::Reset);
    writing.hold(PERIOD, true);
    let pressed = desk.report().now;
    desk.frame();
    let report = desk.report();
    let first = report.frames.iter().position(|frame| frame.changed && frame.drawn_at >= pressed).unwrap();
    budget!("2I", "frames-before-it-is-there", first as u32);
    assert!(writing.is_open());
    let there = desk.capture(1);
    budget!("2I", "commits-to-open", (writing.surface().commits - before) as u32);
    writing.hold(PERIOD, false);
    writing.hold(SUPER, false);
    writing.stage.rest(|_| true);
    assert!(there == desk.capture(1), "the first picture is the whole one");
}

#[test]
fn letters_right_after_the_key_are_looked_for_in_every_language_and_the_app_hears_none() {
    let mut writing = dark();
    let press = |code| [true, false].map(|pressed| Command::Key { code, pressed });
    let mut keys = vec![Command::Key { code: SUPER, pressed: true }];
    keys.extend(press(PERIOD));
    keys.push(Command::Key { code: SUPER, pressed: false });
    keys.extend(codes("cora").into_iter().flat_map(press));
    writing.stage.desk.control(&Command::Together(keys));
    writing.stage.rest(|_| true);
    golden!("2I", "picker-search", writing.picture());
    writing.app.sync();
    assert!(writing.app.last(&writing.app.keyboard, "Leave").is_none(), "it kept the focus");
    writing.app.forget();
    writing.stage.key(ENTER);
    assert_eq!(writing.typed(), ["❤\u{fe0f}"]);
    assert!(!writing.is_open());
    assert!(writing.app.last(&writing.app.keyboard, "Key {").is_none());

    // The next time it is as it was, and the heart is the most used.
    writing.open();
    writing.stage.key(ENTER);
    assert_eq!(writing.typed(), ["❤\u{fe0f}"; 2]);
    let kept = fs::read_to_string(writing.stage.folder().join("state/dwerg/emoji")).unwrap();
    assert!(kept.contains("❤\u{fe0f}\t2.000\t"), "{kept}");
}

#[test]
fn shift_and_the_pin_insert_several_and_backspace_takes_them_back() {
    let mut writing = dark();
    writing.open();
    writing.write("fire");
    for _ in 0..2 {
        writing.chord(&[SHIFT], ENTER);
    }
    writing.chord(&[CONTROL], P);
    writing.stage.key(ENTER);
    assert_eq!(writing.typed(), ["🔥"; 3]);
    assert!(writing.is_open());
    writing.app.forget();
    writing.chord(&[CONTROL], BACKSPACE);
    assert!(writing.typed().is_empty(), "that emptied the search");
    for _ in 0..4 {
        writing.stage.key(BACKSPACE);
    }
    assert_eq!(writing.typed(), ["-4"; 3]);
    writing.write("fire");
    writing.stage.key(ESCAPE);
    assert!(writing.is_open(), "Escape empties the search first");
    writing.stage.key(ESCAPE);
    assert!(!writing.is_open());
    writing.open();
    writing.stage.key(ENTER);
    assert!(!writing.is_open(), "the pin is off again");
}

#[test]
fn a_skin_tone_is_remembered_for_its_emoji() {
    let mut writing = dark();
    writing.open();
    writing.write("waving hand");
    writing.chord(&[ALT], DOWN);
    golden!("2I", "tones", writing.picture());
    writing.stage.key(ESCAPE);
    assert!(writing.is_open());
    writing.chord(&[ALT], DOWN);
    writing.stage.key(ONE + 3);
    writing.stage.key(ENTER);
    writing.open();
    writing.write("waving hand");
    writing.stage.key(ENTER);
    // Another one takes the tone that was picked last.
    writing.open();
    writing.write("thumbs up");
    writing.stage.key(ENTER);
    assert_eq!(writing.typed(), ["👋🏽", "👋🏽", "👍🏽"]);

    writing.app.forget();
    writing.open();
    writing.write("woman and man holding hands");
    writing.chord(&[ALT], DOWN);
    writing.stage.key(DOWN);
    writing.stage.key(ONE + 5);
    golden!("2I", "tones-of-two", writing.picture());
    writing.stage.key(ENTER);
    assert_eq!(writing.typed(), ["👩🏽\u{200d}🤝\u{200d}👨🏿"]);
}

#[test]
fn the_pointer_selects_once_it_moves_and_inserts() {
    let mut writing = dark();
    writing.open();
    let opened = writing.picture();
    writing.stage.key(ESCAPE);
    writing.point(3, 1);
    writing.open();
    assert!(writing.picture() == opened, "it was there before the picker");
    writing.point(4, 1);
    assert!(writing.picture() != opened);
    writing.stage.click(LEFT);
    assert_eq!(writing.typed(), ["🚀"]);
    assert!(!writing.is_open());

    writing.open();
    // The rocket is before it now.
    writing.point(8, 6);
    writing.point(2, 0);
    writing.stage.click(RIGHT_BUTTON);
    writing.stage.point(writing.place()[0] + 200., writing.place()[1] + 320.);
    writing.stage.click(LEFT);
    assert!(writing.is_open(), "a click beside the strip closes only that");
    writing.stage.desk.control(&Command::Pointer { x: 890., y: 790. });
    writing.stage.click(LEFT);
    assert!(!writing.is_open(), "and one outside closes the picker");
}

#[test]
fn a_long_press_offers_the_tones_and_one_without_tones_is_a_click() {
    let mut writing = dark();
    let long_press = |writing: &Writing, column| {
        writing.open();
        writing.point(8, 5);
        writing.point(column, 0);
        writing.stage.desk.control(&Command::Button { code: LEFT, pressed: true });
        std::thread::sleep(Duration::from_millis(500));
        writing.stage.button(false);
    };
    long_press(&writing, 1);
    assert!(writing.is_open());
    writing.stage.key(ONE + 1);
    writing.stage.key(ENTER);
    long_press(&writing, 1);
    assert!(!writing.is_open());
    assert_eq!(writing.typed(), ["👍🏻", "😂"]);
}

#[test]
fn the_wheel_goes_by_three_lines_and_fingers_leave_a_whole_one() {
    let writing = dark();
    writing.open();
    let first = writing.picture();
    writing.point(4, 6);
    let turn = |y| {
        writing.stage.desk.control(&Command::Wheel { x: 0, y });
        writing.stage.settle();
    };
    turn(120);
    let third = writing.picture();
    assert!(third != first);
    turn(-120);
    let fingers = |by: &[f64]| {
        by.iter().for_each(|y| {
            writing.stage.desk.control(&Command::Fingers { x: 0., y: *y });
            writing.stage.rest(|_| true);
        });
        writing.stage.settle();
    };
    fingers(&[60., 45., 0.]);
    assert!(writing.picture() == third, "105 pixels are nearest to three lines");
}

#[test]
fn sections_characters_and_the_keys_that_are_held() {
    let mut writing = dark();
    writing.open();
    writing.chord(&[SHIFT], TAB);
    writing.stage.settle();
    golden!("2I", "characters", writing.picture());
    writing.stage.key(TAB);
    writing.stage.key(PAGE_DOWN);
    writing.stage.key(UP);
    writing.stage.settle();
    writing.hold(SHIFT, true);
    writing.hold(ALT, true);
    writing.stage.rest(|_| true);
    golden!("2I", "held", writing.picture());
    writing.hold(SHIFT, false);
    writing.stage.key(ONE + 1);
    writing.hold(ALT, false);
    assert_eq!(writing.typed().len(), 1);
    assert!(!writing.is_open());
}

#[test]
fn nothing_found_and_a_larger_font_with_a_theme() {
    let settings = "appearance.style = \"dark\"\nfonts.scale = 1.25\n[appearance.colours]\nsurface = \"#1c1b1a\"\n\
                    control = \"#343331\"\ntext = \"#cecdc3\"\nfocus = \"#4385be\"\n";
    let mut writing = writing("900x800", settings, PLAIN);
    writing.open();
    golden!("2I", "picker-large", writing.picture());
    writing.write("qwzx");
    golden!("2I", "nothing", writing.picture());
    writing.stage.key(ENTER);
    assert!(writing.typed().is_empty() && writing.is_open());
}

#[test]
fn a_secret_field_gets_a_sign_and_nothing_is_remembered() {
    let password = (ContentHint::None, ContentPurpose::Password);
    let hidden = (ContentHint::HiddenText | ContentHint::SensitiveData, ContentPurpose::Normal);
    for kind in [password, hidden] {
        let mut writing = writing("900x800", "", kind);
        writing.open();
        writing.write("euro");
        writing.stage.key(ENTER);
        writing.open();
        writing.write("waving hand");
        writing.chord(&[ALT], DOWN);
        writing.stage.key(ONE + 3);
        writing.stage.key(ENTER);
        writing.open();
        writing.write("waving hand");
        writing.stage.key(ENTER);
        assert_eq!(writing.typed(), ["€", "👋🏽", "👋"], "{kind:?}");
        writing.stage.settle();
        assert!(!writing.stage.folder().join("state/dwerg/emoji").exists(), "{kind:?}");
    }
}

#[test]
fn without_a_window_it_says_for_a_second_that_the_emoji_was_copied() {
    let stage = Scene { outputs: &["900x800"], windows: &[], ..Scene::default() }.open();
    let is_open = || stage.desk.report().surfaces.iter().any(|surface| surface.name == "emoji" && surface.open);
    stage.desk.control(&Command::Key { code: SUPER, pressed: true });
    stage.press(PERIOD);
    stage.desk.control(&Command::Key { code: SUPER, pressed: false });
    stage.rest(|_| true);
    assert!(is_open());
    let begin = Instant::now();
    stage.press(ENTER);
    stage.rest(|_| !is_open());
    assert!(begin.elapsed() >= Duration::from_millis(900), "{:?}", begin.elapsed());
}

#[test]
fn it_closes_when_another_window_has_the_focus() {
    let mut writing = dark();
    writing.open();
    let _other = writing.app.window((300, 200), 0xffe0_1b24);
    writing.app.sync();
    writing.stage.rest(|_| true);
    assert!(!writing.is_open());
}

/// A bus of a user, for one test.
struct Bus(Child, String);

impl Bus {
    fn start() -> Self {
        #[allow(
            clippy::disallowed_methods,
            reason = "this process is no compositor that has to protect what it starts"
        )]
        let mut child = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
        Self(child, address.trim().to_owned())
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[test]
fn a_button_in_an_app_opens_it_over_the_bus() {
    let bus = Bus::start();
    let environment = [format!("DBUS_SESSION_BUS_ADDRESS={}", bus.1)];
    let scene = Scene { outputs: &["900x800"], environment: &[&environment[0]], windows: &[], ..Scene::default() };
    let stage = scene.open();
    let mut app = app(&stage.desk);
    let _window = app.window(SIZE, 0xff80_8080);
    stage.settle();
    let is_open = || stage.desk.report().surfaces.iter().any(|surface| surface.name == "emoji" && surface.open);
    let caller = block_on(Builder::address(&*bus.1).unwrap().build()).unwrap();
    let ask = |token: &str| {
        let platform = HashMap::from([("activation-token", Value::from(token))]);
        let body = ("emoji-picker", Vec::<Value<'_>>::new(), platform);
        let to = Some("org.dwerg.Shell");
        let call =
            caller.call_method(to, "/org/dwerg/Shell", Some("org.freedesktop.Application"), "ActivateAction", &body);
        block_on(call).map(drop)
    };
    // The shell takes its name in its own time.
    let begin = Instant::now();
    while let Err(error) = ask("nobody pressed anything") {
        assert!(begin.elapsed() < Duration::from_secs(60), "{error}");
        std::thread::sleep(Duration::from_millis(20));
    }
    stage.rest(|_| true);
    assert!(!is_open());
    stage.point(450., 400.);
    stage.click(LEFT);
    app.sync();
    let serial = app.serial(&app.pointer);
    let token = token(&mut app, Some(serial));
    ask(&token).unwrap();
    stage.rest(|_| is_open());
    stage.press(ENTER);
    stage.rest(|_| !is_open());
}
