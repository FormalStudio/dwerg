//! What is copied in one app and pasted in another, and who hears of it.

use std::{
    fs::File,
    io::{Read, Write, pipe},
    os::fd::{AsFd, OwnedFd},
    thread,
};

use dwerg_comp::control::{Command, PROGRAM};
use dwerg_test::{Client, Desk};
use wayland_client::{
    Proxy,
    protocol::{
        wl_data_device::WlDataDevice, wl_data_device_manager::WlDataDeviceManager, wl_data_source::WlDataSource,
    },
};
use wayland_protocols::{
    ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1,
    wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
};

use crate::windows::{
    BLUE, GREEN, app, click,
    client::{App, Made},
    shell, window_at,
};

pub const TEXT: &str = "text/plain;charset=utf-8";

/// An app with a data device, and a window at a place.
pub fn with_clipboard(desk: &Desk, name: &str, x: f64) -> (App, WlDataDeviceManager, WlDataDevice) {
    let mut app = app(desk);
    let manager: WlDataDeviceManager = app.bind();
    let device = manager.get_data_device(&app.seat, &app.handle, ());
    window_at(desk, &mut app, name, (x, 100.), (100, 100), if name == "first" { BLUE } else { GREEN });
    app.sync();
    (app, manager, device)
}

pub fn source(app: &mut App, manager: &WlDataDeviceManager, types: &[&str], content: &[u8]) -> WlDataSource {
    let source = manager.create_data_source(&app.handle, ());
    types.iter().for_each(|of| source.offer(of.to_string()));
    app.heard.copied.push((source.id(), content.to_vec()));
    source
}

/// What comes out of a pipe that is handed in, with the owner of the content at work.
pub fn paste(reader: &mut App, owner: &mut App, receive: impl FnOnce(&OwnedFd)) -> Vec<u8> {
    let (mut out, into) = pipe().unwrap();
    let into = OwnedFd::from(into);
    receive(&into);
    drop(into);
    reader.sync();
    owner.sync();
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    content
}

/// What an app is told of the clipboard: the types it can have, or that there is nothing.
pub fn offered(app: &App, device: &WlDataDevice) -> Option<Vec<String>> {
    let selection = app.last(device, "Selection")?;
    let Some(Made::Offer(offer)) = app.made(device).pop().filter(|_| !selection.contains("None")) else { return None };
    let types = app.told(&offer).into_iter();
    Some(types.filter_map(|event| Some(event.split_once('"')?.1.split_once('"')?.0.to_owned())).collect())
}

#[test]
fn what_is_copied_in_one_app_is_pasted_in_the_next_one_with_the_keyboard() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut first, &manager, &[TEXT, "text/html"], b"one");
    device.set_selection(Some(&copied), 0);
    first.sync();
    let (mut second, theirs, other) = with_clipboard(&desk, "second", 300.);
    assert_eq!(offered(&second, &other), Some(vec![TEXT.into(), "text/html".into()]));
    let Some(Made::Offer(offer)) = second.made(&other).pop() else { panic!() };
    let pasted = paste(&mut second, &mut first, |pipe| offer.receive(TEXT.into(), pipe.as_fd()));
    assert_eq!(pasted, b"one");
    // One that was not offered.
    assert_eq!(paste(&mut second, &mut first, |pipe| offer.receive("image/png".into(), pipe.as_fd())), b"");

    // Who has not got the keyboard cannot put anything on it.
    let sneaky = source(&mut first, &manager, &["text/sneaky"], b"");
    device.set_selection(Some(&sneaky), 0);
    first.sync();
    second.sync();
    assert_eq!(offered(&second, &other), Some(vec![TEXT.into(), "text/html".into()]));

    let newer = source(&mut second, &theirs, &["text/newer"], b"two");
    other.set_selection(Some(&newer), 0);
    second.sync();
    first.sync();
    assert_eq!(first.last(&copied, "Cancelled"), Some("Cancelled"), "it can forget what it kept for others");
    click(&desk, 50., 150.);
    first.sync();
    assert_eq!(offered(&first, &device), Some(vec!["text/newer".into()]));

    drop(second);
    desk.settle();
    first.sync();
    assert_eq!(offered(&first, &device), None, "its owner has gone");
}

/// An app answers Ctrl+C when it gets to it, and by then another window can have the keyboard.
#[test]
fn what_a_key_asked_for_is_copied_when_the_keyboard_has_gone_on() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    let marks: ZwpPrimarySelectionDeviceManagerV1 = first.bind();
    let marking = marks.get_device(&first.seat, &first.handle, ());
    for pressed in [true, false] {
        desk.control(&Command::Key { code: 46, pressed });
    }
    first.sync();
    let key = first.serial(&first.keyboard);

    let (mut second, _, other) = with_clipboard(&desk, "second", 300.);
    click(&desk, 350., 150.);
    let marked = second.bind::<ZwpPrimarySelectionDeviceManagerV1>().get_device(&second.seat, &second.handle, ());
    second.sync();
    assert_eq!((offered(&second, &other), second.made(&marked).len()), (None, 0));
    for name in ["text/late", "text/later"] {
        let copied = source(&mut first, &manager, &[name], b"");
        device.set_selection(Some(&copied), key);
        let mark = marks.create_source(&first.handle, ());
        mark.offer(name.into());
        marking.set_selection(Some(&mark), key);
        first.sync();
        second.sync();
        assert_eq!(offered(&second, &other), Some(vec!["text/late".into()]), "one key copies once");
        assert_eq!(second.made(&marked).len(), 1);
    }
}

/// Whoever stands before a locked screen has a field to type into, and what was copied before must not come out of it.
#[test]
fn the_lock_neither_sees_the_clipboard_nor_changes_it() {
    let desk = Desk::start(&["640x480"]);
    let globals = ["wl_data_device_manager", "zwp_primary_selection_device_manager_v1", "ext_data_control_manager_v1"];
    let lock = desk.connect_as(Client::Lock);
    assert!(!globals.into_iter().any(|global| lock.sees(global)));
    let app = desk.connect();
    assert_eq!(globals.map(|global| app.sees(global)), [true, true, false]);
}

/// What was copied is of the session too.
#[test]
fn nobody_reads_the_clipboard_of_a_locked_session() {
    let desk = Desk::start(&["640x480"]);
    let toml = format!("[privacy]\nallowed-programs = [{PROGRAM:?}]\nallowed-at-lock = [{PROGRAM:?}]");
    desk.control(&Command::Settings { toml });
    let (mut app, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut app, &manager, &[TEXT], b"secret");
    device.set_selection(Some(&copied), 0);
    app.sync();
    let mut follower = App::new(desk.connect_as(Client::Program).connection.clone());
    let control: ExtDataControlManagerV1 = follower.bind();
    let all = control.get_data_device(&follower.seat, &follower.handle, ());
    follower.sync();
    let Some(Made::Control(offer)) = follower.made(&all).pop() else { panic!() };
    let mut read = || paste(&mut follower, &mut app, |pipe| offer.receive(TEXT.into(), pipe.as_fd()));
    assert_eq!(read(), b"secret");
    desk.control(&Command::Lock(true));
    assert_eq!(read(), b"");
    desk.control(&Command::Lock(false));
    assert_eq!(read(), b"secret");
}

#[test]
fn what_is_marked_in_one_app_is_pasted_in_the_next_one() {
    let desk = Desk::start(&["640x480"]);
    let mut first = app(&desk);
    window_at(&desk, &mut first, "first", (0., 100.), (100, 100), BLUE);
    let manager: ZwpPrimarySelectionDeviceManagerV1 = first.bind();
    let device = manager.get_device(&first.seat, &first.handle, ());
    let marked = manager.create_source(&first.handle, ());
    marked.offer(TEXT.into());
    first.heard.copied.push((marked.id(), b"marked".to_vec()));
    device.set_selection(Some(&marked), 0);
    first.sync();

    let mut second = app(&desk);
    let device = second.bind::<ZwpPrimarySelectionDeviceManagerV1>().get_device(&second.seat, &second.handle, ());
    window_at(&desk, &mut second, "second", (300., 100.), (100, 100), GREEN);
    second.sync();
    assert!(second.last(&device, "Selection").is_some_and(|selection| !selection.contains("None")));
    let Some(Made::Primary(offer)) = second.made(&device).pop() else { panic!() };
    assert_eq!(paste(&mut second, &mut first, |pipe| offer.receive(TEXT.into(), pipe.as_fd())), b"marked");
}

#[test]
fn a_program_that_may_see_it_follows_the_clipboard_and_changes_it_without_the_keyboard() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, manager, device) = with_clipboard(&desk, "first", 0.);
    let mut follower = shell(&desk);
    let control: ExtDataControlManagerV1 = follower.bind();
    let all = control.get_data_device(&follower.seat, &follower.handle, ());
    follower.sync();
    let copied = source(&mut app, &manager, &[TEXT], b"secret");
    device.set_selection(Some(&copied), 0);
    app.sync();
    follower.sync();
    let Some(Made::Control(offer)) = follower.made(&all).pop() else { panic!() };
    assert_eq!(paste(&mut follower, &mut app, |pipe| offer.receive(TEXT.into(), pipe.as_fd())), b"secret");

    let kept = control.create_data_source(&follower.handle, ());
    kept.offer(TEXT.into());
    follower.heard.copied.push((kept.id(), b"kept".to_vec()));
    all.set_selection(Some(&kept));
    follower.sync();
    app.sync();
    assert_eq!(app.last(&copied, "Cancelled"), Some("Cancelled"));
    let Some(Made::Offer(offer)) = app.made(&device).pop() else { panic!() };
    assert_eq!(paste(&mut app, &mut follower, |pipe| offer.receive(TEXT.into(), pipe.as_fd())), b"kept");
}

#[test]
fn data_control_is_offered_to_nobody_who_was_not_allowed_it() {
    let desk = Desk::start(&["640x480"]);
    let sees = |app: &App| ["ext_data_control_manager_v1", "zwlr_data_control_manager_v1"].map(|name| app.sees(name));
    assert_eq!(sees(&app(&desk)), [false, false]);
    assert_eq!(sees(&shell(&desk)), [true, true]);
}

#[test]
fn a_huge_clipboard_costs_the_compositor_nothing() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut first, &manager, &[TEXT], b"");
    device.set_selection(Some(&copied), 0);
    first.sync();
    let (mut second, _, other) = with_clipboard(&desk, "second", 300.);
    let Some(Made::Offer(offer)) = second.made(&other).pop() else { panic!() };
    desk.frame();
    let before = desk.memory();
    let (mut out, into) = pipe().unwrap();
    offer.receive(TEXT.into(), into.as_fd());
    second.sync();
    // The owner's end of the pipe is as good as this one.
    let owner = thread::spawn(move || {
        let mut into = File::from(OwnedFd::from(into));
        (0..64).for_each(|_| into.write_all(&[7; 1 << 20]).unwrap());
    });
    first.sync();
    let (mut read, mut part) = (0, vec![0; 1 << 20]);
    while read < 64 << 20 {
        read += out.read(&mut part).unwrap();
        if read % (8 << 20) == 0 {
            second.sync();
        }
    }
    owner.join().unwrap();
    assert!(desk.memory() - before < 4., "{} MB more", desk.memory() - before);
}

/// Everybody who follows the clipboard is told every type, and is ended when its socket is full.
#[test]
fn a_clipboard_of_endless_types_ends_nobody_else() {
    let mut desk = Desk::start(&["640x480"]);
    let mut follower = shell(&desk);
    let control = follower.bind::<ExtDataControlManagerV1>();
    let all = control.get_data_device(&follower.seat, &follower.handle, ());
    follower.sync();
    let (mut victim, _, other) = with_clipboard(&desk, "second", 300.);
    let (attacker, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = manager.create_data_source(&attacker.handle, ());
    device.set_selection(Some(&copied), 0);
    let fill = |attacker: &App, source: &WlDataSource| {
        for i in 0..20_000 {
            source.offer(format!("application/x-{i:0>200}"));
            attacker.push();
        }
    };
    fill(&attacker, &copied);
    let again = manager.create_data_source(&attacker.handle, ());
    fill(&attacker, &again);
    device.set_selection(Some(&again), 0);
    attacker.push();
    desk.settle();
    click(&desk, 350., 150.);
    desk.settle();
    victim.sync();
    follower.sync();
    assert!(desk.is_alive());
    assert!(!follower.made(&all).is_empty());
    assert!(offered(&victim, &other).is_none_or(|types| types.len() < 1000));
}

/// One that is busy and does not read for a while is not ended for what another one copies.
#[test]
fn an_app_that_copies_without_an_end_is_the_one_that_is_ended() {
    let desk = Desk::start(&["640x480"]);
    let mut follower = shell(&desk);
    let control = follower.bind::<ExtDataControlManagerV1>();
    let all = control.get_data_device(&follower.seat, &follower.handle, ());
    follower.sync();
    let (attacker, manager, device) = with_clipboard(&desk, "first", 0.);
    let ended = (0..2000).any(|_| {
        let source = manager.create_data_source(&attacker.handle, ());
        (0..100).for_each(|i| source.offer(format!("application/x-{i:0>200}")));
        device.set_selection(Some(&source), 0);
        !attacker.push()
    });
    assert!(ended);
    follower.sync();
    assert!(!follower.made(&all).is_empty());
}

/// Two that take turns are no way around it.
#[test]
fn programs_that_copy_in_turns_without_an_end_are_ended_too() {
    let desk = Desk::start(&["640x480"]);
    let [mut follower, one, other] = [shell(&desk), shell(&desk), shell(&desk)];
    let control = follower.bind::<ExtDataControlManagerV1>();
    let all = control.get_data_device(&follower.seat, &follower.handle, ());
    follower.sync();
    let copies = [one, other].map(|app| {
        let manager = app.bind::<ExtDataControlManagerV1>();
        let device = manager.get_data_device(&app.seat, &app.handle, ());
        move || {
            let source = manager.create_data_source(&app.handle, ());
            (0..60).for_each(|i| source.offer(format!("application/x-{i:0>200}")));
            device.set_selection(Some(&source));
            app.push()
        }
    });
    assert!((0..4000).any(|i| !copies[i % 2]()));
    follower.sync();
    assert!(!follower.made(&all).is_empty());
}
