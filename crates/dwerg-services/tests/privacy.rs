//! What says that the user is seen, heard or found, against a PipeWire and a GeoClue of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod listening;
mod players;

use std::{cell::RefCell, path::Path, time::Duration};

use async_io::{Timer, block_on};
use dwerg_services::{
    audio::{Audio, Command, Sound, socket},
    privacy::follow_location,
};
use futures_lite::future::or;
use listening::{MICROPHONE, film, play, record, serve};
use players::Bus;
use rustix::process::Signal;
use zbus::{connection::Builder, interface};

/// Waits until something is so, for as long as `follows` goes on.
async fn until(what: &str, so: impl Fn() -> bool) {
    for _ in 0..1000 {
        if so() {
            return;
        }
        Timer::after(Duration::from_millis(20)).await;
    }
    panic!("{what}");
}

fn sound(folder: &Path, then: impl AsyncFnOnce(&RefCell<Sound>)) {
    let (sound, audio) = (RefCell::new(Sound::default()), Audio::default());
    let socket = socket(|name| (name == "XDG_RUNTIME_DIR").then(|| folder.into())).unwrap();
    let follow = async {
        let Err(error) = audio.follow(&socket, |event| sound.borrow_mut().hear(event)).await;
        panic!("{error}");
    };
    block_on(or(follow, then(&sound)));
}

/// The only test of this process that sets variables, before it has another thread.
fn set(name: &str, value: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe { std::env::set_var(name, value) };
}

#[test]
fn a_microphone_and_a_camera_are_in_use_from_the_first_app_to_the_last() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    set("XDG_RUNTIME_DIR", folder);
    let _server = serve(folder);
    sound(folder, async |sound| {
        let used = || (sound.borrow().cameras().is_some(), sound.borrow().microphones().is_some());
        let meter = record(folder, "meter", MICROPHONE, "stream.monitor = true");
        let speakers = record(folder, "screen-recorder", "speakers:monitor_FL", "");
        let one = record(folder, "one", MICROPHONE, "stream.capture.sink = true");
        until("one records", || used() == (false, true)).await;
        let two = record(folder, "two", MICROPHONE, "");
        drop(one);
        Timer::after(Duration::from_millis(500)).await;
        assert_eq!(used(), (false, true), "the other one still does");
        drop(two);
        until("nothing records", || used() == (false, false)).await;
        drop((meter, speakers));
        let films = film(folder);
        until("an app has the camera", || used() == (true, false)).await;
        drop(films);
        until("it has let go of it", || used() == (false, false)).await;
    });
}

/// It asks each new stream for its volume, and PipeWire answers with an error when the stream went before it was asked.
#[test]
fn a_stream_that_goes_while_it_is_asked_something_takes_nothing_else_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    set("XDG_RUNTIME_DIR", folder);
    let server = serve(folder);
    let (sound, audio) = (RefCell::new(Sound::default()), Audio::default());
    let socket = socket(|name| (name == "XDG_RUNTIME_DIR").then(|| folder.into())).unwrap();
    let follow = async {
        let Err(error) = audio.follow(&socket, |event| sound.borrow_mut().hear(event)).await;
        panic!("{error}");
    };
    let test = async {
        let _call = record(folder, "call", MICROPHONE, "");
        let song = play(folder, "song", &["200"]);
        let stream = || sound.borrow().streams().find(|(_, is_heard)| *is_heard).map(|(node, _)| node.id);
        let records = || sound.borrow().microphones().is_some();
        until("both are there", || stream().is_some() && records()).await;
        let node = stream().unwrap();
        server.signal(Signal::STOP);
        drop(song);
        audio.send(Command::SetMuted { node, muted: true });
        Timer::after(Duration::from_millis(100)).await;
        server.signal(Signal::CONT);
        until("the song went", || stream().is_none()).await;
        // Without the connection it knows of nothing for a second.
        for _ in 0..25 {
            assert!(records(), "the call goes on");
            Timer::after(Duration::from_millis(20)).await;
        }
    };
    block_on(or(follow, test));
}

struct Manager(bool);

#[interface(name = "org.freedesktop.GeoClue2.Manager")]
impl Manager {
    #[zbus(property)]
    fn in_use(&self) -> bool {
        self.0
    }
}

#[test]
fn the_location_is_in_use_while_geoclue_says_so_and_is_there() {
    let bus = Bus::start();
    set("DBUS_SYSTEM_BUS_ADDRESS", &bus.address);
    let heard = RefCell::new(Vec::new());
    let follow = async { follow_location(|used| heard.borrow_mut().push(used)).await.unwrap() };
    let test = async {
        let path = "/org/freedesktop/GeoClue2/Manager";
        let start = async |used| {
            let builder = Builder::address(&*bus.address).unwrap().serve_at(path, Manager(used)).unwrap();
            builder.name("org.freedesktop.GeoClue2").unwrap().build().await.unwrap()
        };
        until("it follows", || *heard.borrow() == [false]).await;
        let geoclue = start(false).await;
        let manager = geoclue.object_server().interface::<_, Manager>(path).await.unwrap();
        for used in [true, false, true] {
            manager.get_mut().await.0 = used;
            manager.get().await.in_use_changed(manager.signal_emitter()).await.unwrap();
            until("it hears of it", || heard.borrow().last() == Some(&used)).await;
        }
        drop(manager);
        geoclue.close().await.unwrap();
        until("GeoClue went", || heard.borrow().last() == Some(&false)).await;
        let _geoclue = start(true).await;
        until("it came back in use", || heard.borrow().last() == Some(&true)).await;
        assert_eq!(*heard.borrow(), [false, true, false, true, false, true]);
    };
    block_on(or(follow, test));
}
