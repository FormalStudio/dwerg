//! What keys, fingers on the touchpad and the hot corner have the desktop do.

mod ask;
mod behind;
mod corner;
mod devices;
mod gestures;
mod hold;
pub mod hotkeys;
pub mod inhibit;
mod keymaps;
pub mod keys;
mod layouts;
mod overlays;
pub mod pen;
mod scroll;
mod silent;
mod table;
pub mod typed;
#[allow(dead_code, reason = "crates/dwerg-tty/tests/vm uses the rest")]
mod uinput;

use dwerg_comp::control::Command;
use dwerg_test::Desk;

use crate::windows::{LEFT, ms};

/// From `linux/input-event-codes.h`.
const ESCAPE: u32 = 1;
const TAB: u32 = 15;
const Q: u32 = 16;
const A: u32 = 30;
const S: u32 = 31;
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const X: u32 = 45;
const ALT: u32 = 56;
const SPACE: u32 = 57;
const SUPER: u32 = 125;
const RIGHT_SUPER: u32 = 126;

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

/// The keys go down one after another and up again the other way round.
pub fn press(desk: &Desk, codes: &[u32]) {
    codes.iter().for_each(|code| key(desk, *code, true));
    codes.iter().rev().for_each(|code| key(desk, *code, false));
}

/// The same so many times in one go.
fn often(desk: &Desk, times: u32, command: Command) {
    desk.control(&Command::Repeat { times, command: Box::new(command) });
}

/// What was done since this was asked last.
fn done(desk: &Desk) -> Vec<String> {
    let actions = desk.report().actions;
    desk.control(&Command::Reset);
    actions
}

fn settings(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

/// Closes the overview at once.
fn close_overview(desk: &Desk) {
    desk.control(&Command::Overview { view: 0 });
    desk.advance(ms(600));
}
