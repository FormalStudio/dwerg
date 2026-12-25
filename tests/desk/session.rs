//! The compositor as a unit of systemd. What takes a login screen is in `dev/vm/session`.

use std::{
    os::unix::net::UnixDatagram,
    process::{Command, Stdio},
    time::Duration,
};

use dwerg_test::program;

#[test]
fn it_says_once_that_the_desktop_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notify");
    let systemd = UnixDatagram::bind(&path).unwrap();
    let mut child = Command::new(program("dwerg"))
        .args([
            "--backend",
            "headless",
            "--output",
            "640x480",
            "--output",
            "320x240",
            "--socket",
            "wayland-test",
            "--shell",
        ])
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("NOTIFY_SOCKET", &path)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let said = |patience| {
        systemd.set_read_timeout(Some(Duration::from_secs(patience))).unwrap();
        let mut word = [0; 64];
        systemd.recv(&mut word).ok().map(|length| String::from_utf8_lossy(&word[..length]).into_owned())
    };
    let words = [said(60), said(1)];
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(words, [Some("READY=1".into()), None]);
}
