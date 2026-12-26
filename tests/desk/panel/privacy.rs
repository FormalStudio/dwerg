//! What says that the user is seen, heard or found, with a PipeWire and a GeoClue of the test's own.

use async_io::block_on;
use dwerg_test::{Image, golden};
use zbus::{connection::Builder, interface};

use super::{displays::say, reader::Daemon};
use crate::{
    now_playing::listening::{MICROPHONE, film, record, serve},
    stage::{Scene, Stage},
};

struct Manager;

#[interface(name = "org.freedesktop.GeoClue2.Manager")]
impl Manager {
    #[zbus(property)]
    fn in_use(&self) -> bool {
        true
    }
}

/// Waits for another bar than this one, and for it to hold still.
fn next(stage: &Stage, before: &Image) -> Image {
    stage.desk.until("the bar changes", |_| stage.bar(1, 64) != *before);
    stage.settle();
    stage.bar(1, 64)
}

/// Whether two bars are the same, and else which of their columns are not.
#[track_caller]
fn same(bar: &Image, other: &Image) {
    let differs = |x: &u32| (0..64).any(|y| bar.at(*x, y) != other.at(*x, y));
    assert_eq!((0..bar.width).filter(differs).collect::<Vec<_>>(), [0_u32; 0]);
}

/// A MacBook's light is in the picture of its own display, and it is for its own camera and microphone.
#[test]
fn what_the_machine_has_a_light_for_is_not_in_the_bar_and_another_microphone_is() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    std::fs::create_dir_all(folder.join("card1-eDP-1/capture_indicator")).unwrap();
    let _server = serve(folder);
    let stage = Scene {
        outputs: &["1280x720*2+notch=200x64"],
        settings: "appearance.style = \"dark\"\nbar.center = []",
        environment: &[&format!("XDG_RUNTIME_DIR={}", folder.display())],
        machine: &["sound=goes", &format!("displays={}", folder.display())],
        ..Scene::default()
    }
    .open();
    stage.settle();
    let end = || stage.bar(1, 64).part((960, 0, 320, 64));
    let none = end();
    let _films = film(folder);
    // The microphone of the test says nothing of where it is. The bar changes once, by it alone.
    let records = record(folder, "call", MICROPHONE, "");
    stage.desk.until("the microphone is there", |_| end() != none);
    stage.settle();
    golden!("shell", "bar-own-light", end());
    drop(records);
    stage.desk.until("nothing is said of the camera", |_| end() == none);
}

#[test]
fn the_camera_the_microphone_and_the_location_are_in_the_bar_while_they_are_used() {
    let (_bus, address) = Daemon::start();
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let _server = serve(folder);
    let environment = [format!("DBUS_SYSTEM_BUS_ADDRESS={address}"), format!("XDG_RUNTIME_DIR={}", folder.display())];
    let stage = Scene {
        outputs: &["1280x720*2"],
        // It is in no list, and there all the same.
        settings: "appearance.style = \"dark\"\nbar.right = [\"input\"]",
        environment: &environment.each_ref().map(String::as_str),
        machine: &["sound=goes", "location=goes"],
        ..Scene::default()
    }
    .open();
    stage.settle();
    let none = stage.bar(1, 64);
    let end = |bar: &Image| bar.part((bar.width - 320, 0, 320, 64));
    let records = record(folder, "call", MICROPHONE, "");
    let one = next(&stage, &none);
    let films = film(folder);
    let two = next(&stage, &one);
    let builder = Builder::address(&*address).unwrap().serve_at("/org/freedesktop/GeoClue2/Manager", Manager).unwrap();
    let geoclue = block_on(builder.name("org.freedesktop.GeoClue2").unwrap().build()).unwrap();
    let three = next(&stage, &two);
    golden!("shell", "bar-in-use", Image::row(&[end(&one), end(&two), end(&three)]));
    block_on(geoclue.close()).unwrap();
    same(&next(&stage, &three), &two);
    drop(films);
    same(&next(&stage, &two), &one);
    drop(records);
    same(&next(&stage, &one), &none);
}

/// The sign alone stays, where the bar has it, and the whole bar is what it always is.
#[test]
fn a_hidden_bar_leaves_the_sign_that_somebody_listens() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let _server = serve(folder);
    let settings = "appearance.style = \"dark\"\nbar.hide = \"always\"\nbar.center = []";
    let stage = Scene {
        outputs: &["1280x720*2"],
        settings,
        environment: &[&format!("XDG_RUNTIME_DIR={}", folder.display())],
        machine: &["sound=goes"],
        ..Scene::default()
    }
    .open();
    say(&stage, settings);
    stage.settle();
    let none = stage.bar(1, 64);
    let records = record(folder, "call", MICROPHONE, "");
    let sign = next(&stage, &none);
    let changed = |x: &u32| (0..64).any(|y| sign.at(*x, y) != none.at(*x, y));
    let changed: Vec<_> = (0..none.width).filter(changed).collect();
    let (from, to) = (changed[0], changed[changed.len() - 1]);
    assert!(from > 900 && to - from < 100, "{from} to {to}");

    stage.overview(1);
    stage.settle();
    let bar = stage.bar(1, 64);
    golden!("shell", "bar-hidden-sign", Image::row(&[&sign, &bar].map(|bar| bar.part((bar.width - 320, 0, 320, 64)))));
    stage.overview(0);
    stage.settle();
    same(&stage.bar(1, 64), &sign);
    drop(records);
    same(&next(&stage, &sign), &none);
}
