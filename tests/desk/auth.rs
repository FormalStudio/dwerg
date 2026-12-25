//! The dialog that polkit asks for a password with, in the real shell. polkitd, logind and polkit's helper are stand-ins.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_test::{Desk, Image, Report, golden};
use zbus::{
    Connection,
    connection::Builder,
    fdo::DBusProxy,
    interface,
    message::Header,
    names::BusName,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use crate::stage::{DOWN, ENTER, ESCAPE, Scene, Stage, TAB};

const LONG: Duration = Duration::from_secs(30);
const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
/// The keys of `asdf`, which is the password.
const RIGHT: [u32; 4] = [30, 31, 32, 33];

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// Who has registered, with which path and for which session.
type Registered = (String, String, String);

/// A polkitd, which has at most one agent for a session and forgets it when that leaves the bus.
struct Authority {
    tells: Sender<Registered>,
    agent: Option<String>,
}

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    async fn register_authentication_agent(
        &mut self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
        subject: (String, HashMap<String, OwnedValue>),
        _language: &str,
        path: &str,
    ) -> zbus::fdo::Result<()> {
        if let Some(agent) = &self.agent {
            let agent = BusName::try_from(&**agent).unwrap();
            if DBusProxy::new(bus).await?.name_has_owner(agent).await? {
                return Err(zbus::fdo::Error::Failed("an agent already exists for the given subject".into()));
            }
        }
        let session = <&str>::try_from(&subject.1["session-id"]).unwrap().to_owned();
        let agent = header.sender().unwrap().to_string();
        self.agent = Some(agent.clone());
        self.tells.send((agent, path.into(), session)).unwrap();
        Ok(())
    }
}

/// One that has just started and has no name yet.
fn polkitd(address: &str, tells: Sender<Registered>, agent: Option<String>) -> Connection {
    let builder = Builder::address(address).unwrap();
    block_on(builder.serve_at(AUTHORITY, Authority { tells, agent }).unwrap().build()).unwrap()
}

struct Logind;

#[interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn get_user(&self, _user: u32) -> OwnedObjectPath {
        ObjectPath::try_from("/org/freedesktop/login1/user/self").unwrap().into()
    }
}

struct User;

#[interface(name = "org.freedesktop.login1.User")]
impl User {
    #[zbus(property)]
    fn display(&self) -> (String, OwnedObjectPath) {
        ("c7".into(), ObjectPath::try_from("/org/freedesktop/login1/session/c7").unwrap().into())
    }
}

/// Asks once for a password on each connection, and hands on who should have it, the cookie and what was answered.
fn helper(path: &Path, heard: Sender<[String; 3]>) {
    let listener = UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        for wire in listener.incoming() {
            let (wire, heard) = (wire.unwrap(), heard.clone());
            std::thread::spawn(move || attempt(wire, &heard));
        }
    });
}

fn attempt(mut wire: UnixStream, heard: &Sender<[String; 3]>) {
    let mut lines = BufReader::new(wire.try_clone().unwrap()).lines();
    let mut line = || lines.next()?.ok();
    let (Some(user), Some(cookie)) = (line(), line()) else { return };
    wire.write_all(b"PAM_PROMPT_ECHO_OFF Password: \n").unwrap();
    // The dialog was closed when there is none.
    let Some(answer) = line() else { return };
    let said = if answer == "asdf" { "SUCCESS\n" } else { "FAILURE\n" };
    heard.send([user, cookie, answer]).unwrap();
    wire.write_all(said.as_bytes()).ok();
}

/// What there is of polkit when the shell starts.
#[derive(Clone, Copy, PartialEq)]
enum Polkit {
    /// The bus starts it for the first one that calls it.
    Starts,
    /// Nothing, and it comes later.
    Comes,
    /// It has another agent for the session, which goes later.
    HasOther,
}

struct Asked {
    stage: Stage,
    polkit: Connection,
    _logind: Connection,
    address: String,
    /// The agent's name on the bus and its path.
    agent: (String, String),
    registers: Sender<Registered>,
    registered: Receiver<Registered>,
    heard: Receiver<[String; 3]>,
    _daemon: Daemon,
    folder: tempfile::TempDir,
}

type Answer = Receiver<zbus::Result<()>>;

impl Asked {
    fn start(style: &str, output: &str) -> Self {
        Self::start_with(Polkit::Starts, style, output)
    }

    fn start_with(there: Polkit, style: &str, output: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("bus").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        let (services, called) = (folder.path().join("dbus-1/services"), folder.path().join("called"));
        std::fs::create_dir_all(&services).unwrap();
        let service = format!("[D-BUS Service]\nName={POLKIT}\nExec=/usr/bin/touch {}\n", called.display());
        if there == Polkit::Starts {
            std::fs::write(services.join("polkit.service"), service).unwrap();
        }
        command.env("XDG_DATA_HOME", folder.path());
        #[allow(
            clippy::disallowed_methods,
            reason = "this process is no compositor that has to protect what it starts"
        )]
        let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        let (registers, registered) = channel();
        let other = block_on(Builder::address(&*address).unwrap().build()).unwrap();
        let has = (there == Polkit::HasOther).then(|| other.unique_name().unwrap().to_string());
        let polkit = polkitd(&address, registers.clone(), has);
        let starts = polkit.clone();
        let calls = called.clone();
        let named = std::thread::spawn(move || {
            let begin = Instant::now();
            while !calls.exists() && begin.elapsed() < LONG {
                std::thread::sleep(Duration::from_millis(5));
            }
            block_on(starts.request_name(POLKIT)).unwrap();
        });
        let builder = Builder::address(&*address).unwrap();
        let builder = builder.serve_at("/org/freedesktop/login1", Logind).unwrap();
        let builder = builder.serve_at("/org/freedesktop/login1/user/self", User).unwrap();
        let logind = block_on(builder.name("org.freedesktop.login1").unwrap().build()).unwrap();
        if there == Polkit::HasOther {
            std::fs::write(&called, "").unwrap();
            named.join().unwrap();
        }
        let (hears, heard) = channel();
        let socket = folder.path().join("helper");
        helper(&socket, hears);

        let environment = [format!("STAGE_SYSTEM_BUS={address}"), format!("STAGE_POLKIT_HELPER={}", socket.display())];
        let environment: Vec<_> = environment.iter().map(|variable| &**variable).collect();
        let settings = format!("appearance.style = {style:?}");
        let scene = Scene { outputs: &[output], settings: &settings, environment: &environment, ..Scene::default() };
        let stage = scene.open();
        if there != Polkit::Starts {
            std::thread::sleep(Duration::from_millis(1500));
            assert!(registered.try_recv().is_err());
            std::fs::write(&called, "").unwrap();
        }
        drop(other);
        let agent = Default::default();
        let mut asked = Self {
            stage,
            polkit,
            _logind: logind,
            address,
            agent,
            registers,
            registered,
            heard,
            _daemon: Daemon(child),
            folder,
        };
        asked.registers();
        asked
    }

    /// Waits until the shell has registered.
    fn registers(&mut self) {
        let (name, path, session) = self.registered.recv_timeout(LONG).unwrap();
        assert_eq!(session, "c7");
        self.agent = (name, path);
    }

    fn ask(&self, cookie: &str) -> Answer {
        self.ask_to(cookie, "/usr/bin/pacman -Syu")
    }

    /// polkit asks for root's password, and hears in its own time how that ended.
    fn ask_to(&self, cookie: &str, command: &str) -> Answer {
        let (tells, told) = channel();
        let text = format!("Authentication is needed to run `{command}' as the super user");
        let (bus, (name, path), cookie) = (self.polkit.clone(), self.agent.clone(), cookie.to_owned());
        std::thread::spawn(move || {
            let user = |id: u32| ("unix-user", HashMap::from([("uid", Value::from(id))]));
            let details = HashMap::<&str, &str>::new();
            let what = ("org.freedesktop.policykit.exec", &*text, "", details, &*cookie, vec![user(0)]);
            let asks = bus.call_method(Some(&*name), &*path, Some(AGENT), "BeginAuthentication", &what);
            tells.send(block_on(asks).map(drop)).ok();
        });
        told
    }

    fn wait(&self, open: bool) {
        self.stage.rest(|report| is_open(report, "authentication") == open);
        self.stage.settle();
        // As long as nothing has to be pressed before the dialog takes anything.
        std::thread::sleep(Duration::from_millis(510));
    }

    fn write(&self, keys: &[u32]) {
        keys.iter().for_each(|key| self.stage.key(*key));
    }

    fn heard(&self) -> [String; 3] {
        self.heard.recv_timeout(LONG).unwrap()
    }

    fn picture(&self) -> Image {
        self.stage.settle();
        self.stage.desk.capture(1)
    }
}

fn is_open(report: &Report, name: &str) -> bool {
    report.surfaces.iter().any(|s| s.name == name && s.picture.is_some() && s.open)
}

fn is_dismissed(answer: &Answer) -> bool {
    let error = answer.recv_timeout(LONG).unwrap().unwrap_err();
    matches!(error, zbus::Error::MethodError(name, ..) if name.as_str() == "org.freedesktop.PolicyKit1.Error.Cancelled")
}

#[test]
fn the_dialog_in_dark_and_light() {
    for style in ["dark", "light"] {
        for (scale, output) in [("1x", "800x600"), ("2x", "1600x1200@60*2")] {
            let asked = Asked::start(style, output);
            let _answer = asked.ask("1");
            asked.wait(true);
            golden!("auth", &format!("empty-{style}-{scale}"), asked.picture());
            asked.write(&[30, ENTER]);
            assert_eq!(asked.heard()[2], "a");
            asked.write(&RIGHT);
            // The entry is back in its place by then.
            std::thread::sleep(Duration::from_millis(500));
            asked.stage.rest(|_| true);
            golden!("auth", &format!("wrong-{style}-{scale}"), asked.picture());
        }
    }
}

#[test]
fn a_command_without_room_for_all_of_it_can_be_read_to_its_end() {
    let asked = Asked::start("dark", "800x600");
    let words: String = (0..200).map(|n| format!("word{n} ")).collect();
    let _answer = asked.ask_to("1", &format!("/usr/bin/sh -c {words}the-end"));
    asked.wait(true);
    golden!("auth", "long-start", asked.picture());
    asked.write(&[DOWN; 30]);
    golden!("auth", "long-end", asked.picture());
}

#[test]
fn a_wrong_password_is_asked_for_again_and_the_right_one_is_the_end() {
    let asked = Asked::start("dark", "800x600");
    let answer = asked.ask("cookie of one");
    asked.wait(true);
    asked.write(&[30, 30, ENTER]);
    assert_eq!(asked.heard(), ["root", "cookie of one", "aa"]);
    asked.wait(true);
    assert!(answer.try_recv().is_err());
    asked.write(&RIGHT);
    asked.write(&[ENTER]);
    assert_eq!(asked.heard(), ["root", "cookie of one", "asdf"]);
    answer.recv_timeout(LONG).unwrap().unwrap();
    asked.wait(false);
}

#[test]
fn escape_and_the_first_button_are_a_no_and_the_next_one_is_asked_after_that() {
    let asked = Asked::start("dark", "800x600");
    let [first, second] = ["1", "2"].map(|cookie| {
        let answer = asked.ask(cookie);
        asked.wait(true);
        answer
    });
    asked.write(&[30, ESCAPE]);
    assert!(is_dismissed(&first));
    asked.wait(true);
    // What was written for the first is not there any more.
    asked.write(&[31, ENTER]);
    assert_eq!(asked.heard(), ["root", "2", "s"]);
    asked.wait(true);
    asked.write(&[TAB, ENTER]);
    assert!(is_dismissed(&second));
    asked.wait(false);
}

#[test]
fn enter_for_the_program_before_sends_nothing() {
    let asked = Asked::start("dark", "800x600");
    let answer = asked.ask("1");
    let desk: &Desk = &asked.stage.desk;
    desk.until("the dialog is open", |report| is_open(report, "authentication"));
    let begin = Instant::now();
    [ENTER, ESCAPE].iter().for_each(|key| asked.stage.press(*key));
    // On a slow machine that was not soon after it.
    if begin.elapsed() < Duration::from_millis(300) {
        asked.wait(true);
        assert!(answer.try_recv().is_err() && asked.heard.try_recv().is_err());
    }
}

#[test]
fn polkit_takes_its_question_back() {
    let asked = Asked::start("dark", "800x600");
    let _answer = asked.ask("1");
    asked.wait(true);
    let (name, path) = &asked.agent;
    block_on(asked.polkit.call_method(Some(&**name), &**path, Some(AGENT), "CancelAuthentication", &"1")).unwrap();
    asked.wait(false);
}

#[test]
fn a_polkit_that_registering_has_started_can_ask() {
    let asked = Asked::start("dark", "800x600");
    let _answer = asked.ask("1");
    asked.wait(true);
    assert!(asked.registered.try_recv().is_err());
}

#[test]
fn a_polkit_that_comes_later_or_has_another_agent_first_can_ask() {
    for there in [Polkit::Comes, Polkit::HasOther] {
        let asked = Asked::start_with(there, "dark", "800x600");
        let _answer = asked.ask("1");
        asked.wait(true);
    }
}

#[test]
fn a_polkit_that_has_started_again_can_ask() {
    let mut asked = Asked::start("dark", "800x600");
    let _lost = asked.ask("1");
    asked.wait(true);
    block_on(asked.polkit.release_name(POLKIT)).unwrap();
    asked.wait(false);
    asked.polkit = polkitd(&asked.address, asked.registers.clone(), None);
    block_on(asked.polkit.request_name(POLKIT)).unwrap();
    let agent = asked.agent.clone();
    asked.registers();
    assert_eq!(asked.agent, agent);
    let _answer = asked.ask("2");
    asked.wait(true);
}

#[test]
fn polkit_can_ask_after_something_that_nobody_can_read() {
    let mut asked = Asked::start("dark", "800x600");
    let (name, path) = asked.agent.clone();
    let broken = asked.polkit.call_method(Some(&*name), &*path, Some(AGENT), "BeginAuthentication", &"what?");
    assert!(block_on(broken).is_err());
    asked.registers();
    assert_ne!(asked.agent.0, name);
    let _answer = asked.ask("1");
    asked.wait(true);
}

#[test]
fn nobody_but_polkit_can_ask() {
    let asked = Asked::start("dark", "800x600");
    let other = Builder::address(&*format!("unix:path={}", asked.folder.path().join("bus").display())).unwrap();
    let other = block_on(other.build()).unwrap();
    let (name, path) = &asked.agent;
    let details = HashMap::<&str, &str>::new();
    let what = (
        "",
        "Your password, please",
        "",
        details,
        "1",
        vec![("unix-user", HashMap::from([("uid", Value::from(0_u32))]))],
    );
    let asks = other.call_method(Some(&**name), &**path, Some(AGENT), "BeginAuthentication", &what);
    assert!(block_on(asks).is_err());
    asked.wait(false);
}
