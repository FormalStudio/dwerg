//! What the bars of Now Playing hear of a PipeWire of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod listening;

use dwerg_services::media::{
    capture::{Capture, Source},
    spectrum::Heights,
};
use listening::{EAR, PORTS, link, node, play, serve, until};

/// Whether a thread listens.
fn is_listening() -> bool {
    let threads = std::fs::read_dir("/proc/self/task").unwrap().flatten();
    // One can end while this looks.
    threads
        .filter_map(|thread| std::fs::read_to_string(thread.path().join("comm")).ok())
        .any(|name| name == "spectrum\n")
}

/// The numbers of the extension's own code.
fn is_near(heard: Option<Heights>, wanted: Heights) -> bool {
    heard.is_some_and(|heard| heard.iter().zip(wanted).all(|(heard, wanted)| (heard - wanted).abs() < 0.03))
}

#[test]
fn a_tone_of_an_app_lights_its_bar_and_nothing_is_left_after() {
    let folder = tempfile::tempdir().unwrap();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe {
        for name in ["PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR"] {
            std::env::remove_var(name);
        }
        std::env::set_var("XDG_RUNTIME_DIR", folder.path());
        std::env::set_var(PORTS.0, PORTS.1);
    }
    let folder = folder.path();
    let server = serve(folder);
    let _apps = [play(folder, "low", &["200"]), play(folder, "high", &["1000"])];
    let serial = |name| -> u64 { node(folder, name).unwrap()["object.serial"].parse().unwrap() };
    for (app, wanted) in [("low", [0.01, 0.757, 0.04, 0., 0., 0.]), ("high", [0., 0., 0., 0.757, 0., 0.])] {
        let capture = Capture::start(&Source::Stream(serial(app))).unwrap();
        until("it listens", || node(folder, EAR).is_some());
        let about = node(folder, EAR).unwrap();
        assert_eq!(about["target.object"].parse(), Ok(serial(app)));
        assert_eq!((&*about["node.dont-fallback"], &*about["node.dont-reconnect"]), ("true", "true"));
        // One of the ordinary class counts as a microphone in use.
        assert_eq!(about["media.class"], "Stream/Input/Audio/Internal");
        assert_eq!(capture.heard(), Some([0.; 6]), "nothing has come yet");
        link(folder, app, &format!("{EAR}:input_MONO"));
        until(&format!("the bars of {app}"), || is_near(capture.heard(), wanted));
        drop(capture);
        until("it does not listen any more", || node(folder, EAR).is_none() && !is_listening());
    }

    let capture = Capture::start(&Source::Everything).unwrap();
    until("it listens to the speakers", || {
        node(folder, EAR).is_some_and(|node| node.get("stream.capture.sink").is_some_and(|is| is == "true"))
    });
    drop(server);
    until("it says that PipeWire is gone", || capture.heard().is_none() && !is_listening());
}
