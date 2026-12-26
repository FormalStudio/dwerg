//! A PipeWire of a test's own with an app that plays tones, and what a session manager would do for them.

use std::{
    collections::BTreeMap,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Has a stream get its ports by itself, which a session manager does otherwise. For the process that listens too.
pub const PORTS: (&str, &str) = ("PIPEWIRE_PROPS", "{ adapter.auto-port-config = { mode = dsp } }");

/// The node of the bars.
pub const EAR: &str = "now-playing-spectrum";

/// A program that ends with the test.
pub struct Running(Child);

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

/// Has an app play tones to the speakers, each for a tenth of a second.
pub fn play(folder: &Path, name: &str, tones: &[&str]) -> Running {
    let test = std::env::current_exe().unwrap();
    let tone = test.ancestors().nth(2).unwrap().join("examples/tone");
    let mut app = command(tone, folder);
    app.arg(name).args(tones);
    let app = run(app);
    link(folder, name, "speakers:playback_FL");
    app
}

/// Has what an app plays go somewhere.
pub fn link(folder: &Path, from: &str, to: &str) {
    until(&format!("{from} is linked to {to}"), || {
        let mut link = command("pw-link", folder);
        #[allow(clippy::disallowed_methods, reason = "a test has nothing to protect what it starts from")]
        let done = link.arg(format!("{from}:output_MONO")).arg(to).stderr(Stdio::null()).status().unwrap();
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
