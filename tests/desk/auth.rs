//! The dialog that polkit asks for a password with, in the real shell. polkitd, logind and polkit's helper are stand-ins.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::Duration,
};

use async_io::block_on;
use dwerg_test::{Desk, Image, Report, golden};
use zbus::{
    Connection,
    connection::Builder,
    interface,
    message::Header,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use crate::stage::{ENTER, ESCAPE, Scene, Stage, TAB};

const LONG: Duration = Duration::from_secs(30);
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

struct Authority(Sender<(String, String, String)>);

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    fn register_authentication_agent(
        &self,
        #[zbus(header)] header: Header<'_>,
        subject: (String, HashMap<String, OwnedValue>),
        _language: &str,
        path: &str,
    ) {
        let session = <&str>::try_from(&subject.1["session-id"]).unwrap().to_owned();
        self.0.send((header.sender().unwrap().to_string(), path.into(), session)).unwrap();
    }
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

struct Asked {
    stage: Stage,
    polkit: Connection,
    /// The agent's name on the bus and its path.
    agent: (String, String),
    heard: Receiver<[String; 3]>,
    _daemon: Daemon,
    folder: tempfile::TempDir,
}

type Answer = Receiver<zbus::Result<()>>;

impl Asked {
    fn start(style: &str, output: &str) -> Self {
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
        let (registers, registered) = channel();
        let builder = Builder::address(&*address).unwrap();
        let builder = builder.serve_at("/org/freedesktop/PolicyKit1/Authority", Authority(registers)).unwrap();
        let builder = builder.serve_at("/org/freedesktop/login1", Logind).unwrap();
        let builder = builder.serve_at("/org/freedesktop/login1/user/self", User).unwrap();
        let builder = builder.name("org.freedesktop.PolicyKit1").unwrap().name("org.freedesktop.login1").unwrap();
        let polkit = block_on(builder.build()).unwrap();
        let (hears, heard) = channel();
        let socket = folder.path().join("helper");
        helper(&socket, hears);

        let environment = [format!("STAGE_SYSTEM_BUS={address}"), format!("STAGE_POLKIT_HELPER={}", socket.display())];
        let environment: Vec<_> = environment.iter().map(|variable| &**variable).collect();
        let settings = format!("appearance.style = {style:?}");
        let scene = Scene { outputs: &[output], settings: &settings, environment: &environment, ..Scene::default() };
        let stage = scene.open();
        let (name, path, session) = registered.recv_timeout(LONG).unwrap();
        assert_eq!(session, "c7");
        Self { stage, polkit, agent: (name, path), heard, _daemon: Daemon(child), folder }
    }

    /// polkit asks for root's password, and hears in its own time how that ended.
    fn ask(&self, cookie: &str) -> Answer {
        let (tells, told) = channel();
        let (bus, (name, path), cookie) = (self.polkit.clone(), self.agent.clone(), cookie.to_owned());
        std::thread::spawn(move || {
            let user = |id: u32| ("unix-user", HashMap::from([("uid", Value::from(id))]));
            let details = HashMap::<&str, &str>::new();
            let text = "Authentication is needed to run `/usr/bin/pacman -Syu' as the super user";
            let what = ("org.freedesktop.policykit.exec", text, "", details, &*cookie, vec![user(0)]);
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
    let begin = std::time::Instant::now();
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
