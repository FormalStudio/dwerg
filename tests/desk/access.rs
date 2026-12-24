//! Who sees which global.

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use dwerg_comp::control;
use dwerg_test::{Client, Desk, Role, program};
use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;

const PRIVILEGED: &str = "dwerg_test_privileged_v1";
const ROLES: &str = "dwerg_shell_v1";
const WINDOWS: &str = "zwlr_foreign_toplevel_manager_v1";
const OVERLAYS: &str = "zwlr_layer_shell_v1";
const SANDBOX: &str = "wp_security_context_manager_v1";

#[test]
fn a_global_is_announced_only_to_who_may_use_it() {
    let desk = Desk::start(&["640x480"]);
    let sees = |client: Option<Client>| {
        let client = client.map_or_else(|| desk.connect(), |client| desk.connect_as(client));
        [ROLES, PRIVILEGED, SANDBOX, WINDOWS].map(|interface| client.sees(interface))
    };
    assert_eq!(sees(Some(Client::Shell)), [true, true, true, true]);
    assert_eq!(sees(Some(Client::Lock)), [true, false, false, false]);
    assert_eq!(sees(None), [false, false, true, true]);
    assert_eq!(sees(Some(Client::Sandboxed)), [false, false, false, false]);
    assert!(!desk.connect_as(Client::Sandboxed).sees(OVERLAYS));
    let toml = "[access]\noverlays = [\"org.example.Sandboxed\"]".into();
    desk.control(&control::Command::Settings { toml });
    assert!(desk.connect_as(Client::Sandboxed).sees(OVERLAYS), "one question gives it both");
    assert_eq!(sees(Some(Client::Sandboxed)), [false, false, false, true]);
}

#[test]
fn a_wrong_request_ends_that_client_only() {
    let mut desk = Desk::start(&["640x480"]);
    let mut good = desk.connect_as(Client::Shell);
    let mut bad = desk.connect_as(Client::Shell);
    let panel = bad.surface(Role::Panel, "", Some(0), (0, 32));
    panel.role.set_size(-1, 32);
    assert_eq!(bad.error(), ("dwerg_surface_v1".into(), 1));

    let mut lock = desk.connect_as(Client::Lock);
    let surface = lock.compositor.create_surface(&lock.handle, ());
    let shell = lock.shell.as_ref().unwrap();
    shell.get_surface(&surface, Role::Panel, String::new(), Some(&lock.outputs[0]), &lock.handle, ());
    assert_eq!(lock.error(), ("dwerg_shell_v1".into(), 1));

    good.surface(Role::Panel, "", Some(0), (0, 32));
    assert!(desk.is_alive());
}

/// A copy of the program that says what it is offered, in a folder of its own in this one.
fn copy_in(folder: &Path) -> (TempDir, PathBuf) {
    let dir = tempfile::Builder::new().prefix("dwerg-test-").tempdir_in(folder).unwrap();
    std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o755)).unwrap();
    let path = dir.path().join("dwerg-sees");
    std::fs::copy(program("dwerg-sees"), &path).unwrap();
    (dir, path)
}

/// Where only root can write. The build container is root's.
const ROOTS: &str = "/usr/lib";

fn home() -> PathBuf {
    std::env::home_dir().unwrap()
}

fn allow(desk: &Desk, programs: &[&Path]) {
    desk.control(&control::Command::Settings { toml: format!("[access]\nprograms = {programs:?}") });
}

fn started(desk: &Desk, program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("XDG_RUNTIME_DIR", desk.dir()).env("WAYLAND_DISPLAY", desk.socket().file_name().unwrap());
    command
}

fn is_privileged(output: &[u8]) -> bool {
    let globals = str::from_utf8(output).unwrap();
    assert!(globals.contains("wl_compositor"), "it did not get as far as that: {globals:?}");
    globals.contains(PRIVILEGED)
}

/// Whether a program that is started by its path sees the privileged global.
fn sees(desk: &Desk, path: &Path) -> bool {
    is_privileged(&started(desk, path.to_str().unwrap()).output().unwrap().stdout)
}

#[test]
fn a_program_is_allowed_by_the_path_of_its_file_and_by_nothing_else() {
    let desk = Desk::start(&["640x480"]);
    let (_a, allowed) = copy_in(Path::new(ROOTS));
    let (_b, copy) = copy_in(&home());
    let (_c, shared) = copy_in(Path::new("/tmp"));
    assert!(!sees(&desk, &allowed), "nobody allowed it yet");
    allow(&desk, &[&allowed]);
    assert_eq!([&allowed, &copy, &shared].map(|path| sees(&desk, path)), [true, false, false]);
    allow(&desk, &[&copy, &shared]);
    let now = [&allowed, &copy, &shared].map(|path| sees(&desk, path));
    assert_eq!(now, [false, true, false], "outside the home a folder has to be root's");

    // One the settings name by a link is the file behind it.
    let link = allowed.with_file_name("link");
    std::os::unix::fs::symlink(&allowed, &link).unwrap();
    allow(&desk, &[&link]);
    assert_eq!([&allowed, &link, &copy].map(|path| sees(&desk, path)), [true, true, false]);

    // Others may write to it now.
    std::fs::set_permissions(&allowed, PermissionsExt::from_mode(0o775)).unwrap();
    assert!(!sees(&desk, &allowed));
}

/// Has a program connect and hand its connection to another one. The compositor looks at it before the first has ended,
/// or only afterwards.
fn sees_with_the_connection_of(desk: &Desk, first: &Path, then: &Path, looked: bool) -> bool {
    let compositor = Pid::from_raw(desk.pid() as i32).unwrap();
    if !looked {
        kill_process(compositor, Signal::STOP).unwrap();
    }
    let mut command = started(desk, first.to_str().unwrap());
    let mut child = command.arg(then).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut said = BufReader::new(child.stdout.take().unwrap());
    said.read_line(&mut String::new()).unwrap();
    if looked {
        // Each answer is a turn of the event loop, and the connection was there before the first.
        (0..3).for_each(|_| drop(desk.report()));
    }
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    child.wait().unwrap();
    if !looked {
        kill_process(compositor, Signal::CONT).unwrap();
    }
    let mut globals = Vec::new();
    said.read_to_end(&mut globals).unwrap();
    is_privileged(&globals)
}

#[test]
fn a_connection_belongs_to_the_program_that_made_it() {
    let desk = Desk::start(&["640x480"]);
    let (_a, allowed) = copy_in(Path::new(ROOTS));
    let (_b, plain) = copy_in(&home());
    allow(&desk, &[&allowed]);
    assert!(!sees_with_the_connection_of(&desk, &plain, &allowed, true), "it was handed one of another program");
    assert!(!sees_with_the_connection_of(&desk, &plain, &allowed, false));
    // Its number can be anybody's by now.
    assert!(!sees_with_the_connection_of(&desk, &allowed, &plain, false), "who made it is gone");
    // The one thing the filter cannot prevent: an allowed program that gives away what it has.
    assert!(sees_with_the_connection_of(&desk, &allowed, &plain, true));
}

/// A program in a mount namespace of its own can be under any path there, and in a user namespace of its own it can have
/// `/proc` say that it is any file.
#[test]
fn a_namespace_does_not_make_a_program_another_one() {
    let desk = Desk::start(&["640x480"]);
    let (_a, allowed) = copy_in(Path::new(ROOTS));
    let (_b, plain) = copy_in(&home());
    allow(&desk, &[&allowed]);
    let run = |flags: &str, script: &str| {
        let mut command = started(&desk, "unshare");
        command.args([flags, "sh", "-c", script]).args([&plain, &allowed]).output().unwrap()
    };
    if !run("-m", "true").status.success() || !run("-rm", "true").status.success() {
        return eprintln!("not tested: this container may not make a namespace");
    }
    let inside = |flags| run(flags, r#"mount --bind "$0" "$1" && exec "$1""#).stdout;
    assert!(!is_privileged(&inside("-m")), "another file under the allowed path");
    assert!(!is_privileged(&inside("-rm")));
    assert!(!is_privileged(&run("-rm", r#"exec "$1""#).stdout), "the allowed file, where the link proves nothing");
    assert!(is_privileged(&run("-m", r#"exec "$1""#).stdout), "the allowed file, seen from another mount namespace");
}

#[test]
fn programs_that_do_not_answer_who_they_are_keep_nobody_waiting() {
    let desk = Desk::start(&["640x480"]);
    // The second time there are as many as are asked at once, together with the first.
    for silent in [1, 15] {
        desk.control(&control::Command::Silent { programs: silent });
        let connect = |_| UnixStream::connect(desk.socket()).unwrap();
        let mut strangers: Vec<_> = (0..silent).map(connect).collect();
        for stranger in &mut strangers {
            // `wl_display.sync`, which only a client gets an answer to.
            stranger.write_all(&[1u32, 12 << 16, 2].map(u32::to_ne_bytes).concat()).unwrap();
            stranger.set_nonblocking(true).unwrap();
        }
        let now = desk.report().now;
        // The clock stands still, so this one did not wait, and neither did who let it in.
        crate::windows::app(&desk).sync();
        assert_eq!(desk.report().now, now);
        let mut answered =
            || strangers.iter_mut().filter_map(|one| one.read(&mut [0; 64]).ok()).filter(|n| *n > 0).count();
        assert_eq!(answered(), 0, "nobody knows yet what they are");
        desk.advance(Duration::from_millis(50));
        assert_eq!(answered(), silent, "they are let in without an answer");
    }
}
