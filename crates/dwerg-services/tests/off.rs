//! The machine's end against a logind of the test's own, on a bus of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::atomic::Ordering,
};

use dwerg_services::machine::off::Off;

mod logind;

#[test]
fn logind_ends_the_machine_or_says_that_it_may_not() {
    let dir = tempfile::tempdir().unwrap();
    let address = format!("unix:path={}", dir.path().join("bus").display());
    // SAFETY: nextest gives each test a process, and this one has no other thread yet.
    unsafe { std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &address) };
    let mut command = Command::new("dbus-daemon");
    command.args(["--session", "--nofork", "--print-address", "--address", &address]);
    #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
    let mut daemon = command.stdout(Stdio::piped()).spawn().unwrap();
    // It listens once it has said where.
    BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
    let logind = logind::Logind::default();
    async_io::block_on(async {
        assert!(Off::Restart.is_allowed().await.is_err(), "there is no logind yet");
        let _logind = logind.on(&address).await;
        assert!(Off::Restart.is_allowed().await.unwrap() && Off::PowerOff.is_allowed().await.unwrap());
        Off::PowerOff.begin().await.unwrap();
        logind.is_held.store(true, Ordering::Relaxed);
        assert!(!Off::PowerOff.is_allowed().await.unwrap(), "it would have to ask somebody");
        assert!(Off::Restart.begin().await.is_err());
    });
    assert_eq!(logind.heard(), ["power off false", "restart false"]);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}
