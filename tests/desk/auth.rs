//! The dialog that polkit asks for a password with, in the real shell. polkitd, logind and polkit's helper are stand-ins.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_comp::control;
use dwerg_test::{Desk, Image, Report, golden};
use wayland_client::protocol::wl_keyboard;
use zbus::{
    Connection, Message, MessageStream,
    connection::Builder,
    export::{ordered_stream::OrderedStreamExt, serde::Serialize},
    fdo::DBusProxy,
    interface,
    message::{Header, Type},
    names::BusName,
    zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use crate::stage::{DOWN, ENTER, ESCAPE, Scene, Stage, TAB};

const LONG: Duration = Duration::from_secs(30);
const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
/// The keys of `asdf`, which is the password.
const RIGHT: [u32; 4] = [30, 31, 32, 33];
const BACKSPACE: u32 = 14;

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

/// What the helper does with an attempt.
const ASKS: u8 = 0;
/// It does not ask yet.
const WAITS: u8 = 1;
/// It asks and takes no answer.
const IS_DEAF: u8 = 2;
/// It reads a finger and asks for nothing.
const FINGER: u8 = 3;
const ENDS: u8 = 4;

/// Asks once for a password on each connection, and hands on who should have it, the cookie and what was answered.
struct Helper {
    path: PathBuf,
    does: Arc<AtomicU8>,
    listens: Option<JoinHandle<()>>,
}

impl Helper {
    fn start(path: &Path, heard: Sender<[String; 3]>) -> Self {
        let listener = UnixListener::bind(path).unwrap();
        let does = Arc::new(AtomicU8::new(ASKS));
        let now = does.clone();
        let listens = std::thread::spawn(move || {
            let mut attempts = Vec::new();
            for wire in listener.incoming() {
                if now.load(Relaxed) == ENDS {
                    break;
                }
                let (wire, heard, now) = (wire.unwrap(), heard.clone(), now.clone());
                attempts.push(std::thread::spawn(move || attempt(wire, &heard, &now)));
            }
            attempts.into_iter().for_each(|attempt| attempt.join().unwrap());
        });
        Self { path: path.to_owned(), does, listens: Some(listens) }
    }

    fn does(&self, what: u8) {
        self.does.store(what, Relaxed);
    }
}

impl Drop for Helper {
    /// After the shell, whose end is that of each attempt.
    fn drop(&mut self) {
        self.does(ENDS);
        UnixStream::connect(&self.path).unwrap();
        let ended = self.listens.take().unwrap().join();
        assert!(ended.is_ok() || std::thread::panicking());
    }
}

fn attempt(mut wire: UnixStream, heard: &Sender<[String; 3]>, does: &AtomicU8) {
    let mut lines = BufReader::new(wire.try_clone().unwrap()).lines();
    let mut line = || lines.next()?.ok();
    let (Some(user), Some(cookie)) = (line(), line()) else { return };
    if does.load(Relaxed) == FINGER {
        heard.send([user, cookie, String::new()]).ok();
        wire.write_all(b"SUCCESS\n").ok();
        return;
    }
    let sleep = || std::thread::sleep(Duration::from_millis(5));
    while does.load(Relaxed) == WAITS {
        sleep();
    }
    let is_deaf = does.load(Relaxed) == IS_DEAF;
    if is_deaf {
        wire.shutdown(Shutdown::Read).unwrap();
    }
    // The shell can have gone meanwhile.
    if wire.write_all(b"PAM_PROMPT_ECHO_OFF Password: \n").is_err() {
        return;
    }
    // It stays, for one that goes is noticed by that.
    while is_deaf && does.load(Relaxed) != ENDS {
        sleep();
    }
    // The dialog was closed when there is none.
    let Some(answer) = line() else { return };
    let said = if answer == "asdf" { "SUCCESS\n" } else { "FAILURE\n" };
    heard.send([user, cookie, answer]).ok();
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
    helper: Helper,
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
        let helper = Helper::start(&socket, hears);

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
            helper,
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
        self.send(&[self.asks(cookie, command)]).remove(0)
    }

    fn asks(&self, cookie: &str, command: &str) -> Message {
        let text = format!("Authentication is needed to run `{command}' as the super user");
        let user = |id: u32| ("unix-user", HashMap::from([("uid", Value::from(id))]));
        let details = HashMap::<&str, &str>::new();
        self.call(
            "BeginAuthentication",
            &("org.freedesktop.policykit.exec", &*text, "", details, cookie, vec![user(0)]),
        )
    }

    fn call(&self, name: &str, what: &(impl Serialize + DynamicType)) -> Message {
        let (agent, path) = &self.agent;
        let call = Message::method_call(&**path, name).unwrap().destination(&**agent).unwrap();
        call.interface(AGENT).unwrap().build(what).unwrap()
    }

    /// Sends these one right after the other, and gives what is said to each.
    fn send(&self, calls: &[Message]) -> Vec<Answer> {
        let answers = calls.iter().map(|call| {
            let (tells, told) = channel();
            let (serial, mut heard) = (call.primary_header().serial_num(), MessageStream::from(&self.polkit));
            std::thread::spawn(move || {
                let answer = loop {
                    let Some(message) = block_on(heard.next()) else { return };
                    match message {
                        Ok(message) if message.header().reply_serial() == Some(serial) => break message,
                        Ok(_) => {}
                        Err(_) => return,
                    }
                };
                let is_error = answer.message_type() == Type::Error;
                tells.send(if is_error { Err(answer.into()) } else { Ok(()) }).ok();
            });
            told
        });
        let answers = answers.collect();
        calls.iter().for_each(|call| block_on(self.polkit.send(call)).unwrap());
        answers
    }

    fn withdraw(&self, cookie: &str) {
        self.send(&[self.call("CancelAuthentication", &cookie)])[0].recv_timeout(LONG).unwrap().unwrap();
    }

    /// Waits until the dialog has begun to go, while the time of the desk stands still.
    fn goes(&self) {
        let begin = Instant::now();
        while is_open(&self.stage.desk.report(), "authentication") {
            assert!(begin.elapsed() < LONG, "it stays");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// How many keys the app below has heard since the last time, each down and up.
    fn app_hears(&self) -> usize {
        let mut app = self.stage.app.borrow_mut();
        app.sync();
        app.heard.keyboard.drain(..).filter(|event| matches!(event, wl_keyboard::Event::Key { .. })).count()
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
fn polkit_takes_questions_back_and_each_is_answered() {
    let asked = Asked::start("dark", "800x600");
    let [shown, waits] = ["1", "2"].map(|cookie| {
        let answer = asked.ask(cookie);
        asked.wait(true);
        answer
    });
    asked.withdraw("2");
    assert!(is_dismissed(&waits));
    assert!(shown.try_recv().is_err());
    asked.withdraw("1");
    assert!(is_dismissed(&shown));
    asked.wait(false);
}

#[test]
fn a_question_taken_back_before_it_was_seen_leaves_room_for_the_next() {
    let asked = Asked::start("dark", "800x600");
    let [first, second] = ["1", "2"].map(|cookie| asked.asks(cookie, "true"));
    let answers = asked.send(&[first, second, asked.call("CancelAuthentication", &"1")]);
    assert!(is_dismissed(&answers[0]));
    asked.wait(true);
    asked.write(&RIGHT);
    asked.write(&[ENTER]);
    assert_eq!(asked.heard(), ["root", "2", "asdf"]);
    answers[1].recv_timeout(LONG).unwrap().unwrap();
    asked.wait(false);
}

#[test]
fn a_helper_that_takes_no_answer_can_be_tried_again() {
    let asked = Asked::start("dark", "800x600");
    asked.helper.does(IS_DEAF);
    let answer = asked.ask("1");
    asked.wait(true);
    asked.write(&[30, ENTER]);
    asked.helper.does(ASKS);
    // This begins again, and is no answer. Neither is the next one, with nothing written.
    asked.write(&[ENTER, ENTER]);
    assert!(asked.heard.recv_timeout(Duration::from_secs(1)).is_err());
    asked.write(&RIGHT);
    asked.write(&[ENTER]);
    assert_eq!(asked.heard(), ["root", "1", "asdf"]);
    answer.recv_timeout(LONG).unwrap().unwrap();
}

#[test]
fn enter_before_the_helper_asks_is_not_for_what_is_written_after_it() {
    let asked = Asked::start("dark", "800x600");
    asked.helper.does(WAITS);
    let _answer = asked.ask("1");
    asked.wait(true);
    asked.write(&[30, ENTER, BACKSPACE]);
    asked.write(&RIGHT);
    asked.helper.does(ASKS);
    assert!(asked.heard.recv_timeout(Duration::from_secs(2)).is_err());
    asked.write(&[ENTER]);
    assert_eq!(asked.heard()[2], "asdf");
}

/// The finger is meant for the lock.
#[test]
fn nobody_is_asked_behind_the_lock() {
    let asked = Asked::start("dark", "800x600");
    let lock = |on: bool| {
        asked.stage.desk.control(&control::Command::Lock(on));
        assert_eq!(asked.stage.desk.report().locked.0, on);
    };
    let nothing_comes = || assert!(asked.heard.recv_timeout(Duration::from_secs(1)).is_err());
    lock(true);
    asked.helper.does(FINGER);
    let answer = asked.ask("1");
    nothing_comes();
    assert!(answer.try_recv().is_err());
    lock(false);
    assert_eq!(asked.heard(), ["root", "1", ""]);
    answer.recv_timeout(LONG).unwrap().unwrap();
    asked.wait(false);

    asked.helper.does(ASKS);
    let answer = asked.ask("2");
    asked.wait(true);
    asked.write(&[30]);
    lock(true);
    asked.write(&[ENTER]);
    lock(false);
    let begin = Instant::now();
    asked.stage.press(ENTER);
    // On a slow machine that was not soon after it.
    let is_soon = begin.elapsed() < Duration::from_millis(300);
    asked.wait(true);
    assert!(!is_soon || answer.try_recv().is_err());
    nothing_comes();
    asked.write(&RIGHT);
    asked.write(&[ENTER]);
    assert_eq!(asked.heard(), ["root", "2", "asdf"]);
    answer.recv_timeout(LONG).unwrap().unwrap();
}

#[test]
fn the_rest_of_a_password_is_for_no_app_when_the_dialog_goes_by_itself() {
    let asked = Asked::start("dark", "800x600");
    let _answer = asked.ask("1");
    asked.wait(true);
    asked.write(&[30]);
    asked.withdraw("1");
    asked.goes();
    [31, ENTER].iter().for_each(|key| asked.stage.press(*key));
    assert_eq!(asked.app_hears(), 0);
    asked.stage.desk.advance(Duration::from_millis(600));
    asked.stage.press(30);
    assert_eq!(asked.app_hears(), 2);

    let _answer = asked.ask("2");
    asked.wait(true);
    let escape = |pressed| asked.stage.desk.control(&control::Command::Key { code: ESCAPE, pressed });
    escape(true);
    asked.goes();
    escape(false);
    assert_eq!(asked.app_hears(), 1, "it has the keys before that one is up");
    asked.stage.press(30);
    assert_eq!(asked.app_hears(), 2, "the user has closed it");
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

#[test]
fn fractional_dialog_keeps_its_size() {
    for output in ["1600x1000*1.25", "1920x1200*1.5"] {
        let asked = Asked::start("dark", output);
        let _answer = asked.ask("1");
        asked.wait(true);
        asked.stage.sized(&[(dwerg_test::Role::Dialog, "authentication")]);
    }
}

/// With two at once one of them would not have the keyboard, and the time of the other would run where nobody sees it.
#[test]
fn the_question_before_the_end_of_the_session_makes_room_and_comes_back() {
    let asked = Asked::start("dark", "800x600");
    let comes_to = |ends: bool, auth: bool| {
        asked.stage.rest(|report| is_open(report, "end-session") == ends && is_open(report, "authentication") == auth);
    };
    asked.stage.desk.control(&control::Command::Toggle { name: "power-off".into() });
    comes_to(true, false);
    let _answer = asked.ask("1");
    comes_to(false, true);
    asked.withdraw("1");
    comes_to(true, false);
    // The other way round it waits for its turn. Right after the password no key gets to anybody.
    asked.stage.settle();
    asked.stage.key(ESCAPE);
    comes_to(false, false);
    let _answer = asked.ask("2");
    comes_to(false, true);
    asked.stage.desk.control(&control::Command::Toggle { name: "power-off".into() });
    comes_to(false, true);
    asked.withdraw("2");
    comes_to(true, false);
}
