//! A lock for the tests, as the compositor starts it: `dwerg-lock <directory>`. The file `mode` there says what it does this
//! time. It adds its process number to `starts` and how long no try may begin to `waits`, and to `keys` each key that is
//! pressed, once it has answered all that came before.
//!
//! | Mode | |
//! | --- | --- |
//! | `works` | shows green on every output and unlocks on Enter |
//! | `early` | ends before it connects |
//! | `connected` | ends when it is connected |
//! | `silent` | connects and shows nothing |
//! | `half` | as `works`, but on the first output only |
//! | `wrong` | as `works`, and every other key is a wrong password |
//! | `stays` | as `works`, but goes on drawing and unlocking and does not end by itself |
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{fs::File, io::Write, path::PathBuf, time::Duration};

use dwerg_test::{Role, ScriptedClient};
use wayland_client::{Connection, WEnum, protocol::wl_keyboard};

const GREEN: u32 = 0xff2e_c27e;
/// From `linux/input-event-codes.h`.
const ENTER: u32 = 28;

fn main() {
    let dir = PathBuf::from(std::env::args_os().nth(1).unwrap());
    let mode = std::fs::read_to_string(dir.join("mode")).unwrap();
    let mut starts = File::options().append(true).create(true).open(dir.join("starts")).unwrap();
    writeln!(starts, "{}", std::process::id()).unwrap();
    let mut waits = File::options().append(true).create(true).open(dir.join("waits")).unwrap();
    writeln!(waits, "{}", std::env::var("DWERG_LOCK_WAIT").unwrap()).unwrap();
    if mode == "early" {
        std::process::exit(1);
    }
    let mut client = ScriptedClient::new(Connection::connect_to_env().unwrap());
    match mode.as_str() {
        "connected" => std::process::exit(1),
        "silent" => loop {
            std::thread::park();
        },
        _ => {}
    }
    let lock = client.shell.as_ref().unwrap().get_lock(&client.handle, ());
    let mut screens = Vec::new();
    let outputs = if mode == "half" { 1 } else { client.outputs.len() };
    for output in 0..outputs {
        let screen = client.surface(Role::Lock, "", Some(output), (0, 0));
        client.fill(&screen, GREEN);
        screens.push(screen);
    }
    let pressed = |event: wl_keyboard::Event| match event {
        wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => Some(key),
        _ => None,
    };
    client.sync();
    let mut keys = File::options().append(true).create(true).open(dir.join("keys")).unwrap();
    loop {
        let new: Vec<_> = client.heard.keyboard.drain(..).filter_map(pressed).collect();
        if new.contains(&ENTER) {
            // Without this it was a finger, and what is typed next is nobody's.
            lock.trying(1000, 0);
            break;
        }
        if new.is_empty() {
            client.wait();
        } else {
            if mode == "wrong" {
                new.iter().for_each(|_| lock.wrong());
            }
            client.sync();
            new.iter().for_each(|key| writeln!(keys, "{key}").unwrap());
        }
    }
    loop {
        lock.unlock();
        client.sync();
        if mode != "stays" {
            return;
        }
        screens.iter().for_each(|screen| client.fill(screen, GREEN));
        // Long enough that a test can find everything at rest on a busy machine.
        std::thread::sleep(Duration::from_millis(50));
    }
}
