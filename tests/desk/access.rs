//! Who sees which global.

use std::{
    io::{BufRead, BufReader, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::OwnedFd,
        unix::{fs::PermissionsExt, net::UnixStream, process::CommandExt as _},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use dwerg_comp::control;
use dwerg_test::{Client, Desk, Role, program};
use rustix::{
    net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg},
    process::{Pid, Signal, kill_process},
};
use tempfile::TempDir;
use wayland_client::Connection;

use crate::{
    input::inhibit::{ask, follower, has_all, open, wants_all},
    windows::client::App,
    x11::client::x11_app_of,
};

const PRIVILEGED: &str = "dwerg_test_privileged_v1";
const ROLES: &str = "dwerg_shell_v1";
const WINDOWS: &str = "zwlr_foreign_toplevel_manager_v1";
const OVERLAYS: &str = "zwlr_layer_shell_v1";
const KEYBOARD: &str = "zwp_virtual_keyboard_manager_v1";
const METHOD: &str = "zwp_input_method_manager_v2";
const SANDBOX: &str = "wp_security_context_manager_v1";

#[test]
fn a_global_is_announced_only_to_who_may_use_it() {
    let desk = Desk::start(&["640x480"]);
    let sees = |client: Option<Client>| {
        let client = client.map_or_else(|| desk.connect(), |client| desk.connect_as(client));
        [ROLES, PRIVILEGED, SANDBOX, WINDOWS, KEYBOARD, METHOD].map(|interface| client.sees(interface))
    };
    assert_eq!(sees(Some(Client::Shell)), [true; 6]);
    assert_eq!(sees(Some(Client::Lock)), [true, false, false, false, false, false]);
    assert_eq!(sees(None), [false, false, true, true, false, false]);
    assert_eq!(sees(Some(Client::Sandboxed)), [false; 6]);
    assert!(!desk.connect_as(Client::Sandboxed).sees(OVERLAYS));
    let toml = "apps.\"org.example.Sandboxed\".overlays = true".into();
    let mut runs = desk.connect_as(Client::Sandboxed);
    desk.control(&control::Command::Settings { toml });
    runs.sync();
    assert!(runs.sees(OVERLAYS) && runs.sees(WINDOWS), "the one that runs hears of it");
    assert!(desk.connect_as(Client::Sandboxed).sees(OVERLAYS), "one question gives it both");
    assert_eq!(sees(Some(Client::Sandboxed)), [false, false, false, true, false, false]);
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
    desk.control(&control::Command::Settings { toml: format!("[privacy]\nallowed-programs = {programs:?}") });
}

fn started(desk: &Desk, program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("XDG_RUNTIME_DIR", desk.dir()).env("WAYLAND_DISPLAY", desk.socket().file_name().unwrap());
    command
}

fn is_privileged(output: &[u8]) -> bool {
    let globals = str::from_utf8(output).unwrap();
    assert!(globals.contains("wl_compositor"), "it did not get as far as that: {globals:?}");
    let all = [PRIVILEGED, KEYBOARD, METHOD].map(|interface| globals.contains(interface));
    assert!(all == [all[0]; 3], "{globals:?}");
    all[0]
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
    // An update puts another file behind it.
    let (_d, updated) = copy_in(Path::new(ROOTS));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&updated, &link).unwrap();
    assert_eq!([&updated, &link, &allowed].map(|path| sees(&desk, path)), [true, true, false]);
    allow(&desk, &[&allowed]);

    // Others may write to it now.
    std::fs::set_permissions(&allowed, PermissionsExt::from_mode(0o775)).unwrap();
    assert!(!sees(&desk, &allowed));
}

/// A link lends its right to whatever it leads to, so nobody but root may be able to change it or a folder on its way.
#[test]
fn a_program_is_allowed_by_a_link_only_when_that_is_roots_all_the_way() {
    use std::os::unix::fs::{lchown, symlink};
    let desk = Desk::start(&["640x480"]);
    let (dir, program) = copy_in(Path::new(ROOTS));
    let (_other, another) = copy_in(Path::new(ROOTS));
    let (own, owned) = copy_in(&home());
    // Whoever runs this is root, and so is what they make.
    lchown(own.path(), Some(1000), None).unwrap();
    let shared = tempfile::tempdir_in("/tmp").unwrap();
    let is_lent = |link: &Path, to: &Path| {
        allow(&desk, &[link]);
        sees(&desk, to)
    };
    let link = |from: &Path, to: &Path| {
        _ = std::fs::remove_file(from);
        symlink(to, from).unwrap();
    };
    let roots = dir.path().join("link");
    link(&roots, &program);
    assert!(is_lent(&roots, &program));

    // By a folder that is a link, one after another and from where the link is.
    let folder = dir.path().join("current");
    link(&folder, Path::new("../current-2"));
    let second = dir.path().with_file_name("current-2");
    link(&second, dir.path());
    let through = is_lent(&folder.join("link"), &program);
    std::fs::remove_file(&second).unwrap();
    assert!(through);
    assert!(!is_lent(&folder.join("link"), &program), "it leads nowhere now");

    // The user can have it lead to any program, and so can any program of the user's.
    for place in [own.path(), shared.path()] {
        let theirs = place.join("theirs");
        for to in [&program, &another] {
            link(&theirs, to);
            assert!(!is_lent(&theirs, to), "{theirs:?}");
        }
        link(&roots, &theirs);
        assert!(!is_lent(&roots, &another), "root's own link leads through it");
    }
    link(&roots, &owned);
    assert!(!is_lent(&roots, &owned), "the user can write to that file");
    assert!(is_lent(&owned, &owned), "which is allowed by its own name alone");

    link(&roots, &program);
    lchown(&roots, Some(1000), None).unwrap();
    assert!(!is_lent(&roots, &program), "it is somebody else's");
    link(&roots, &program);
    assert!(is_lent(&roots, &program));
    std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o775)).unwrap();
    assert!(!sees(&desk, &program), "others can put another link there now");
    std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o755)).unwrap();
    link(&roots, &roots);
    assert!(!is_lent(&roots, &program), "round and round");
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

/// A connection that this program made, for a client of the test's.
fn lent_by(desk: &Desk, path: &Path, variables: &[(&str, &str)]) -> (Child, UnixStream, App) {
    let (ours, its) = UnixStream::pair().unwrap();
    let mut command = started(desk, path.to_str().unwrap());
    let child = command.arg("--lend").envs(variables.iter().copied()).stdin(OwnedFd::from(its)).spawn().unwrap();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut lent = RecvAncillaryBuffer::new(&mut space);
    let mut byte = [0];
    recvmsg(&ours, &mut [IoSliceMut::new(&mut byte)], &mut lent, RecvFlags::CMSG_CLOEXEC).unwrap();
    let files = lent.drain().find_map(|message| match message {
        RecvAncillaryMessage::ScmRights(files) => Some(files),
        _ => None,
    });
    let connection = Connection::from_socket(files.unwrap().next().unwrap().into()).unwrap();
    (child, ours, App::new(connection))
}

/// Settings has all keys while it records a shortcut.
#[test]
fn the_settings_app_gets_all_keys_without_a_question() {
    let installed = Path::new("/usr/bin/dwerg-settings");
    assert!(!installed.exists(), "it would be written over");
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let (_dir, other) = copy_in(Path::new(ROOTS));
    std::fs::copy(&other, installed).unwrap();
    for (path, asked) in [(installed, vec![]), (&*other, ask(1, "org.dwerg.Settings"))] {
        let (mut child, lender, mut app) = lent_by(&desk, path, &[]);
        let window = open(&desk, &mut app, "org.dwerg.Settings");
        let inhibitor = wants_all(&mut app, &window);
        assert_eq!(shell.asked(), asked, "{path:?}");
        assert_eq!(has_all(&mut app, &inhibitor), asked.is_empty(), "{path:?}");
        drop((app, lender));
        child.wait().unwrap();
        desk.until("its window is gone", |report| report.windows.is_empty());
    }
    std::fs::remove_file(installed).unwrap();
}

#[test]
fn a_game_is_known_by_its_file_and_not_by_what_it_was_started_with() {
    let desk = Desk::start(&["640x480"]);
    let (dir, plain) = copy_in(&home());
    let wine = dir.path().join("wine64-preloader");
    let library = dir.path().join("steamapps/common/Celeste");
    std::fs::create_dir_all(&library).unwrap();
    let steams = library.join("Celeste");
    for path in [&wine, &steams] {
        std::fs::copy(&plain, path).unwrap();
    }
    let inherited = [("WINEPREFIX", "/home/user/.wine"), ("SteamAppId", "620")];
    for (path, variables, game) in [(&plain, &inherited[..], false), (&wine, &[], true), (&steams, &[], true)] {
        let (mut child, lender, mut app) = lent_by(&desk, path, variables);
        app.window((100, 100), 0xffff_ffff);
        let report = desk.report();
        assert_eq!((report.windows.len(), report.games.len()), (1, usize::from(game)), "{path:?}");
        drop((app, lender));
        child.wait().unwrap();
        desk.until("its window is gone", |report| report.windows.is_empty());
    }
}

/// To the compositor all X11 windows are Xwayland's.
#[test]
fn an_x11_game_is_known_by_its_process_also_under_an_emulator() {
    let desk = Desk::start(&["640x480"]);
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("steamapps");
    std::fs::create_dir(&library).unwrap();
    let game = library.join("game");
    for (path, started_as, is_game) in [
        (dir.path().join("plain"), &game, false),
        (game.clone(), &game, true),
        (dir.path().join("FEX"), &game, true),
        (dir.path().join("FEX"), &dir.path().join("plain"), false),
    ] {
        std::fs::copy("/bin/sleep", &path).unwrap();
        let (app, mut process) = x11_app_of(&desk, Command::new(&path).arg0(started_as).arg("600"));
        let window = app.window("window", (0, 0, 100, 100), 0xffffff);
        app.show(window);
        desk.until("it is there", |report| report.windows.len() == 1);
        let report = desk.report();
        assert_eq!(report.games.len(), usize::from(is_game), "{path:?} as {started_as:?}");
        process.kill().unwrap();
        process.wait().unwrap();
        drop(app);
        desk.until("its window is gone", |report| report.windows.is_empty());
    }
}

#[test]
fn programs_that_come_and_go_leave_nothing_open() {
    let desk = Desk::start(&["640x480"]);
    let open = || std::fs::read_dir(format!("/proc/{}/fd", desk.pid())).unwrap().count();
    drop(crate::windows::app(&desk));
    desk.report();
    let before = open();
    (0..200).for_each(|_| drop(crate::windows::app(&desk)));
    desk.until("as many are open as before", |_| open() <= before);
}
