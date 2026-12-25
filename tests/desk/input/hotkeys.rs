//! `xx-hotkey-v1`: keys and buttons that an app hears of while another one has the focus.

use dwerg_protocol::hotkey::client::{
    xx_hotkey_manager_v1::{Modifiers, XxHotkeyManagerV1 as Manager},
    xx_hotkey_v1::XxHotkeyV1 as Hotkey,
};
use dwerg_test::{Client, Role};

use super::*;
use crate::windows::{GREEN, app, client::App, shell, window_at};

/// From `xkbcommon-keysyms.h` and `linux/input-event-codes.h`.
const SYM_X: u32 = 0x78;
const SYM_Z: u32 = 0x7a;
pub const SYM_F9: u32 = 0xffc6;
const SYM_KP_1: u32 = 0xffb1;
const SYM_KP_END: u32 = 0xff9c;
const SYM_LEFT: u32 = 0xff51;
const SYM_RETURN: u32 = 0xff0d;
const SYM_ACUTE: u32 = 0xfe51;
const SYM_CTRL: u32 = 0xffe3;
const SYM_SPACE: u32 = 0x20;
const SYM_PLAY: u32 = 0x1008_ff14;
const F9: u32 = 67;
const KP_1: u32 = 79;
const SIDE: u32 = 0x113;

/// Asks for a key, and says what came of it.
pub fn wants(app: &mut App, manager: &Manager, sym: u32, held: Modifiers) -> (Hotkey, String) {
    let hotkey = manager.create_hotkey(&app.handle, ());
    hotkey.set_key_trigger(sym, held);
    hotkey.commit();
    (hotkey.clone(), news(app, &hotkey).join(" "))
}

/// What a hotkey was told since the last time, by name, and why not where it was denied.
fn news(app: &mut App, hotkey: &Hotkey) -> Vec<String> {
    app.sync();
    let name = |event: &str| match event.split("reason: Value(").nth(1) {
        Some(reason) => reason.split(')').next().unwrap().to_owned(),
        None => event.split(' ').next().unwrap().to_owned(),
    };
    let news = app.told(hotkey).into_iter().map(name).collect();
    app.forget();
    news
}

/// How many keys and buttons went down or up in an app.
fn heard(app: &mut App) -> usize {
    app.sync();
    let events = app.told(&app.keyboard).into_iter().chain(app.told(&app.pointer));
    let count = events.filter(|event| event.starts_with("Key ") || event.starts_with("Button")).count();
    app.forget();
    count
}

pub const NONE: Modifiers = Modifiers::empty();

#[test]
fn a_hotkey_fires_down_and_up_while_another_app_has_the_focus_which_hears_nothing() {
    let desk = Desk::start(&["640x480"]);
    let (mut game, mut discord) = (app(&desk), app(&desk));
    window_at(&desk, &mut game, "game", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 200., y: 200. });
    let manager = discord.bind::<Manager>();
    manager.set_app_id("com.discordapp.Discord".into());
    let (talk, said) = wants(&mut discord, &manager, SYM_F9, NONE);
    assert_eq!(said, "Bound");
    let side = manager.create_hotkey(&discord.handle, ());
    side.set_button_trigger(SIDE, NONE);
    side.commit();
    assert_eq!(news(&mut discord, &side), ["Bound"]);
    heard(&mut game);

    key(&desk, F9, true);
    assert_eq!(news(&mut discord, &talk), ["Triggered"]);
    desk.advance(ms(2000));
    assert_eq!(news(&mut discord, &talk), [""; 0], "it does not repeat");
    key(&desk, F9, false);
    assert_eq!(news(&mut discord, &talk), ["Released"]);
    desk.control(&Command::Button { code: SIDE, pressed: true });
    assert_eq!(news(&mut discord, &side), ["Triggered"]);
    desk.control(&Command::Button { code: SIDE, pressed: false });
    assert_eq!(news(&mut discord, &side), ["Released"]);
    assert_eq!(heard(&mut game), 0);

    // With something held it is another key, and the game's.
    press(&desk, &[SHIFT, F9]);
    assert_eq!(news(&mut discord, &talk), [""; 0]);
    assert_eq!(heard(&mut game), 4);
    talk.destroy();
    discord.sync();
    press(&desk, &[F9]);
    assert_eq!(heard(&mut game), 2);
}

#[test]
fn what_is_held_is_ended_whatever_happens_to_the_rest() {
    let desk = Desk::start(&["640x480"]);
    let mut discord = app(&desk);
    let manager = discord.bind::<Manager>();
    let (talk, _) = wants(&mut discord, &manager, SYM_X, Modifiers::Ctrl);
    // Ctrl is let go first, as hands do.
    key(&desk, CTRL, true);
    key(&desk, X, true);
    key(&desk, CTRL, false);
    assert_eq!(news(&mut discord, &talk), ["Triggered"]);
    // The app takes another key while this one is down.
    talk.set_key_trigger(SYM_F9, NONE);
    talk.commit();
    discord.sync();
    key(&desk, X, false);
    assert_eq!(news(&mut discord, &talk), ["Bound", "Released"]);
    // One that is gone meanwhile hears nothing, and nobody else does.
    key(&desk, F9, true);
    talk.destroy();
    key(&desk, F9, false);
    discord.sync();
}

#[test]
fn what_writes_is_refused_and_what_the_desktop_has_too() {
    let desk = Desk::start(&["640x480"]);
    let mut discord = app(&desk);
    let manager = discord.bind::<Manager>();
    let ctrl_shift = Modifiers::Ctrl | Modifiers::Shift;
    for (sym, held, said) in [
        (SYM_X, NONE, "NotPermitted"),
        (SYM_X, Modifiers::Shift, "NotPermitted"),
        (SYM_SPACE, NONE, "NotPermitted"),
        (SYM_RETURN, NONE, "NotPermitted"),
        (SYM_ACUTE, NONE, "NotPermitted"),
        (SYM_CTRL, NONE, "NotPermitted"),
        (SYM_SPACE, Modifiers::Super, "AlreadyBound"),
        (SYM_PLAY, NONE, "AlreadyBound"),
        (SYM_X, ctrl_shift, "Bound"),
        (SYM_X, Modifiers::Super, "Bound"),
        (SYM_KP_1, NONE, "NotPermitted"),
        (SYM_KP_END, NONE, "NotPermitted"),
        (SYM_LEFT, Modifiers::Shift, "NotPermitted"),
        (SYM_KP_1, Modifiers::Ctrl, "Bound"),
        (SYM_F9, Modifiers::Shift, "Bound"),
    ] {
        assert_eq!(wants(&mut discord, &manager, sym, held).1, said, "{sym:x} {held:?}");
    }
    let button = manager.create_hotkey(&discord.handle, ());
    for (code, held) in [(LEFT, NONE), (LEFT, Modifiers::Ctrl), (LEFT + 2, NONE)] {
        button.set_button_trigger(code, held);
        button.commit();
        assert_eq!(news(&mut discord, &button), ["NotPermitted"]);
    }
}

#[test]
fn a_refusal_leaves_the_hotkey_there_was_and_the_users_own_shortcut_takes_it() {
    let desk = Desk::start(&["640x480"]);
    let mut discord = app(&desk);
    let manager = discord.bind::<Manager>();
    let (talk, _) = wants(&mut discord, &manager, SYM_F9, NONE);
    talk.set_key_trigger(SYM_X, NONE);
    talk.commit();
    discord.sync();
    press(&desk, &[X]);
    press(&desk, &[F9]);
    assert_eq!(news(&mut discord, &talk), ["NotPermitted", "Triggered", "Released"]);
    settings(&desk, "[keys]\noverview = [\"F9\"]");
    assert_eq!(news(&mut discord, &talk), ["Revoked"]);
    press(&desk, &[F9]);
    assert_eq!(news(&mut discord, &talk), [""; 0]);
}

#[test]
fn the_key_is_found_in_every_layout_and_on_the_keypad() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nlayouts = [\"us\", \"de\"]");
    let mut discord = app(&desk);
    let manager = discord.bind::<Manager>();
    let (undo, _) = wants(&mut discord, &manager, SYM_Z, Modifiers::Ctrl);
    let (one, _) = wants(&mut discord, &manager, SYM_KP_1, Modifiers::Ctrl);
    // The z of an American keyboard, and that of a German one.
    for code in [44, 21] {
        press(&desk, &[CTRL, code]);
        assert_eq!(news(&mut discord, &undo), ["Triggered", "Released"]);
    }
    press(&desk, &[CTRL, KP_1]);
    assert_eq!(news(&mut discord, &one), ["Triggered", "Released"]);
}

/// Two apps can have the same one, and both hear of it.
#[test]
fn nothing_fires_in_the_lock_and_under_a_dialog_and_what_was_held_ends_there() {
    let desk = Desk::start(&["640x480"]);
    let (mut discord, mut other) = (app(&desk), app(&desk));
    let (manager, second) = (discord.bind::<Manager>(), other.bind::<Manager>());
    let (talk, _) = wants(&mut discord, &manager, SYM_F9, NONE);
    let (too, _) = wants(&mut other, &second, SYM_F9, NONE);
    for role in [Role::Lock, Role::Dialog] {
        let mut desktop =
            if role == Role::Lock { App::new(desk.connect_as(Client::Lock).connection.clone()) } else { shell(&desk) };
        let part = desktop.part(role, "it", (role == Role::Lock).then_some(0), (640, 480));
        key(&desk, F9, true);
        assert_eq!(news(&mut discord, &talk), ["Triggered"]);
        assert_eq!(news(&mut other, &too), ["Triggered"]);
        desktop.fill(&part, (640, 480), GREEN);
        if role == Role::Dialog {
            part.role.open();
            part.surface.commit();
        }
        desktop.sync();
        key(&desk, F9, false);
        assert_eq!(news(&mut discord, &talk), ["Released"], "{role:?}");
        news(&mut other, &too);
        press(&desk, &[F9]);
        desk.control(&Command::Button { code: SIDE, pressed: true });
        desk.control(&Command::Button { code: SIDE, pressed: false });
        assert_eq!(news(&mut discord, &talk), [""; 0], "{role:?}");
        part.role.destroy();
        part.surface.destroy();
        desktop.sync();
    }
}

#[test]
fn a_wrong_request_ends_the_client() {
    let desk = Desk::start(&["640x480"]);
    let error = |ask: &dyn Fn(&App, &Manager, &Hotkey)| {
        let mut app = app(&desk);
        let manager = app.bind::<Manager>();
        let hotkey = manager.create_hotkey(&app.handle, ());
        ask(&app, &manager, &hotkey);
        app.error()
    };
    let (manager, hotkey) = ("xx_hotkey_manager_v1".to_owned(), "xx_hotkey_v1".to_owned());
    assert_eq!(error(&|_, _, hotkey| hotkey.commit()), (hotkey.clone(), 1));
    assert_eq!(error(&|_, _, hotkey| hotkey.set_key_trigger(0, NONE)), (hotkey.clone(), 0));
    let unknown = Modifiers::from_bits_retain(16);
    assert_eq!(error(&|_, _, hotkey| hotkey.set_key_trigger(SYM_F9, unknown)), (hotkey, 0));
    assert_eq!(error(&|_, of, _| of.set_app_id(String::new())), (manager.clone(), 0));
    let twice = |_: &App, of: &Manager, _: &Hotkey| (0..2).for_each(|_| of.set_app_id("a".into()));
    assert_eq!(error(&twice), (manager, 0));
}
