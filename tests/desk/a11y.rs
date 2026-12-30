//! Zoom, keys for hands that shake or press one at a time, what a screen reader has of the keys, and the windows of an input
//! method at the caret.

use std::{
    fs::File,
    os::{fd::OwnedFd, unix::fs::FileExt as _},
};

use dwerg_comp::control::{Command, Touch};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Client, Desk, Role, budget};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{ContentHint, ContentPurpose};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2;
use x11rb::protocol::{Event as XEvent, xproto::ConnectionExt as _};

use crate::{
    input::{
        press,
        typed::{Method, field, focused, keyboard, method, told, types},
    },
    windows::{BLUE, GREEN, LEFT, RED, app, client::App, ms, plain, rgba, shell, window_at},
    x11::client::x11_app,
};

/// From `linux/input-event-codes.h`.
const EIGHT: u32 = 9;
const MINUS: u32 = 12;
const EQUAL: u32 = 13;
const Q: u32 = 16;
const A: u32 = 30;
const SHIFT: u32 = 42;
const ALT: u32 = 56;
const INSERT: u32 = 110;
const SUPER: u32 = 125;

/// Keysyms.
const SYM_A: u32 = 0x61;
const SYM_SHIFT: u32 = 0xffe1;
const SYM_INSERT: u32 = 0xff63;

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

fn set(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

/// The shell, which hears of all of this.
struct Ears {
    shell: App,
    desktop: DwergDesktopV1,
}

impl Ears {
    fn new(desk: &Desk) -> Self {
        let mut shell = shell(desk);
        let desktop = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        shell.sync();
        Self { shell, desktop }
    }

    /// What it heard of one kind since the last time.
    fn heard(&mut self, event: &str) -> Vec<String> {
        self.shell.sync();
        let told = self.shell.told(&self.desktop).into_iter().filter(|told| told.split(' ').next() == Some(event));
        let told = told.map(str::to_owned).collect();
        self.shell.forget();
        told
    }
}

/// Each square of ten pixels in a colour of its own.
fn squares(x: i32, y: i32) -> u32 {
    0xff00_0040 | ((x / 10 * 20) as u32) << 16 | ((y / 10 * 20) as u32) << 8
}

#[test]
fn zoom_keeps_the_pointer_over_its_pixel_and_a_click_where_it_is_seen() {
    let desk = Desk::start(&["640x480", "1920x1080@120*2"]);
    plain(&desk);
    let mut ears = Ears::new(&desk);
    let mut app = app(&desk);
    for (output, left, scale) in [(1, 0., 1.), (2, 640., 2.)] {
        let window = window_at(&desk, &mut app, "app", (left + 150., 100.), (100, 100), GREEN);
        app.paint_with(&window.surface, (100, 100), squares);
        window.surface.commit();
        app.sync();
        let pointer = (175., 135.);
        desk.control(&Command::Pointer { x: left + pointer.0, y: pointer.1 });
        desk.advance(ms(1000));
        let seen = |x: f64, y: f64| desk.capture(output).at((x * scale) as u32, (y * scale) as u32);
        let of = |x: i32, y: i32| rgba(squares(x, y));
        assert_eq!(seen(pointer.0, pointer.1), of(25, 35), "output {output}");
        ears.heard("Zoom");

        press(&desk, &[SUPER, ALT, EIGHT]);
        desk.advance(ms(100));
        assert_eq!(ears.heard("Zoom"), [format!("Zoom {{ output: {output}, level: 2.0 }}")]);
        assert_eq!(seen(pointer.0, pointer.1), of(25, 35), "output {output}");
        // Everything else is twice as far from there.
        for (x, y) in [(5, 5), (55, 45), (95, 95)] {
            let at = (pointer.0 + f64::from(x - 25) * 2., pointer.1 + f64::from(y - 35) * 2.);
            assert_eq!(seen(at.0, at.1), of(x, y), "output {output}, {x} {y}");
        }

        app.sync();
        app.forget();
        desk.control(&Command::Pointer { x: left + 205., y: 165. });
        for pressed in [true, false] {
            desk.control(&Command::Button { code: LEFT, pressed });
        }
        desk.advance(ms(100));
        assert_eq!(seen(205., 165.), of(55, 65), "output {output}");
        app.sync();
        let moved = app.last(&app.pointer, "Motion").unwrap();
        assert!(moved.contains("surface_x: 55.0, surface_y: 65.0"), "{moved}");
        assert_eq!(app.told(&app.pointer).iter().filter(|event| event.starts_with("Button")).count(), 2);

        // A finger is on the glass, over what is seen there: 205 - 60 is thirty pixels to the left.
        desk.touch(Touch::Down { finger: 0, x: left + 145., y: 165. });
        desk.touch(Touch::Up { finger: 0 });
        app.sync();
        let down = app.last(&app.touch, "Down").unwrap();
        assert!(down.contains("x: 25.0, y: 65.0"), "{down}");

        press(&desk, &[SUPER, ALT, EIGHT]);
        assert_eq!(ears.heard("Zoom"), [format!("Zoom {{ output: {output}, level: 1.0 }}")]);
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        app.sync();
        desk.advance(ms(1000));
    }
}

#[test]
fn the_pointer_and_what_is_on_the_edge_of_the_display_grow_too() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), RED);
    desk.control(&Command::ShowPointer);
    desk.control(&Command::Pointer { x: 0., y: 0. });
    desk.advance(ms(1000));
    let height = || desk.capture(1).bounds(rgba(RED)).unwrap()[3];
    // What of the panel the pointer hides.
    let hidden = |height: u32| {
        let picture = desk.capture(1);
        (0..height).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|(x, y)| picture.at(*x, *y) != rgba(RED)).count()
    };
    let (panel, pointer) = (height(), hidden(32));
    set(&desk, "accessibility.zoom = true\naccessibility.zoom-factor = 2");
    desk.advance(ms(100));
    assert_eq!((panel, height()), (32., 64.));
    let larger = hidden(64);
    assert!(pointer > 0 && larger > pointer * 3 && larger < pointer * 5, "{pointer} {larger}");
}

#[test]
fn zoom_goes_by_keys_by_scrolling_and_by_the_settings() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut ears = Ears::new(&desk);
    desk.control(&Command::Pointer { x: 100., y: 100. });
    let level = |ears: &mut Ears| {
        let heard = ears.heard("Zoom").pop()?;
        heard.split("level: ").nth(1)?.trim_end_matches(" }").parse::<f64>().ok()
    };
    level(&mut ears);
    press(&desk, &[SUPER, ALT, EQUAL]);
    assert_eq!(level(&mut ears), Some(1.25));
    press(&desk, &[SUPER, ALT, MINUS]);
    assert_eq!(level(&mut ears), Some(1.));
    let scroll = |held: &[u32], y: i32| {
        held.iter().for_each(|code| key(&desk, *code, true));
        desk.control(&Command::Wheel { x: 0, y });
        held.iter().for_each(|code| key(&desk, *code, false));
    };
    scroll(&[SUPER], -120);
    assert_eq!(level(&mut ears), None, "that is for the workspaces");
    scroll(&[SUPER, ALT], -120);
    assert_eq!(level(&mut ears), Some(1.25));
    scroll(&[SUPER], -120);
    assert_eq!(level(&mut ears), Some(1.5625));
    scroll(&[SUPER], 240);
    assert_eq!(level(&mut ears), Some(1.));

    set(&desk, "accessibility.zoom = true\naccessibility.zoom-factor = 3");
    assert_eq!(ears.heard("Zoom"), [1, 2].map(|output| format!("Zoom {{ output: {output}, level: 3.0 }}")));
    set(&desk, "");
    assert_eq!(ears.heard("Zoom").len(), 2);
}

/// A magnified output costs no more frames and no more passes than another, and pixels only for what is larger.
#[test]
fn zoom_keeps_to_the_budgets() {
    let desk = Desk::start(&["640x480@120"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 200., y: 200. });
    set(&desk, "accessibility.zoom = true\naccessibility.zoom-factor = 2");
    desk.advance(ms(2000));
    let rests = desk.cost(|| desk.advance(ms(1000)));
    assert_eq!(rests.frames.iter().filter(|frame| frame.changed).count(), 0, "nothing moves");

    let blinks = desk.cost(|| {
        let picture = |x: i32, y: i32| if (90..100).contains(&x) && (80..100).contains(&y) { RED } else { GREEN };
        window.surface.attach(Some(&app.buffer((200, 200), picture)), 0, 0);
        window.surface.damage_buffer(90, 80, 10, 20);
        window.surface.commit();
        app.sync();
        desk.advance(ms(50));
    });
    // The filter mixes one more pixel into each edge.
    assert!((800..=12 * 22 * 4).contains(&blinks.damaged()), "{}", blinks.damaged());

    let moves = desk.cost(|| {
        for step in 0..50 {
            desk.control(&Command::Pointer { x: 200. + f64::from(step), y: 200. });
            desk.advance(ms(10));
        }
    });
    let changed: Vec<_> = moves.frames.iter().filter(|frame| frame.changed).collect();
    assert!(changed.len() > 40, "{}", changed.len());
    budget!("protocols", "pointer-frames", changed.len() as f64 / 50.);
    budget!("desktop", "passes-in-motion", changed.iter().map(|frame| frame.passes).max().unwrap() as u32);
}

#[test]
fn a_modifier_sticks_for_a_key_then_for_all_and_then_no_more() {
    let desk = Desk::start(&["640x480"]);
    let mut ears = Ears::new(&desk);
    let (mut app, _) = focused(&desk);
    let hears = app.keyboard.clone();
    set(&desk, "accessibility.sticky-keys = true");
    // Which ones stick for a key and which for all, and what the shell is to play.
    let mut stuck = || {
        ears.shell.sync();
        let last = ears.shell.last(&ears.desktop, "StickyKeys").unwrap().to_owned();
        let kinds = ears.heard("KeyFeedback").into_iter();
        let kinds = kinds.map(|event| event.split(['(', ')']).nth(1).unwrap().to_owned()).collect::<Vec<_>>();
        let (latched, locked) = last.split_once("locked").unwrap();
        (latched.contains("Shift"), locked.contains("Shift"), kinds.join(" "))
    };
    assert_eq!(stuck(), (false, false, String::new()));
    press(&desk, &[SHIFT]);
    assert_eq!(told(&mut app, &hears), ["Key 42 down", "Modifiers 1 0"]);
    assert_eq!(stuck(), (true, false, "Latched".into()));
    press(&desk, &[A]);
    assert_eq!(told(&mut app, &hears), ["Key 30 down", "Key 30 up", "Key 42 up", "Modifiers 0 0"]);
    press(&desk, &[SHIFT]);
    press(&desk, &[SHIFT]);
    assert_eq!(stuck(), (false, true, "Latched Locked".into()));
    app.sync();
    app.forget();
    press(&desk, &[A]);
    press(&desk, &[A]);
    assert_eq!(told(&mut app, &hears), ["Key 30 down", "Key 30 up", "Key 30 down", "Key 30 up"]);
    press(&desk, &[SHIFT]);
    assert_eq!(stuck(), (false, false, "Unlocked".into()));
    assert_eq!(told(&mut app, &hears), ["Key 42 up", "Modifiers 0 0"]);

    // Held as ever it does not stick.
    press(&desk, &[SHIFT, A]);
    app.sync();
    assert_eq!(told(&mut app, &hears).last().unwrap(), "Modifiers 0 0");
    // Nor does one stay when it is turned off.
    press(&desk, &[SHIFT]);
    set(&desk, "");
    assert_eq!(told(&mut app, &hears).last().unwrap(), "Modifiers 0 0");
}

#[test]
fn two_keys_at_once_turn_sticky_keys_off_when_that_is_wanted() {
    let desk = Desk::start(&["640x480"]);
    let mut ears = Ears::new(&desk);
    let (mut app, _) = focused(&desk);
    let hears = app.keyboard.clone();
    set(&desk, "accessibility.sticky-keys = true\naccessibility.sticky-keys-two-keys-off = true");
    assert!(ears.heard("StickyKeys").last().unwrap().contains("on: 1"));
    press(&desk, &[SHIFT, A]);
    assert!(ears.heard("StickyKeys").last().unwrap().contains("on: 0"));
    app.sync();
    app.forget();
    press(&desk, &[SHIFT]);
    assert_eq!(told(&mut app, &hears).last().unwrap(), "Modifiers 0 0");
}

#[test]
fn a_slow_key_counts_once_it_was_held_for_long_enough() {
    let desk = Desk::start(&["640x480"]);
    let mut ears = Ears::new(&desk);
    let (mut app, _) = focused(&desk);
    let hears = app.keyboard.clone();
    set(&desk, "accessibility.slow-keys = true\naccessibility.slow-keys-delay = 300");
    key(&desk, A, true);
    desk.advance(ms(299));
    assert_eq!(told(&mut app, &hears), [""; 0]);
    desk.advance(ms(2));
    assert_eq!(told(&mut app, &hears), ["Key 30 down"]);
    key(&desk, A, false);
    assert_eq!(told(&mut app, &hears), ["Key 30 up"]);
    assert!(ears.heard("KeyFeedback").pop().unwrap().contains("Accepted"));
    key(&desk, A, true);
    desk.advance(ms(200));
    key(&desk, A, false);
    desk.advance(ms(1000));
    assert_eq!(told(&mut app, &hears), [""; 0]);
    assert!(ears.heard("KeyFeedback").pop().unwrap().contains("Rejected"));
}

#[test]
fn a_key_that_bounces_counts_once_and_the_display_lights_up() {
    let desk = Desk::start(&["640x480"]);
    let mut ears = Ears::new(&desk);
    let (mut app, _) = focused(&desk);
    let hears = app.keyboard.clone();
    set(
        &desk,
        "accessibility.bounce-keys = true\naccessibility.bounce-keys-delay = 300\naccessibility.key-feedback = \"flash\"",
    );
    desk.advance(ms(1000));
    let seen = || desk.capture(1).at(200, 200);
    let rest = seen();
    press(&desk, &[A]);
    desk.advance(ms(100));
    assert_eq!((told(&mut app, &hears).len(), seen()), (2, rest));
    press(&desk, &[A]);
    desk.advance(ms(20));
    assert_eq!(told(&mut app, &hears), [""; 0]);
    let heard = ears.heard("KeyFeedback").pop().unwrap();
    assert!(heard.contains("Rejected") && heard.contains("Flash"), "{heard}");
    assert_ne!(seen(), rest);
    desk.advance(ms(300));
    assert_eq!(seen(), rest);
    press(&desk, &[A]);
    assert_eq!(told(&mut app, &hears), ["Key 30 down", "Key 30 up"]);
}

/// What a program that wants all of it asks for: letters and Shift among its own keys as well.
fn spies(desk: &Desk) {
    desk.control(&Command::WatchKeys {
        all: true,
        grabs: true,
        modifiers: vec![SYM_SHIFT, SYM_A],
        strokes: vec![(SYM_A, 0), (0x41, 1), (SYM_SHIFT, 0)],
    });
    desk.control(&Command::Reset);
}

#[test]
fn a_screen_reader_has_its_commands_for_itself() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let hears = app.keyboard.clone();
    desk.control(&Command::WatchKeys { all: false, grabs: false, modifiers: vec![SYM_INSERT], strokes: Vec::new() });
    desk.control(&Command::Reset);
    press(&desk, &[INSERT, A]);
    assert_eq!(told(&mut app, &hears), [""; 0]);
    let all = [(SYM_INSERT, false), (SYM_A, false), (SYM_A, true), (SYM_INSERT, true)];
    assert_eq!(desk.report().heard_keys, all);
    press(&desk, &[A]);
    assert_eq!(told(&mut app, &hears), ["Key 30 down", "Key 30 up"]);
    assert_eq!(desk.report().heard_keys, all, "only what is its own");
}

#[test]
fn nobody_who_watches_the_keys_hears_what_is_typed_into_a_password_or_at_the_lock() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let hears = app.keyboard.clone();
    let types = |app: &mut App, hears: &_| {
        app.sync();
        app.forget();
        desk.control(&Command::Reset);
        press(&desk, &[A]);
        press(&desk, &[SHIFT, A]);
        let heard = told(app, hears).into_iter().filter(|event| *event == "Key 30 down").count();
        (heard, desk.report().heard_keys.len())
    };
    let input = field(&mut app, ContentPurpose::Normal);
    spies(&desk);
    assert_eq!(types(&mut app, &hears), (0, 6), "or it shows nothing");
    input.set_content_type(ContentHint::None, ContentPurpose::Password);
    input.commit();
    assert_eq!(types(&mut app, &hears), (2, 0));

    // Shift is one of its own and down when the field for the password comes.
    input.set_content_type(ContentHint::None, ContentPurpose::Normal);
    input.commit();
    app.sync();
    key(&desk, SHIFT, true);
    input.set_content_type(ContentHint::None, ContentPurpose::Password);
    input.commit();
    app.sync();
    desk.control(&Command::Reset);
    press(&desk, &[A]);
    assert_eq!(desk.report().heard_keys, []);
    key(&desk, SHIFT, false);

    desk.control(&Command::Lock(true));
    let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
    let part = screen.part(Role::Lock, "", Some(0), (0, 0));
    screen.fill(&part, (640, 480), BLUE);
    let hears = screen.keyboard.clone();
    assert_eq!(types(&mut screen, &hears), (2, 0));
}

/// A window of an input method, with its picture.
fn candidates(program: &mut App, method: &Method, color: u32) -> (WlSurface, ZwpInputPopupSurfaceV2) {
    let surface = program.surface();
    let popup = method.0.get_input_popup_surface(&surface, &program.handle, ());
    program.paint(&surface, (80, 40), color);
    surface.commit();
    program.sync();
    (surface, popup)
}

#[test]
fn the_candidates_of_an_input_method_are_at_the_caret() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let mut program = shell(&desk);
    let method = method(&mut program);
    let input = field(&mut app, ContentPurpose::Normal);
    let caret = |app: &mut App, x, y| {
        input.set_cursor_rectangle(x, y, 1, 16);
        input.commit();
        app.sync();
        desk.advance(ms(500));
    };
    let seen = || desk.capture(1).bounds(rgba(BLUE));
    let (_surface, popup) = candidates(&mut program, &method, BLUE);
    desk.advance(ms(500));
    assert_eq!(seen(), None, "nobody has said where the caret is");
    caret(&mut app, 10, 20);
    assert_eq!(seen(), Some([110., 140., 80., 40.]));
    program.sync();
    let told = |program: &App| program.told(&popup).last().map(|told| (*told).to_owned());
    assert_eq!(told(&program).unwrap(), "TextInputRectangle { x: 0, y: -20, width: 1, height: 16 }");
    // There is no room below it.
    caret(&mut app, 10, 340);
    assert_eq!(seen(), Some([110., 396., 80., 40.]));
    program.sync();
    assert_eq!(told(&program).unwrap(), "TextInputRectangle { x: 0, y: 44, width: 1, height: 16 }");

    // A click on it leaves the keyboard with the field.
    let hears = app.keyboard.clone();
    app.forget();
    desk.control(&Command::Pointer { x: 120., y: 400. });
    for pressed in [true, false] {
        desk.control(&Command::Button { code: LEFT, pressed });
    }
    program.sync();
    assert!(program.last(&program.pointer, "Button").is_some());
    assert_eq!(crate::input::typed::told(&mut app, &hears), [""; 0]);

    desk.control(&Command::Lock(true));
    desk.advance(ms(500));
    assert_eq!(seen(), None);
    desk.control(&Command::Lock(false));
    desk.advance(ms(500));
    input.enable();
    caret(&mut app, 10, 20);
    assert!(seen().is_some());
    input.disable();
    input.commit();
    app.sync();
    desk.advance(ms(500));
    assert_eq!(seen(), None);
}

#[test]
fn the_shell_hears_of_a_field_and_whether_a_finger_chose_it() {
    let desk = Desk::start(&["640x480"]);
    let mut ears = Ears::new(&desk);
    let (mut app, _) = focused(&desk);
    let input = field(&mut app, ContentPurpose::Email);
    let heard = ears.heard("TextField").pop().unwrap();
    assert!(heard.contains("Focused") && heard.contains("Email"), "{heard}");
    desk.touch(Touch::Down { finger: 0, x: 150., y: 150. });
    desk.touch(Touch::Up { finger: 0 });
    input.enable();
    input.set_content_type(ContentHint::None, ContentPurpose::Email);
    input.commit();
    app.sync();
    let heard = ears.heard("TextField").pop().unwrap();
    assert!(heard.contains("Touched"), "{heard}");
    input.disable();
    input.commit();
    app.sync();
    assert!(ears.heard("TextField").pop().unwrap().contains("None"));
}

pub(crate) fn tap(desk: &Desk, x: f64, y: f64) {
    desk.touch(Touch::Down { finger: 0, x, y });
    desk.touch(Touch::Up { finger: 0 });
}

struct Letters(std::sync::mpsc::Sender<wayland_client::protocol::wl_keyboard::Event>);

impl wayland_client::Dispatch<wayland_client::protocol::wl_keyboard::WlKeyboard, Letters>
    for crate::windows::client::Heard
{
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_keyboard::WlKeyboard,
        event: wayland_client::protocol::wl_keyboard::Event,
        letters: &Letters,
        _: &wayland_client::Connection,
        _: &wayland_client::QueueHandle<Self>,
    ) {
        let _ = letters.0.send(event);
    }
}

fn text_of(layout: OwnedFd, size: u32) -> String {
    let mut data = vec![0; size as usize - 1];
    File::from(layout).read_exact_at(&mut data, 0).unwrap();
    String::from_utf8(data).unwrap()
}

/// The layouts that an app was given since the last time.
fn layouts_of(app: &App) -> impl FnMut() -> Vec<String> + use<> {
    use wayland_client::protocol::wl_keyboard::Event;
    let (to, from) = std::sync::mpsc::channel();
    let keyboard = app.seat.get_keyboard(&app.handle, Letters(to));
    move || {
        let _keep = &keyboard;
        let layouts = from.try_iter().filter_map(|event| match event {
            Event::Keymap { fd, size, .. } => Some(text_of(fd, size)),
            _ => None,
        });
        layouts.collect()
    }
}

pub(crate) fn typed_by(app: &App) -> impl FnMut() -> String + use<> {
    use wayland_client::{
        WEnum,
        protocol::wl_keyboard::{Event, KeyState},
    };
    use xkbcommon::xkb;
    let (to, from) = std::sync::mpsc::channel();
    let keyboard = app.seat.get_keyboard(&app.handle, Letters(to));
    let mut keys: Option<xkb::State> = None;
    move || {
        let _keep = &keyboard;
        let mut text = String::new();
        for event in from.try_iter() {
            match event {
                Event::Keymap { fd, size, .. } => {
                    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                    let map = xkb::Keymap::new_from_string(
                        &context,
                        text_of(fd, size),
                        xkb::KEYMAP_FORMAT_TEXT_V1,
                        xkb::KEYMAP_COMPILE_NO_FLAGS,
                    )
                    .unwrap();
                    keys = Some(xkb::State::new(&map));
                }
                Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                    keys.as_mut().unwrap().update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
                Event::Key { key, state: WEnum::Value(KeyState::Pressed), .. } => {
                    text.push_str(&keys.as_ref().unwrap().key_get_utf8((key + 8).into()));
                }
                Event::Leave { .. } => panic!("a tap took focus away from the field"),
                _ => {}
            }
        }
        text
    }
}

#[test]
fn shell_keyboard_types_into_the_touched_field_without_taking_its_focus() {
    for (name, style, contrast) in [("light", "light", false), ("dark", "dark", false), ("contrast", "light", true)] {
        let settings = format!(
            "appearance.style = '{style}'\naccessibility.high-contrast = {contrast}\nkeyboard.layouts = ['us', 'fr']"
        );
        let stage =
            crate::stage::Scene { outputs: &["1000x720"], settings: &settings, windows: &[], ..Default::default() }
                .open();
        let desk = &stage.desk;
        set(desk, &settings);
        let (mut app, _) = focused(desk);
        let ears = app.keyboard.clone();
        let mut typed = typed_by(&app);
        tap(desk, 150., 150.);
        let input = field(&mut app, ContentPurpose::Normal);
        input.set_cursor_rectangle(20, 20, 1, 16);
        input.commit();
        app.sync();
        let picture = |layer: &str| {
            stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open && s.picture.is_some()));
            stage.settle();
            assert!(
                !desk.report().surfaces.iter().any(|s| s.role == u32::from(Role::Osd) && s.name.is_empty() && s.open)
            );
            dwerg_test::golden!("a11y", &format!("keyboard-{layer}-{name}"), desk.capture(1).part((0, 444, 1000, 276)));
        };
        picture("us");
        app.forget();
        tap(desk, 57., 485.);
        let mut keys = Vec::new();
        desk.until("the app gets Q on the US layout", |_| {
            keys.extend(told(&mut app, &ears));
            keys.iter().any(|k| k == "Key 16 up")
        });
        let keys: Vec<_> = keys.iter().filter(|k| k.starts_with("Key ")).map(String::as_str).collect();
        assert_eq!(keys, ["Key 16 down", "Key 16 up"]);
        assert_eq!(typed(), "q");
        desk.touch(Touch::Down { finger: 0, x: 254., y: 485. });
        std::thread::sleep(ms(550));
        picture("held");
        desk.touch(Touch::Move { finger: 0, x: 129., y: 550. });
        desk.touch(Touch::Up { finger: 0 });
        stage.settle();
        let accent = told(&mut app, &ears);
        assert!(accent.iter().any(|k| k.starts_with("Keymap ")), "{accent:?}");
        assert_eq!(typed(), "é");
        tap(desk, 160., 680.);
        picture("fr");
        tap(desk, 57., 485.);
        stage.settle();
        app.sync();
        assert_eq!(typed(), "a");
        tap(desk, 58., 680.);
        picture("symbols");
        tap(desk, 57., 485.);
        stage.settle();
        app.sync();
        assert_eq!(typed(), "1");
        input.disable();
        input.commit();
        app.sync();
        stage.rest(|r| !r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    }
}

/// The board closes when an X11 app has the focus, since that tells of no field. So a program types there with the layout
/// that a Wayland app was given for the board's key.
#[test]
fn shell_keyboard_types_by_layouts_that_every_kind_of_app_reads() {
    let settings = "accessibility.on-screen-keyboard = true\nkeyboard.layouts = ['us']";
    let stage = crate::stage::Scene { outputs: &["1000x720"], settings, windows: &[], ..Default::default() }.open();
    let desk = &stage.desk;
    set(desk, settings);
    let (mut app, _) = focused(desk);
    let mut typed = typed_by(&app);
    let mut layouts = layouts_of(&app);
    let input = field(&mut app, ContentPurpose::Normal);
    input.set_cursor_rectangle(20, 20, 1, 16);
    input.commit();
    app.sync();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    layouts();

    tap(desk, 57., 485.);
    stage.settle();
    app.sync();
    assert_eq!(typed(), "q");
    assert_eq!(layouts(), [""; 0], "it has a key on the layout in use");
    desk.touch(Touch::Down { finger: 0, x: 254., y: 485. });
    std::thread::sleep(ms(550));
    stage.settle();
    desk.touch(Touch::Move { finger: 0, x: 129., y: 550. });
    desk.touch(Touch::Up { finger: 0 });
    stage.settle();
    app.sync();
    assert_eq!(typed(), "é");
    let accent = layouts().remove(0);

    let x11 = x11_app(desk);
    x11.show(x11.window("X11", (400, 50, 200, 200), BLUE));
    desk.until("it is there", |report| report.windows.iter().any(|(.., title)| title == "X11"));
    stage.settle();
    assert!(!desk.report().surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    x11.events();
    let mut program = shell(desk);
    for (layout, key, symbol) in [(None, Q, 0x71), (Some(accent.as_str()), A, 0xe9)] {
        let keyboard = keyboard(&mut program, layout);
        types(&mut program, &keyboard, key);
        desk.settle();
        let pressed = x11.events().into_iter().find_map(|event| match event {
            XEvent::KeyPress(key) => Some(key.detail),
            _ => None,
        });
        let map = x11.connection.get_keyboard_mapping(pressed.unwrap(), 1).unwrap().reply().unwrap();
        assert_eq!(map.keysyms[0], symbol);
        keyboard.destroy();
        program.sync();
    }
}

#[test]
fn shell_shift_lasts_for_one_key_caps_until_released_and_emoji_opens_the_picker() {
    let settings = "keyboard.layouts = ['us']\naccessibility.on-screen-keyboard = true";
    let stage = crate::stage::Scene { outputs: &["1000x720"], settings, windows: &[], ..Default::default() }.open();
    let desk = &stage.desk;
    set(desk, settings);
    let (mut app, _) = focused(desk);
    let mut typed = typed_by(&app);
    let input = field(&mut app, ContentPurpose::Normal);
    input.set_cursor_rectangle(20, 20, 1, 16);
    input.commit();
    app.sync();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    let shift = (80., 615.);
    let q = (57., 485.);
    for (x, y) in [shift, q, q, shift, shift, q, q, shift, q] {
        tap(desk, x, y);
        stage.rest(|_| true);
    }
    app.sync();
    assert_eq!(typed(), "QqQQq");
    tap(desk, 255., 680.);
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "emoji" && s.open));
}

#[test]
fn shell_keyboard_with_a_pointer_and_the_switch_on() {
    let settings = "accessibility.on-screen-keyboard = true";
    let stage = crate::stage::Scene { outputs: &["1000x720"], settings, windows: &[], ..Default::default() }.open();
    let mut app = app(&stage.desk);
    let _window = window_at(&stage.desk, &mut app, "app", (100., 500.), (200, 200), GREEN);
    let input = field(&mut app, ContentPurpose::Password);
    input.set_cursor_rectangle(32, 132, 1, 16);
    input.commit();
    app.sync();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    stage.settle();
    let top = stage.desk.report().places[0].1[1];
    assert!(top + 148. < 444., "the field stayed at {top}");
    let before = stage.desk.capture(1).part((0, 444, 1000, 276));
    stage.desk.touch(Touch::Down { finger: 0, x: 254., y: 485. });
    std::thread::sleep(ms(550));
    stage.settle();
    let after = stage.desk.capture(1).part((0, 444, 1000, 276));
    assert!(before == after, "a password key showed its preview");
    stage.desk.touch(Touch::Up { finger: 0 });
    stage.settle();
    tap(&stage.desk, 947., 680.);
    stage.rest(|r| !r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    assert_eq!(stage.desk.report().places[0].1[1], 500.);
}

#[test]
fn shell_candidates_follow_the_caret_and_leave_with_it() {
    use async_io::block_on;
    use zbus::{connection::Builder, fdo::DBusProxy};
    let bus = crate::notices::Bus::start();
    let sender = "org.kde.kimpanel.inputmethod";
    let builder = Builder::address(&*bus.address).unwrap().name(sender).unwrap();
    let engine = block_on(builder.build()).unwrap();
    let names = block_on(DBusProxy::new(&engine)).unwrap();
    let environment = format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address);
    let stage = crate::stage::Scene {
        outputs: &["1000x720"],
        environment: &[&environment],
        windows: &[],
        ..Default::default()
    }
    .open();
    let panel = "org.kde.impanel";
    stage.desk.until("the panel is listening", |_| block_on(names.name_has_owner(panel.try_into().unwrap())).unwrap());
    let (mut app, _) = focused(&stage.desk);
    let input = field(&mut app, ContentPurpose::Normal);
    input.set_cursor_rectangle(26, 35, 1, 16);
    input.commit();
    app.sync();
    stage.settle();
    let list = (
        vec!["1", "2", "3", "4"],
        vec!["café", "cafés", "caféine", "cafetière"],
        Vec::<String>::new(),
        false,
        true,
        1_i32,
        0_i32,
    );
    block_on(engine.call_method(Some(panel), "/org/kde/impanel", Some("org.kde.impanel2"), "SetLookupTable", &list))
        .unwrap();
    let shown = || {
        stage.rest(|r| r.surfaces.iter().any(|s| s.name == "candidates" && s.open));
        stage.desk.report().surfaces.iter().find(|s| s.name == "candidates").unwrap().rect.unwrap()
    };
    let [x, y, w, h] = shown();
    for body in [false, true] {
        block_on(engine.emit_signal(None::<&str>, "/kimpanel", sender, "ShowLookupTable", &"malformed")).unwrap();
        block_on(engine.emit_signal(None::<&str>, "/kimpanel", sender, "ShowLookupTable", &(body,))).unwrap();
        stage.rest(|r| r.surfaces.iter().any(|s| s.name == "candidates" && s.open) == body);
    }
    // Another input method has nothing to choose from yet, and the one before it has no say any more.
    let other = block_on(Builder::address(&*bus.address).unwrap().build()).unwrap();
    block_on(engine.release_name(sender)).unwrap();
    block_on(other.request_name(sender)).unwrap();
    stage.rest(|r| !r.surfaces.iter().any(|s| s.name == "candidates" && s.open));
    let list_of = block_on(names.get_name_owner(panel.try_into().unwrap())).unwrap();
    block_on(engine.emit_signal(Some(list_of.as_str()), "/kimpanel", sender, "ShowLookupTable", &(true,))).unwrap();
    stage.settle();
    assert!(!stage.desk.report().surfaces.iter().any(|s| s.name == "candidates" && s.open));
    block_on(other.release_name(sender)).unwrap();
    block_on(engine.request_name(sender)).unwrap();
    block_on(engine.call_method(Some(panel), "/org/kde/impanel", Some("org.kde.impanel2"), "SetLookupTable", &list))
        .unwrap();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "candidates" && s.open));
    // As with an input method's own popup, leave 20 px for the leading label and 8 px below the caret.
    assert_eq!([x + 20., y - 8.], [126., 151.]);
    dwerg_test::golden!("a11y", "candidates", stage.desk.capture(1).part((x as u32, y as u32, w as u32, h as u32)));
    input.set_cursor_rectangle(90, 35, 1, 16);
    input.commit();
    app.sync();
    assert_eq!(shown()[0], x + 64.);
    input.disable();
    input.commit();
    app.sync();
    stage.rest(|r| !r.surfaces.iter().any(|s| s.name == "candidates" && s.open));
    input.enable();
    input.set_content_type(ContentHint::HiddenText, ContentPurpose::Normal);
    input.set_cursor_rectangle(26, 35, 1, 16);
    input.commit();
    app.sync();
    stage.settle();
    block_on(engine.call_method(Some(panel), "/org/kde/impanel", Some("org.kde.impanel2"), "SetLookupTable", &list))
        .unwrap();
    stage.settle();
    assert!(!stage.desk.report().surfaces.iter().any(|s| s.name == "candidates" && s.open));
}

#[test]
fn shell_reader_shortcut_starts_and_stops_an_installed_orca() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let tools = tempfile::tempdir().unwrap();
    let orca = tools.path().join("orca");
    let heard = tools.path().join("heard");
    fs::write(&orca, "#!/bin/sh\nprintf '%s' \"$1\" > \"$ORCA_OUT\"\n").unwrap();
    fs::set_permissions(&orca, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("PATH={}:{}", tools.path().display(), std::env::var("PATH").unwrap());
    let out = format!("ORCA_OUT={}", heard.display());
    let stage = crate::stage::Scene { environment: &[&path, &out], ..Default::default() }.open();
    for action in ["--replace", "--quit"] {
        press(&stage.desk, &[SUPER, ALT, 31]);
        stage.desk.until("Orca heard the request", |_| fs::read_to_string(&heard).is_ok_and(|s| s == action));
    }
}

#[test]
fn shell_visual_alert_flashes_for_a_notification_sound() {
    use crate::notices::{Bus, Hints, send};
    let bus = Bus::start();
    let environment = format!("STAGE_SESSION_BUS={}", bus.address);
    let settings = "accessibility.visual-alerts = true";
    let stage =
        crate::stage::Scene { outputs: &["1000x720"], environment: &[&environment], settings, ..Default::default() }
            .open();
    let app = bus.app();
    stage.settle();
    let corner = || stage.desk.capture(1).at(20, 650);
    let before = corner();
    let hints = Hints::from([("sound-name", "message-new-instant".into())]);
    send(&app, "Mail", "New message", "", &[], hints);
    stage.desk.until("the screen lights up outside the banner", |_| corner() != before);
    stage.desk.advance(ms(300));
    assert_eq!(corner(), before);
}

#[test]
fn shell_sticky_modifiers_and_the_zoom_meter_follow_the_compositor() {
    let stage = crate::stage::Scene { outputs: &["1000x720"], machine: &["osd=4000"], ..Default::default() }.open();
    let desk = &stage.desk;
    set(desk, "accessibility.sticky-keys = true");
    let bar = || {
        stage.settle();
        stage.bar(1, 32)
    };
    let nothing = bar();
    press(desk, &[SHIFT]);
    let latched = bar();
    assert!(latched != nothing);
    press(desk, &[SHIFT]);
    let locked = bar();
    assert!(locked != latched && locked != nothing);
    press(desk, &[SHIFT]);
    assert!(bar() == nothing);
    set(desk, "");
    assert!(!desk.report().surfaces.iter().any(|s| s.role == u32::from(Role::Osd) && s.open));
    press(desk, &[SUPER, ALT, EIGHT]);
    desk.until("the zoom level is shown", |r| r.surfaces.iter().any(|s| s.role == u32::from(Role::Osd) && s.open));
}

struct Framework(std::sync::mpsc::Sender<String>, std::sync::Arc<std::sync::Mutex<String>>);

#[zbus::interface(name = "org.fcitx.Fcitx.Controller1")]
impl Framework {
    fn available_input_methods(&self) -> Vec<(String, String, String, String, String, String, bool)> {
        vec![("pinyin".into(), "Pinyin".into(), "拼".into(), "zh".into(), String::new(), "py".into(), true)]
    }

    fn current_input_method(&self) -> String {
        self.1.lock().unwrap().clone()
    }

    #[zbus(name = "SetCurrentIM")]
    fn select(&self, id: &str) {
        *self.1.lock().unwrap() = id.to_owned();
        self.0.send(id.to_owned()).unwrap();
    }

    fn deactivate(&self) {
        self.1.lock().unwrap().clear();
        self.0.send(String::new()).unwrap();
    }
}

#[test]
fn shell_input_sources_include_engines_alongside_the_layout() {
    use async_io::block_on;
    use zbus::connection::Builder;
    let bus = crate::notices::Bus::start();
    let (to, changes) = std::sync::mpsc::channel();
    let builder = Builder::address(&*bus.address).unwrap().name("org.fcitx.Fcitx5").unwrap();
    let active = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let _engine = block_on(builder.serve_at("/controller", Framework(to, active.clone())).unwrap().build()).unwrap();
    let environment = format!("DBUS_SESSION_BUS_ADDRESS={}", bus.address);
    let settings = "keyboard.layouts = ['us']\nkeyboard.input-methods = ['fcitx5:pinyin']";
    let stage =
        crate::stage::Scene { outputs: &["1000x720"], settings, environment: &[&environment], ..Default::default() }
            .open();
    set(&stage.desk, settings);
    stage.settle();
    let layout = stage.bar(1, 32);
    let mut pinyin = None;
    for expected in ["pinyin", ""] {
        press(&stage.desk, &[SUPER, 57]);
        assert_eq!(changes.recv_timeout(ms(10000)).unwrap(), expected);
        stage.settle();
        let bar = stage.bar(1, 32);
        assert_eq!(bar == layout, expected.is_empty());
        if expected == "pinyin" {
            pinyin = Some(bar);
        }
    }
    for (id, expected) in [("pinyin", pinyin.unwrap()), ("keyboard-us", layout)] {
        *active.lock().unwrap() = id.into();
        stage.rest(|_| stage.bar(1, 32) == expected);
    }
    drop(stage);

    use crate::stage::{DOWN, ENTER, Scene, TAB};
    let stage = Scene {
        outputs: &["1000x720"],
        settings,
        environment: &[&environment],
        focus: Some("focus-bar"),
        ..Default::default()
    }
    .open();
    set(&stage.desk, settings);
    stage.settle();
    for key in [TAB, TAB, ENTER] {
        stage.key(key);
    }
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "sources" && s.open));
    stage.key(DOWN);
    stage.key(ENTER);
    assert_eq!(changes.recv_timeout(ms(10000)).unwrap(), "pinyin");
}

fn with_board(stage: &crate::stage::Stage, dialog: &str) -> [f64; 4] {
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open && s.picture.is_some()));
    stage.settle();
    let report = stage.desk.report();
    let rect = |name| report.surfaces.iter().find(|s| s.name == name && s.open).unwrap().rect.unwrap();
    let [_, y, _, h] = rect(dialog);
    assert!(y >= 0. && y + h <= rect("keyboard")[1], "{dialog} at {y} + {h}");
    rect("keyboard")
}

#[test]
fn shell_keyboard_runs_a_command_and_leaves_the_buttons_in_reach() {
    let settings = "accessibility.on-screen-keyboard = true\nkeyboard.layouts = ['us']";
    let stage = crate::stage::Scene {
        outputs: &["1000x720"],
        settings,
        apps: &[("Asdf", "text-editor")],
        ..Default::default()
    }
    .open();
    press(&stage.desk, &[ALT, 60]);
    with_board(&stage, "run");
    for x in [106., 205., 303., 401.] {
        tap(&stage.desk, x, 550.);
    }
    stage.settle();
    tap(&stage.desk, 845., 675.);
    stage.starts("Asdf");
}

#[test]
fn shell_keyboard_answers_wifi_keyring_and_mount_with_no_preview() {
    for (case, output) in [("wifi", "1000x800"), ("unlock", "1000x800"), ("mount", "1000x800"), ("mount", "1000x720")] {
        let environment = format!("STAGE_DIALOG={case}");
        let settings = "accessibility.on-screen-keyboard = true\nkeyboard.layouts = ['us']";
        let stage =
            crate::stage::Scene { outputs: &[output], settings, environment: &[&environment], ..Default::default() }
                .open();
        let [_, top, _, height] = with_board(&stage, "ask");
        assert!(height >= 196.);
        let y = top + height * 0.375;
        let desk = &stage.desk;
        let board = || desk.capture(1).part((0, top as u32, 1000, height as u32));
        let before = board();
        desk.touch(Touch::Down { finger: 0, x: 106., y });
        std::thread::sleep(ms(550));
        stage.settle();
        assert!(before == board(), "{case} showed an accent or key preview");
        desk.touch(Touch::Up { finger: 0 });
        for x in [205., 303., 401.] {
            tap(desk, x, y);
        }
        if case == "wifi" {
            for x in [106., 205., 303., 401.] {
                tap(desk, x, y);
            }
        }
        stage.settle();
        tap(desk, 845., top + height * 0.875);
        stage.starts("answered");
    }
}

#[test]
fn shell_keyboard_touch_opens_an_already_focused_wifi_field() {
    let stage =
        crate::stage::Scene { outputs: &["1000x800"], environment: &["STAGE_DIALOG=wifi"], ..Default::default() }
            .open();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "ask" && s.open && s.picture.is_some()));
    assert!(!stage.desk.report().surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    tap(&stage.desk, 500., 405.);
    with_board(&stage, "ask");
    for x in [106., 205., 303., 401.].repeat(2) {
        tap(&stage.desk, x, 630.);
    }
    stage.settle();
    tap(&stage.desk, 845., 755.);
    stage.starts("answered");
}

#[test]
fn shell_keyboard_pans_the_fullscreen_field_and_restores_its_picture() {
    let settings = "accessibility.on-screen-keyboard = true";
    let stage = crate::stage::Scene { outputs: &["1000x720"], settings, windows: &[], ..Default::default() }.open();
    let desk = &stage.desk;
    let mut app = app(desk);
    let window = app.bare_window();
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.paint_with(&window.surface, (1000, 720), |_, y| if (640..656).contains(&y) { RED } else { GREEN });
    window.surface.commit();
    app.sync();
    stage.settle();
    assert_eq!(desk.capture(1).at(160, 640), rgba(RED));
    let input = field(&mut app, ContentPurpose::Normal);
    input.set_cursor_rectangle(160, 640, 1, 16);
    input.commit();
    app.sync();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    stage.settle();
    let picture = desk.capture(1);
    let stripe = (0..444).find(|y| picture.at(160, *y) == rgba(RED));
    assert!(stripe.is_some_and(|y| y + 16 <= 444), "{stripe:?}");
    tap(desk, 947., 680.);
    stage.rest(|r| !r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    stage.settle();
    assert_eq!(desk.capture(1).at(160, 640), rgba(RED));
}

#[test]
fn shell_keyboard_repeats_backspace_until_release() {
    let settings = "accessibility.on-screen-keyboard = true";
    let stage = crate::stage::Scene { outputs: &["1000x720"], settings, windows: &[], ..Default::default() }.open();
    let desk = &stage.desk;
    let (mut app, _) = focused(desk);
    let ears = app.keyboard.clone();
    let _input = field(&mut app, ContentPurpose::Normal);
    app.sync();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    let backspace = || desk.capture(1).part((870, 590, 110, 50));
    let idle = backspace();
    desk.touch(Touch::Down { finger: 0, x: 929., y: 615. });
    let mut keys = Vec::new();
    desk.until("Backspace repeats", |_| {
        keys.extend(told(&mut app, &ears));
        keys.iter().filter(|key| *key == "Key 14 up").count() >= 3
    });
    assert!(backspace() != idle);
    desk.touch(Touch::Up { finger: 0 });
    stage.rest(|_| backspace() == idle);
    // The test client has its own Wayland queue. Drain the last held strokes at the release frame.
    keys.extend(told(&mut app, &ears));
    let strokes: Vec<_> = keys.iter().filter(|key| key.starts_with("Key 14 ")).map(String::as_str).collect();
    assert!(strokes.chunks(2).all(|pair| pair == ["Key 14 down", "Key 14 up"]), "{strokes:?}");
    stage.settle();
    assert!(!told(&mut app, &ears).iter().any(|key| key.starts_with("Key 14 ")));
}

#[test]
fn shell_keyboard_writes_czech_and_combining_marks_in_a_private_field() {
    let settings = "accessibility.on-screen-keyboard = true\nkeyboard.layouts = ['cz']";
    let stage = crate::stage::Scene { outputs: &["1000x720"], settings, windows: &[], ..Default::default() }.open();
    let desk = &stage.desk;
    set(desk, settings);
    let (mut app, _) = focused(desk);
    let mut typed = typed_by(&app);
    let _input = field(&mut app, ContentPurpose::Password);
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "keyboard" && s.open));
    for (x, y) in [(58., 680.), (64., 615.)] {
        tap(desk, x, y);
        stage.settle();
    }
    for i in 0..10 {
        tap(desk, 57. + 98.4 * f64::from(i), 485.);
    }
    stage.settle();
    app.sync();
    let text = typed();
    assert!(text.contains('ě') && text.contains('ř') && text.contains('\u{30c}'), "{text:?}");
}

#[test]
fn shell_keyboard_comes_for_the_search_of_the_overview_when_a_finger_is_put_on_it() {
    let stage = crate::stage::Scene { outputs: &["1000x720"], ..Default::default() }.open();
    let desk = &stage.desk;
    let is_open = || {
        stage.settle();
        desk.report().surfaces.iter().any(|s| s.name == "keyboard" && s.open)
    };
    tap(desk, 40., 100.);
    stage.overview(1);
    assert!(!is_open(), "it came with the overview");
    let search = desk.report().surfaces.into_iter().find(|s| s.role == u32::from(Role::Search)).unwrap();
    let [x, y, width, height] = search.rect.unwrap();
    tap(desk, x + width / 2., y + height / 2.);
    assert!(is_open());
    for _ in 0..2 {
        tap(desk, 57., 485.);
        assert!(is_open(), "it went with the first letter");
    }
    stage.overview(0);
    assert!(!is_open());
    stage.overview(1);
    assert!(!is_open(), "it came with the overview after a letter");
}
