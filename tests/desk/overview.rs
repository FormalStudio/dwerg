//! `just desk overview`, with which M1 ends.

mod closing;
mod growth;
mod hands;
mod motion;
pub mod restart;
mod shows;
pub mod wallpaper;

use dwerg_comp::control::{Command, Swipe};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;

use crate::windows::{client::App, ms, shell};

/// From `linux/input-event-codes.h`.
const SUPER: u32 = 125;
const TWO: u32 = 3;
const LEFT: u32 = 0x110;

const RED: u32 = 0xffe0_1b24;
const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

/// Super alone.
fn tap(desk: &Desk) {
    key(desk, SUPER, true);
    key(desk, SUPER, false);
}

fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

fn view(desk: &Desk, view: u32) {
    desk.control(&Command::Overview { view });
}

fn rest(desk: &Desk) {
    desk.advance(ms(1500));
}

fn fingers(desk: &Desk) {
    desk.swipe(Swipe::Begin { fingers: 3 });
}

fn lift(desk: &Desk) {
    desk.swipe(Swipe::End { cancelled: false });
}

/// The shell and what it follows the overview with.
fn follower(desk: &Desk) -> (App, DwergDesktopV1) {
    let mut shell = shell(desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    shell.forget();
    (shell, model)
}

/// What it was told of the overview.
fn told(shell: &mut App, model: &DwergDesktopV1) -> Vec<String> {
    shell.sync();
    shell.told(model).into_iter().filter(|event| event.contains("verview")).map(ToString::to_string).collect()
}
