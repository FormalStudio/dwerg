//! What a screen reader hears of the bars, over a bus that stands in for the session's and for that of AT-SPI.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    thread::sleep,
    time::Duration,
};

use async_io::block_on;
use dwerg_comp::control;
use zbus::{
    Connection,
    connection::Builder,
    interface,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use crate::stage::{Scene, Stage, TAB};

const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const FOCUSED: usize = 12;
const CHECKED: usize = 4;
const SHOWING: usize = 25;
const VISIBLE: usize = 30;
const CHECKABLE: usize = 41;

/// Something that can be read: the name of its program on the bus, and its path.
type Place = (String, OwnedObjectPath);

/// A bus that ends with this.
pub struct Daemon {
    child: Child,
    _folder: tempfile::TempDir,
}

impl Daemon {
    /// With its address.
    pub fn start() -> (Self, String) {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("bus").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        #[allow(
            clippy::disallowed_methods,
            reason = "this process is no compositor that has to protect what it starts"
        )]
        let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        (Self { child, _folder: folder }, address)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

struct Status;

#[interface(name = "org.a11y.Status")]
impl Status {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        true
    }
}

/// Where programs say that they can be read.
struct Registry(Sender<Place>);

#[interface(name = "org.a11y.atspi.Socket")]
impl Registry {
    fn embed(&self, program: Place) -> (Place,) {
        self.0.send(program.clone()).unwrap();
        (program,)
    }
}

struct Reader {
    bus: Connection,
    programs: Receiver<Place>,
    _daemon: Daemon,
}

impl Reader {
    fn start() -> (Self, String) {
        let (daemon, address) = Daemon::start();
        let (tells, programs) = channel();
        let builder = Builder::address(&*address).unwrap();
        let builder = builder.serve_at("/org/a11y/bus", Status).unwrap().serve_at(ROOT, Registry(tells)).unwrap();
        let builder = builder.name("org.a11y.Bus").unwrap().name("org.a11y.atspi.Registry").unwrap();
        let bus = block_on(builder.build()).unwrap();
        (Self { bus, programs, _daemon: daemon }, address)
    }

    /// The names of all that is in something. What goes meanwhile has none.
    fn names(&self, (program, path): &Place) -> Vec<String> {
        let ask = |interface: &str, method: &str| {
            block_on(self.bus.call_method(Some(&**program), path, Some(interface), method, &()))
        };
        let properties = "org.freedesktop.DBus.Properties";
        let name = (ACCESSIBLE, "Name");
        let name = block_on(self.bus.call_method(Some(&**program), path, Some(properties), "Get", &name));
        let name = name.ok().and_then(|reply| reply.body().deserialize::<OwnedValue>().ok());
        let mut names: Vec<_> = name.and_then(|name| String::try_from(name).ok()).into_iter().collect();
        let children = ask(ACCESSIBLE, "GetChildren").ok();
        let children = children.and_then(|reply| reply.body().deserialize::<Vec<Place>>().ok()).unwrap_or_default();
        names.extend(children.iter().flat_map(|child| self.names(child)));
        names
    }
}

#[test]
fn a_screen_reader_hears_only_of_the_bars_that_are_there() {
    let (reader, address) = Reader::start();
    let bus = [format!("DBUS_SESSION_BUS_ADDRESS={address}"), format!("AT_SPI_BUS_ADDRESS={address}")];
    let environment = [&*bus[0], &*bus[1]];
    let stage = Scene { outputs: &["1280x720"; 2], environment: &environment, ..Scene::default() }.open();
    let shell = reader.programs.recv_timeout(Duration::from_secs(30)).unwrap();
    let bars = || reader.names(&shell).iter().filter(|name| *name == "Top Bar").count();
    let come_to = |count: usize| {
        stage.desk.until("the bars that can be heard", |_| bars() == count);
        sleep(Duration::from_millis(300));
        stage.settle();
        assert_eq!(bars(), count);
    };
    come_to(1);
    let settings = "appearance.style = \"dark\"\n";
    for (more, count) in [("bar.displays = \"all\"", 2), ("", 1)] {
        let toml = format!("{settings}{more}");
        std::fs::write(stage.folder().join("settings.toml"), &toml).unwrap();
        stage.desk.control(&control::Command::Settings { toml });
        come_to(count);
    }
}

#[derive(Debug)]
struct Control {
    role: u32,
    name: String,
    description: String,
    action: bool,
    states: Vec<u32>,
}

impl Control {
    fn state(&self, bit: usize) -> bool {
        self.states[bit / 32] & (1 << (bit % 32)) != 0
    }

    fn checked(&self) -> bool {
        assert!(self.state(CHECKABLE), "not checkable: {self:?}");
        self.state(CHECKED)
    }

    fn available(&self) -> bool {
        assert_eq!(self.description, if self.action { "" } else { "Unavailable" }, "{self:?}");
        self.action
    }
}

impl Reader {
    fn controls(&self, (program, path): &Place) -> Vec<Control> {
        let ask = |method: &str| {
            block_on(self.bus.call_method(Some(&**program), path, Some(ACCESSIBLE), method, &())).unwrap()
        };
        let role = ask("GetRole").body().deserialize::<u32>().unwrap();
        let interfaces = ask("GetInterfaces").body().deserialize::<Vec<String>>().unwrap();
        let interactive = interfaces.iter().any(|s| s.ends_with(".Action") || s.ends_with(".Value"));
        let mut found = Vec::new();
        // AT-SPI also has controls without an Action interface, notably password fields.
        let control = interactive || matches!(role, 7 | 8 | 11 | 35 | 40 | 43 | 44 | 51 | 52 | 62 | 79 | 88 | 129);
        if control || matches!(role, 2 | 29) {
            let properties = "org.freedesktop.DBus.Properties";
            let property = |key: &str| {
                let value =
                    block_on(self.bus.call_method(Some(&**program), path, Some(properties), "Get", &(ACCESSIBLE, key)))
                        .unwrap();
                String::try_from(value.body().deserialize::<OwnedValue>().unwrap()).unwrap()
            };
            let name = property("Name");
            let description = property("Description");
            let action = interfaces.iter().any(|s| s.ends_with(".Action"));
            let states = ask("GetState").body().deserialize::<Vec<u32>>().unwrap();
            assert!(!matches!(role, 0 | 67), "no role for {name} at {path}");
            if control {
                assert!(!name.trim().is_empty(), "unnamed control of role {role} at {path}");
            }
            let control = Control { role, name, description, action, states };
            assert!(control.state(SHOWING) && control.state(VISIBLE), "not showing and visible: {control:?}");
            found.push(control);
        }
        let children = ask("GetChildren").body().deserialize::<Vec<Place>>().unwrap();
        found.extend(children.iter().flat_map(|child| self.controls(child)));
        found
    }
}

#[test]
fn controls_in_the_bar_quick_settings_and_dialogs_have_names_roles_and_state() {
    for dialog in ["", "mount", "wifi"] {
        let (reader, address) = Reader::start();
        let bus = [
            format!("DBUS_SESSION_BUS_ADDRESS={address}"),
            format!("AT_SPI_BUS_ADDRESS={address}"),
            format!("STAGE_DIALOG={dialog}"),
        ];
        let mut environment = vec![&*bus[0], &*bus[1]];
        if !dialog.is_empty() {
            environment.push(&*bus[2]);
        }
        let stage =
            Scene { outputs: &["1280x800"], machine: &["speakers=50"], environment: &environment, ..Scene::default() }
                .open();
        let shell = reader.programs.recv_timeout(Duration::from_secs(30)).unwrap();
        let name = if dialog.is_empty() {
            stage.settle();
            let bar = reader.controls(&shell);
            assert!(bar.iter().any(|c| c.role == 43 && c.name.starts_with("Activities,")), "{bar:?}");
            assert!(bar.iter().any(|c| c.role == 43 && c.name == "System"), "{bar:?}");
            stage.desk.control(&control::Command::Toggle { name: "quick-settings".into() });
            "quick-settings"
        } else {
            "ask"
        };
        stage.rest(|r| r.surfaces.iter().any(|s| s.name == name && s.open));
        stage.settle();
        let all = reader.controls(&shell);
        let has = |role| all.iter().any(|c| c.role == role);
        if dialog.is_empty() {
            assert!(has(51) && all.len() > 6, "{all:?}");
        } else {
            assert!(has(40) && all.iter().any(|c| c.name == "Cancel"), "{all:?}");
            if dialog == "mount" {
                assert!(all.iter().any(|c| c.name.contains("Forever")), "{all:?}");
            }
        }
    }
}

fn dialog(case: &str) -> (Stage, Reader, Place) {
    let (reader, address) = Reader::start();
    let environment = [
        format!("DBUS_SESSION_BUS_ADDRESS={address}"),
        format!("AT_SPI_BUS_ADDRESS={address}"),
        format!("STAGE_DIALOG={case}"),
    ];
    let stage = Scene {
        outputs: &["1000x800"],
        environment: &environment.each_ref().map(String::as_str),
        apps: &[("Files", "folder"), ("Notes", "text-editor")],
        ..Scene::default()
    }
    .open();
    let shell = reader.programs.recv_timeout(Duration::from_secs(30)).unwrap();
    stage.rest(|r| r.surfaces.iter().any(|s| s.name == "ask" && s.open));
    stage.settle();
    (stage, reader, shell)
}

fn find<'a>(all: &'a [Control], role: u32, name: &str) -> &'a Control {
    all.iter().find(|c| c.role == role && c.name == name).unwrap_or_else(|| panic!("missing {name} in {all:?}"))
}

#[test]
fn pairing_speaks_each_digit_including_the_leading_zero() {
    for case in ["code", "display"] {
        let (_stage, reader, shell) = dialog(case);
        let all = reader.controls(&shell);
        let code = find(&all, 29, "Pairing code 0 6 3 1 8 2");
        let title = if case == "code" { "Pair with “Lina’s Phone”?" } else { "Pair with “Lina’s Phone”" };
        assert!(find(&all, 2, title).description.contains(&code.name), "{all:?}");
    }
    for (case, field) in [("pin", "PIN"), ("number", "Code")] {
        let (_stage, reader, shell) = dialog(case);
        find(&reader.controls(&shell), 79, field);
    }
}

#[test]
fn a_reader_hears_who_asks_even_when_the_caller_is_unknown() {
    for (case, title, caller) in [
        ("mount", "Unlock “Archive”", "Files"),
        ("confirm", "Allow Access?", "Notes"),
        ("unlock", "Unlock Login Keyring", "Unknown App"),
        ("busy", "Drive Is Busy", "Unknown App"),
    ] {
        let (_stage, reader, shell) = dialog(case);
        let all = reader.controls(&shell);
        let app = find(&all, 29, &format!("Requested by {caller}"));
        assert!(find(&all, 2, title).description.starts_with(&app.name), "{all:?}");
    }
}

#[test]
fn checks_radios_and_buttons_report_their_current_state() {
    for (case, submit) in [("mount", "Unlock"), ("unlock", "Unlock"), ("wifi", "Connect")] {
        let (stage, reader, shell) = dialog(case);
        let before = reader.controls(&shell);
        assert!(!find(&before, 7, "Show Password").checked());
        assert!(!find(&before, 43, submit).available());
        if case == "mount" {
            assert!(find(&before, 44, "Never").checked());
            assert!(!find(&before, 44, "Until Logout").checked());
        }
        for key in [30, 31, 32, 33] {
            stage.press(key);
        }
        if case == "wifi" {
            stage.key(TAB);
            assert!(!find(&reader.controls(&shell), 43, submit).available());
            stage.desk.control(&control::Command::Key { code: 42, pressed: true });
            stage.key(TAB);
            stage.desk.control(&control::Command::Key { code: 42, pressed: false });
            for key in [30, 31, 32, 33, TAB] {
                stage.press(key);
            }
        }
        stage.key(TAB);
        stage.key(57);
        let after = reader.controls(&shell);
        assert!(find(&after, 7, "Show Password").checked());
        assert!(find(&after, 43, submit).available());
        if case == "mount" {
            for key in [TAB, TAB, 57] {
                stage.key(key);
            }
            let changed = reader.controls(&shell);
            assert!(!find(&changed, 44, "Never").checked());
            assert!(find(&changed, 44, "Until Logout").checked());
        }
    }
}

fn choices(windows: &[&str]) -> (Stage, Reader, Place) {
    let (reader, address) = Reader::start();
    let environment = [
        format!("DBUS_SESSION_BUS_ADDRESS={address}"),
        format!("AT_SPI_BUS_ADDRESS={address}"),
        "XDG_DATA_DIRS=/nonexistent".into(),
    ];
    let stage = Scene {
        outputs: &["1280x800"],
        environment: &environment.each_ref().map(String::as_str),
        apps: &[("Files", "folder"), ("Notes", "text-editor")],
        windows,
        ..Scene::default()
    }
    .open();
    let shell = reader.programs.recv_timeout(Duration::from_secs(30)).unwrap();
    (stage, reader, shell)
}

fn focus_events(reader: &Reader) -> zbus::MessageStream {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.a11y.atspi.Event.Object")
        .unwrap()
        .member("StateChanged")
        .unwrap()
        .arg(0, "focused")
        .unwrap()
        .build();
    block_on(zbus::MessageStream::for_match_rule(rule, &reader.bus, None)).unwrap()
}

fn focused(reader: &Reader, shell: &Place, events: &mut zbus::MessageStream, role: u32, name: &str) {
    use futures_lite::{StreamExt, future::poll_once};

    const SELECTED: usize = 23;
    type Change = (String, i32, i32, OwnedValue, std::collections::HashMap<String, OwnedValue>);
    let mut heard = Vec::new();
    while let Some(Some(event)) = block_on(poll_once(events.next())) {
        let event = event.unwrap();
        if event.body().deserialize::<Change>().unwrap().1 == 1 {
            let path = OwnedObjectPath::try_from(event.header().path().unwrap().as_str()).unwrap();
            heard.push(path);
        }
    }
    assert_eq!(heard.len(), 1, "{name}: {heard:?}");
    let controls = reader.controls(&(shell.0.clone(), heard.pop().unwrap()));
    let control = find(&controls, role, name);
    assert!(control.state(FOCUSED), "{control:?}");
    assert_eq!(control.state(SELECTED), role == 43, "{control:?}");
}

#[test]
fn the_reader_follows_the_grid_selection() {
    let (stage, reader, shell) = choices(&["Notes: Shopping", "Files: Pictures"]);
    stage.overview(2);
    let mut events = focus_events(&reader);
    for name in ["Files", "Notes"] {
        stage.key(crate::stage::RIGHT);
        focused(&reader, &shell, &mut events, 43, name);
    }
    stage.key(30);
    focused(&reader, &shell, &mut events, 79, "Type to search");
}

#[test]
fn the_reader_follows_the_search_results() {
    let (stage, reader, shell) = choices(&["Notes: Shopping", "Files: Pictures"]);
    stage.overview(1);
    let mut events = focus_events(&reader);
    stage.key(18); // E, which both names have
    stage.settle();
    while block_on(futures_lite::future::poll_once(futures_lite::StreamExt::next(&mut events))).is_some() {}
    let chosen = |name: &str| reader.controls(&shell).iter().any(|c| c.name == name && c.state(FOCUSED));
    assert!(!chosen("Files") && !chosen("Notes"), "the entry keeps the focus while somebody writes");
    stage.key(crate::stage::DOWN);
    let controls = reader.controls(&shell);
    let found: Vec<_> = controls.iter().filter(|c| c.state(FOCUSED)).collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].role == 43 && ["Files", "Notes"].contains(&found[0].name.as_str()), "{found:?}");
    let name = found[0].name.clone();
    focused(&reader, &shell, &mut events, 43, &name);
    stage.key(30);
    focused(&reader, &shell, &mut events, 79, "Type to search");
}

#[test]
fn the_reader_returns_to_search_after_the_grid_closes() {
    let (stage, reader, shell) = choices(&["Notes: Shopping", "Files: Pictures"]);
    stage.overview(2);
    let mut events = focus_events(&reader);
    stage.key(crate::stage::RIGHT);
    focused(&reader, &shell, &mut events, 43, "Files");
    stage.overview(1);
    focused(&reader, &shell, &mut events, 79, "Type to search");
    stage.overview(0);
    assert!(!reader.controls(&shell).iter().any(|control| control.state(FOCUSED)));
}

#[test]
fn the_reader_follows_the_switcher_selection() {
    let (stage, reader, shell) = choices(&["Notes: Shopping", "Files: Pictures"]);
    stage.desk.control(&control::Command::Settings { toml: "switcher.alt-tab = \"windows\"".into() });
    stage.desk.control(&control::Command::Key { code: crate::stage::ALT, pressed: true });
    let mut events = focus_events(&reader);
    for name in ["Shopping", "Pictures"] {
        stage.press(TAB);
        stage.rest(|r| r.surfaces.iter().any(|s| s.name == "switcher" && s.open));
        focused(&reader, &shell, &mut events, 43, name);
    }
    stage.desk.control(&control::Command::Key { code: crate::stage::ALT, pressed: false });
    stage.rest(|r| r.surfaces.iter().all(|s| s.name != "switcher" || !s.open));
    assert!(!reader.controls(&shell).iter().any(|control| control.state(FOCUSED)));
}

#[test]
fn the_reader_follows_the_switcher_into_an_apps_windows() {
    use crate::stage::{ALT, DOWN, RIGHT, UP};

    let (stage, reader, shell) = choices(&["Notes: Shopping", "Notes: Work", "Files: Pictures"]);
    stage.desk.control(&control::Command::Key { code: ALT, pressed: true });
    let mut events = focus_events(&reader);
    for (key, name) in [(TAB, "Notes, 2 windows"), (DOWN, "Work"), (RIGHT, "Shopping"), (UP, "Notes, 2 windows")] {
        stage.press(key);
        stage.rest(|r| r.surfaces.iter().any(|s| s.name == "switcher" && s.open));
        focused(&reader, &shell, &mut events, 43, name);
    }
}
