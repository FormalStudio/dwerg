//! A PipeWire of a test's own with an app that plays tones, and what a session manager would do for them.
#![allow(dead_code, reason = "no test needs all of it")]

use std::{
    collections::BTreeMap,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Has a stream get its ports by itself, which a session manager does otherwise. For the process that listens too.
pub const PORTS: (&str, &str) = ("PIPEWIRE_PROPS", "{ adapter.auto-port-config = { mode = dsp } }");

/// Where the microphone of the test gives what it hears.
pub const MICROPHONE: &str = "microphone:monitor_MONO";

/// The node of the bars.
pub const EAR: &str = "now-playing-spectrum";

/// A program that ends with the test.
pub struct Running(Child);

impl Running {
    /// Sends it a signal, like `STOP`.
    pub fn signal(&self, name: &str) {
        let mut kill = Command::new("kill");
        #[allow(clippy::disallowed_methods, reason = "a test has nothing to protect what it starts from")]
        let done = kill.args(["-s", name, &self.0.id().to_string()]).status().unwrap();
        assert!(done.success());
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn command(program: impl AsRef<std::ffi::OsStr>, folder: &Path) -> Command {
    let mut command = Command::new(program);
    command.env("XDG_RUNTIME_DIR", folder).env(PORTS.0, PORTS.1).stdin(Stdio::null());
    for name in ["PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
        command.env_remove(name);
    }
    command
}

#[allow(clippy::disallowed_methods, reason = "a test has nothing to protect what it starts from")]
fn run(mut command: Command) -> Running {
    Running(command.spawn().unwrap())
}

/// Starts PipeWire, whose socket is in this folder.
pub fn serve(folder: &Path) -> Running {
    let file = folder.join("devices.conf");
    std::fs::write(&file, include_str!("../devices.conf")).unwrap();
    let mut pipewire = command("pipewire", folder);
    pipewire.env_remove(PORTS.0).arg("-c").arg(file);
    let server = run(pipewire);
    until("PipeWire is there", || folder.join("pipewire-0").exists());
    server
}

fn tone(folder: &Path, name: &str, tones: &[&str]) -> Command {
    let test = std::env::current_exe().unwrap();
    let mut app = command(test.ancestors().nth(2).unwrap().join("examples/tone"), folder);
    app.arg(name).args(tones);
    app
}

/// Has an app play tones to the speakers, each for a tenth of a second.
pub fn play(folder: &Path, name: &str, tones: &[&str]) -> Running {
    let app = run(tone(folder, name, tones));
    link(folder, name, "speakers:playback_FL");
    app
}

/// Has an app take what a camera gives. Its pictures are a tone, as only its role says what it is.
pub fn film(folder: &Path) -> [Running; 2] {
    let mut camera = tone(folder, "camera", &["200"]);
    camera.env(PORTS.0, "{ adapter.auto-port-config = { mode = dsp } media.role = Camera device.api = v4l2 }");
    let camera = run(camera);
    let app = run(tone(folder, "video-call", &[]));
    // Only a device has the clock that both of them run by.
    link(folder, "camera", "speakers:playback_FL");
    link(folder, "camera", "video-call:input_MONO");
    [camera, app]
}

/// Has an app record what comes from there, like `microphone:monitor_MONO`.
pub fn record(folder: &Path, name: &str, from: &str, about: &str) -> Running {
    let mut app = tone(folder, name, &[]);
    app.env(PORTS.0, format!("{{ adapter.auto-port-config = {{ mode = dsp }} {about} }}"));
    let app = run(app);
    link_ports(folder, from, &format!("{name}:input_MONO"));
    app
}

/// Has what an app plays go somewhere.
pub fn link(folder: &Path, from: &str, to: &str) {
    link_ports(folder, &format!("{from}:output_MONO"), to);
}

fn link_ports(folder: &Path, from: &str, to: &str) {
    until(&format!("{from} is linked to {to}"), || {
        let mut link = command("pw-link", folder);
        #[allow(clippy::disallowed_methods, reason = "a test has nothing to protect what it starts from")]
        let done = link.arg(from).arg(to).stderr(Stdio::null()).status().unwrap();
        done.success()
    });
}

/// What PipeWire tells of the node with a name, if there is one.
pub fn node(folder: &Path, name: &str) -> Option<BTreeMap<String, String>> {
    #[allow(clippy::disallowed_methods, reason = "a test has nothing to protect what it starts from")]
    let all = command("pw-dump", folder).arg("Node").output().unwrap();
    let all = String::from_utf8(all.stdout).unwrap().replace('"', "");
    let nodes = all.split("\n  {\n").map(|node| {
        let told = node.lines().filter_map(|line| line.trim().trim_end_matches(',').split_once(": "));
        told.map(|(key, value)| (key.to_owned(), value.to_owned())).collect::<BTreeMap<_, _>>()
    });
    nodes.into_iter().find(|node| node.get("node.name").is_some_and(|own| own == name))
}

#[track_caller]
pub fn until(what: &str, mut so: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !so() {
        assert!(begin.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
