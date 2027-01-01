//! Which buffers apps are told to share, with GPUs that are only spoken of.

use std::{fs::File, os::fd::AsFd};

use dwerg_comp::control::{Command, Gpu};
use dwerg_test::Desk;
use rustix::fs::MemfdFlags;
use wayland_client::Proxy;
use wayland_protocols::wp::{
    content_type::v1::client::{wp_content_type_manager_v1::WpContentTypeManagerV1, wp_content_type_v1::Type},
    linux_dmabuf::zv1::client::{
        zwp_linux_buffer_params_v1::Flags, zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
        zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    },
};

use crate::windows::{
    BLUE, LEFT, app,
    client::{App, Offer},
    ms, window_at,
};

/// The numbers of two GPUs.
const APPS: u64 = 226 << 8 | 128;
const STRONG: u64 = 226 << 8 | 129;
const LINEAR: u64 = 0;
/// From `linux/input-event-codes.h`.
const SUPER: u32 = 125;
/// Two layouts of Intel's, and one of NVIDIA's.
const X: u64 = 1 << 56 | 1;
const Y: u64 = 1 << 56 | 2;
const BLOCKS: u64 = 3 << 56 | 0x60_6010;
/// `ARGB8888`, and `ABGR16161616F` for brighter colours.
const PLAIN: u32 = u32::from_le_bytes(*b"AR24");
const BRIGHT: u32 = u32::from_le_bytes(*b"AB4H");

fn apps() -> Gpu {
    let all = vec![X, Y, LINEAR];
    Gpu { node: APPS, integrated: true, codes: vec![PLAIN], modifiers: all.clone(), drawn: all }
}

fn strong() -> Gpu {
    let all = vec![BLOCKS, LINEAR];
    Gpu { node: STRONG, integrated: false, codes: vec![PLAIN], modifiers: all.clone(), drawn: all }
}

/// All that an object was told.
fn told(app: &App, feedback: &ZwpLinuxDmabufFeedbackV1) -> Vec<Offer> {
    let id = feedback.id();
    app.heard.offers.iter().filter(|(of, _)| *of == id).map(|(_, offer)| offer.clone()).collect()
}

fn plain(node: u64, modifiers: &[u64]) -> Offer {
    Offer { main: node, tranches: vec![(node, false, modifiers.to_vec())], codes: [PLAIN].into() }
}

/// Mesa binds the newest version, and does without all of this when it is not told the main device in it.
#[test]
fn a_fullscreen_window_is_told_what_its_display_takes() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![apps(), strong()], plane: Some(vec![X, BLOCKS]) });
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let all = buffers.get_default_feedback(&app.handle, ());
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    app.sync();
    let anywhere = plain(APPS, &[X, Y, LINEAR]);
    assert_eq!(told(&app, &all), std::slice::from_ref(&anywhere));
    assert_eq!(told(&app, &own), std::slice::from_ref(&anywhere));
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 480), BLUE);
    window.surface.commit();
    app.sync();
    let tranches = vec![(APPS, true, vec![X]), (APPS, false, vec![X, Y, LINEAR])];
    let full = Offer { tranches, ..anywhere.clone() };
    assert_eq!(told(&app, &own), [anywhere.clone(), full.clone()], "once, whatever else changes");
    window.toplevel.set_title("Something else".into());
    window.surface.commit();
    app.sync();
    desk.frame();
    app.sync();
    assert_eq!(told(&app, &own).len(), 2);
    window.toplevel.unset_fullscreen();
    app.sync();
    assert_eq!(told(&app, &own), [anywhere.clone(), full, anywhere]);
    assert_eq!(told(&app, &all).len(), 1);
}

#[test]
fn a_game_is_offered_the_strong_gpu_and_an_app_the_one_that_saves_power() {
    let desk = Desk::start(&["640x480"]);
    // The display hangs on the strong one.
    desk.control(&Command::Gpus { gpus: vec![strong(), apps()], plane: Some(vec![BLOCKS]) });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let all = buffers.get_default_feedback(&app.handle, ());
    let mut windows = Vec::new();
    for name in ["app", "steam_app_620"] {
        let window = window_at(&desk, &mut app, name, (0., 0.), (100, 100), BLUE);
        windows.push(buffers.get_surface_feedback(&window.surface, &app.handle, ()));
    }
    app.sync();
    assert_eq!(told(&app, &all), [plain(APPS, &[X, Y, LINEAR])]);
    assert_eq!(told(&app, &windows[0]), [plain(APPS, &[LINEAR])], "the only layout that both read");
    assert_eq!(told(&app, &windows[1]), [plain(STRONG, &[BLOCKS, LINEAR])]);
}

#[test]
fn a_window_that_becomes_a_game_is_told_so() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![strong(), apps()], plane: Some(vec![BLOCKS]) });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    let content = app.bind::<WpContentTypeManagerV1>().get_surface_content_type(&window.surface, &app.handle, ());
    content.set_content_type(Type::Game);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 480), BLUE);
    window.surface.commit();
    app.sync();
    let tranches = vec![(STRONG, true, vec![BLOCKS]), (STRONG, false, vec![BLOCKS, LINEAR])];
    let full = Offer { tranches, ..plain(STRONG, &[]) };
    assert_eq!(told(&app, &own).last(), Some(&full));
}

/// Has the only window begin there, as somebody who carries it.
fn carry(desk: &Desk, app: &mut App, x: f64) {
    let [left, top, ..] = desk.report().places[0].1;
    let at = |x: f64| _ = desk.control(&Command::Pointer { x: x + 20., y: top + 20. });
    desk.control(&Command::Key { code: SUPER, pressed: true });
    at(left);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    at(x);
    desk.control(&Command::Button { code: LEFT, pressed: false });
    desk.control(&Command::Key { code: SUPER, pressed: false });
    desk.advance(ms(1000));
    assert_eq!(desk.report().places[0].1[0], x);
    app.sync();
}

/// NVIDIA's driver lists linear buffers and draws into none.
#[test]
fn a_game_that_is_carried_to_the_other_gpu_keeps_a_layout_that_its_own_draws_into() {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    let nvidia = || Gpu { drawn: vec![BLOCKS], ..strong() };
    desk.control(&Command::Gpus { gpus: vec![apps(), nvidia()], plane: None });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "steam_app_620", (100., 300.), (300, 200), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    app.sync();
    let tranches = vec![(STRONG, false, vec![BLOCKS]), (STRONG, false, vec![LINEAR])];
    let there = Offer { tranches, ..plain(STRONG, &[]) };
    let here = plain(STRONG, &[BLOCKS, LINEAR]);
    assert_eq!(told(&app, &own), std::slice::from_ref(&there));
    carry(&desk, &mut app, 1500.);
    assert_eq!(told(&app, &own), [there.clone(), here.clone()]);
    carry(&desk, &mut app, 100.);
    assert_eq!(told(&app, &own), [there.clone(), here.clone(), there.clone()]);
    // The same card with another driver, which draws into all that it reads.
    desk.control(&Command::Gpus { gpus: vec![apps(), strong()], plane: None });
    app.sync();
    assert_eq!(told(&app, &own).last(), Some(&plain(STRONG, &[LINEAR])));
    // And with its own card alone.
    desk.control(&Command::Gpus { gpus: vec![nvidia()], plane: None });
    app.sync();
    assert_eq!(told(&app, &own).last(), Some(&here));
}

#[test]
fn a_gpu_that_goes_and_comes_back_is_offered_in_between_to_nobody() {
    let desk = Desk::start(&["640x480"]);
    let gpus = |gpus| _ = desk.control(&Command::Gpus { gpus, plane: None });
    gpus(vec![apps(), strong()]);
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    let all = buffers.get_default_feedback(&app.handle, ());
    app.sync();
    assert_eq!(told(&app, &own), [plain(APPS, &[X, Y, LINEAR])]);
    gpus(vec![]);
    app.sync();
    let before = [plain(APPS, &[X, Y, LINEAR])];
    assert!(
        [&own, &all].iter().all(|feedback| told(&app, feedback) == before),
        "there is no way to say that it is gone"
    );
    let content = app.bind::<WpContentTypeManagerV1>().get_surface_content_type(&window.surface, &app.handle, ());
    content.set_content_type(Type::Game);
    window.surface.commit();
    app.sync();
    let asks = |app: &App| {
        let fresh = app.surface();
        let of = |surface| buffers.get_surface_feedback(surface, &app.handle, ());
        [buffers.get_default_feedback(&app.handle, ()), of(&window.surface), of(&fresh)]
    };
    let asked = asks(&app);
    app.sync();
    for (feedback, what) in asked.iter().zip(["of any window", "of one that was told before", "of a new one"]) {
        assert_eq!(told(&app, feedback), before, "who asks {what}");
    }
    let late = self::app(&desk);
    let offers = late.heard.globals.iter().filter(|(_, name, _)| name == "zwp_linux_dmabuf_v1");
    assert!(offers.into_iter().all(|(.., version)| *version < 4), "a new app is not told of any device");

    gpus(vec![Gpu { modifiers: vec![X, LINEAR], ..apps() }, strong()]);
    app.sync();
    assert_eq!(told(&app, &own).last(), Some(&plain(STRONG, &[LINEAR])));
    assert_eq!(told(&app, &all).last(), Some(&plain(APPS, &[X, LINEAR])));
    assert_eq!(told(&app, &asked[1]).last(), Some(&plain(STRONG, &[LINEAR])));
    let back = asks(&app);
    app.sync();
    assert_eq!(told(&app, &back[0]), [plain(APPS, &[X, LINEAR])]);
    assert!(is_taken(&mut app, &buffers, PLAIN), "what it has bound stays");
    let mut late = self::app(&desk);
    let found = late.bind::<ZwpLinuxDmabufV1>().get_default_feedback(&late.handle, ());
    late.sync();
    assert_eq!(told(&late, &found), [plain(APPS, &[X, LINEAR])], "a new app is told of it again");
}

#[test]
fn an_app_that_asks_hears_of_the_gpu_that_is_left() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![apps(), strong()], plane: None });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let ask = || {
        let of_window = buffers.get_surface_feedback(&window.surface, &app.handle, ());
        [buffers.get_default_feedback(&app.handle, ()), of_window]
    };
    let before = ask();
    desk.control(&Command::Gpus { gpus: vec![strong()], plane: None });
    let after = ask();
    app.sync();
    for feedback in before.iter().chain(&after) {
        assert_eq!(told(&app, feedback).last(), Some(&plain(STRONG, &[BLOCKS, LINEAR])));
    }
    assert!(after.iter().all(|feedback| told(&app, feedback).len() == 1));
}

/// Hands in a buffer, and says whether the app is still there afterwards.
fn is_taken(app: &mut App, buffers: &ZwpLinuxDmabufV1, code: u32) -> bool {
    let params = buffers.create_params(&app.handle, ());
    let file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
    file.set_len(64 * 64 * 8).unwrap();
    params.add(file.as_fd(), 0, 0, 64 * 8, 0, 0);
    params.create_immed(64, 64, code, Flags::empty(), &app.handle, ());
    !app.is_dead()
}

/// It draws with what it was told last, so that has to be something its global takes.
#[test]
fn an_app_that_turns_out_to_be_a_game_can_use_what_only_the_strong_gpu_reads() {
    let desk = Desk::start(&["640x480"]);
    let strong = Gpu { codes: vec![PLAIN, BRIGHT], ..strong() };
    desk.control(&Command::Gpus { gpus: vec![strong, apps()], plane: None });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    let all = buffers.get_default_feedback(&app.handle, ());
    app.sync();
    assert_eq!(told(&app, &own), [plain(APPS, &[LINEAR])]);
    let content = app.bind::<WpContentTypeManagerV1>().get_surface_content_type(&window.surface, &app.handle, ());
    content.set_content_type(Type::Game);
    window.surface.commit();
    app.sync();
    let game = Offer { codes: [PLAIN, BRIGHT].into(), ..plain(STRONG, &[BLOCKS, LINEAR]) };
    assert_eq!(told(&app, &own).last(), Some(&game));
    assert_eq!(told(&app, &all), [plain(APPS, &[X, Y, LINEAR])], "its other windows are still an app's");
    assert!(is_taken(&mut app, &buffers, BRIGHT));
}

#[test]
fn a_gpu_that_comes_later_brings_no_kind_of_pixels_that_an_app_would_be_ended_for() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![apps()], plane: None });
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "steam_app_620", (0., 0.), (100, 100), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    let strong = Gpu { codes: vec![PLAIN, BRIGHT], ..strong() };
    // The display hangs on it, so a game is told of all that it reads.
    desk.control(&Command::Gpus { gpus: vec![strong, apps()], plane: None });
    app.sync();
    assert_eq!(told(&app, &own).last(), Some(&plain(STRONG, &[BLOCKS, LINEAR])));
    assert!(is_taken(&mut app, &buffers, PLAIN));
}

#[test]
fn an_app_that_comes_while_a_gpu_is_gone_can_use_what_only_that_one_reads_once_it_is_back() {
    let desk = Desk::start(&["640x480"]);
    let strong = || Gpu { codes: vec![PLAIN, BRIGHT], ..strong() };
    for gpus in [vec![strong(), apps()], vec![], vec![apps()]] {
        desk.control(&Command::Gpus { gpus, plane: None });
    }
    let mut app = app(&desk);
    let buffers: ZwpLinuxDmabufV1 = app.bind();
    let window = window_at(&desk, &mut app, "steam_app_620", (0., 0.), (100, 100), BLUE);
    let own = buffers.get_surface_feedback(&window.surface, &app.handle, ());
    app.sync();
    assert_eq!(told(&app, &own), [plain(APPS, &[X, Y, LINEAR])]);
    desk.control(&Command::Gpus { gpus: vec![strong(), apps()], plane: None });
    app.sync();
    let game = Offer { codes: [PLAIN, BRIGHT].into(), ..plain(STRONG, &[BLOCKS, LINEAR]) };
    assert_eq!(told(&app, &own).last(), Some(&game));
    assert!(is_taken(&mut app, &buffers, BRIGHT));
}

/// As Mesa makes them for an Intel GPU: 64 rows of 512 bytes are two rows of four tiles, and of the last only the first tile is
/// there. No GPU here reads them, which `create` tells the app and does not end it for.
#[test]
fn a_buffer_in_tiles_can_end_in_its_last_row_and_no_sooner() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Gpus { gpus: vec![apps()], plane: None });
    let is_right = |modifier: u64, bytes: u64| {
        let mut app = app(&desk);
        let buffers: ZwpLinuxDmabufV1 = app.bind();
        let params = buffers.create_params(&app.handle, ());
        let file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
        file.set_len(bytes).unwrap();
        params.add(file.as_fd(), 0, 0, 512, (modifier >> 32) as u32, modifier as u32);
        params.create(1, 64, PLAIN, Flags::empty());
        !app.is_dead()
    };
    assert!(is_right(Y, 5 * 4096));
    assert!(!is_right(Y, 5 * 4096 - 1), "Dwerg would read beyond its end");
    assert!(!is_right(LINEAR, 5 * 4096), "one without tiles has all its rows");
}
