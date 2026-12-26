//! The light of the display against a logind of the test's own, on a bus of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};

use dwerg_services::brightness::Backlight;
use zbus::{connection::Builder, fdo, interface};

struct Daemon(Child);

impl Daemon {
    fn start(address: &str) -> Self {
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", address]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self(child)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

type Asked = Arc<Mutex<Vec<(String, String, u32)>>>;

struct Session(Asked);

#[interface(name = "org.freedesktop.login1.Session")]
impl Session {
    fn set_brightness(&self, subsystem: &str, name: &str, brightness: u32) -> fdo::Result<()> {
        if brightness > 400 {
            return Err(fdo::Error::AccessDenied("this session is not in use".into()));
        }
        self.0.lock().unwrap().push((subsystem.into(), name.into(), brightness));
        Ok(())
    }
}

fn light(all: &Path) -> Backlight {
    let folder = all.join("amdgpu_bl1");
    std::fs::create_dir(&folder).unwrap();
    for (file, text) in [("type", "raw\n"), ("max_brightness", "400\n"), ("brightness", "200\n")] {
        std::fs::write(folder.join(file), text).unwrap();
    }
    Backlight::find(all).unwrap()
}

#[test]
fn logind_sets_the_light_of_the_session_and_can_refuse() {
    let dir = tempfile::tempdir().unwrap();
    let address = format!("unix:path={}", dir.path().join("bus").display());
    // SAFETY: nextest gives each test a process, and this one has no other thread yet.
    unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &address) };
    let _daemon = Daemon::start(&address);
    let light = light(dir.path());
    let asked = Asked::default();
    async_io::block_on(async {
        assert!(light.set(100).await.is_err(), "there is no logind yet");
        let _logind = Builder::address(&*address)
            .unwrap()
            .name("org.freedesktop.login1")
            .unwrap()
            .serve_at("/org/freedesktop/login1/session/auto", Session(asked.clone()))
            .unwrap()
            .build()
            .await
            .unwrap();
        light.set(180).await.unwrap();
        assert!(light.set(401).await.is_err());
    });
    assert_eq!(*asked.lock().unwrap(), [("backlight".into(), "amdgpu_bl1".into(), 180)]);
}
