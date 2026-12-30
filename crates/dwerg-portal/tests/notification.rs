//! What an app hears of its notifications, on a bus with stand-ins for the frontend and for who shows them.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

use async_io::block_on;
use zbus::{
    Connection, MatchRule, MessageStream,
    connection::Builder,
    export::ordered_stream::OrderedStreamExt,
    interface,
    message::Type,
    zvariant::{OwnedValue, Value},
};

const BACKEND: &str = "org.freedesktop.impl.portal.desktop.dwerg";
const PATH: &str = "/org/freedesktop/portal/desktop";
const NOTIFICATION: &str = "org.freedesktop.impl.portal.Notification";
const SHELL: &str = "org.freedesktop.Notifications";
const SHELL_PATH: &str = "/org/freedesktop/Notifications";
const APP: &str = "org.example.App";

struct Runs(Child);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[derive(Debug, PartialEq)]
enum Asked {
    Shown { title: String, replaces: u32 },
    Closed(u32),
}

/// Gives each the number 7, and a second one 8. The user is there before the answer: presses it if the title says so, or puts it away.
struct Shell(Sender<Asked>);

#[interface(name = "org.freedesktop.Notifications")]
impl Shell {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn notify(
        &self,
        _app_name: String,
        replaces: u32,
        _icon: String,
        title: String,
        _body: String,
        _actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        _expires: i32,
        #[zbus(connection)] bus: &Connection,
    ) -> u32 {
        if title.contains("pressed") {
            let press = (7_u32, "default");
            bus.emit_signal(None::<&str>, SHELL_PATH, SHELL, "ActionInvoked", &press).await.unwrap();
        }
        if title.contains("closed") {
            bus.emit_signal(None::<&str>, SHELL_PATH, SHELL, "NotificationClosed", &(7_u32, 2_u32)).await.unwrap();
        }
        let number = if title == "second" { 8 } else { 7 };
        self.0.send(Asked::Shown { title, replaces }).unwrap();
        number
    }

    fn close_notification(&self, id: u32) {
        self.0.send(Asked::Closed(id)).unwrap();
    }
}

struct Desk {
    address: String,
    frontend: Connection,
    presses: MessageStream,
    _runs: [Runs; 2],
    _home: tempfile::TempDir,
}

#[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
fn start(command: &mut Command) -> Runs {
    Runs(command.stdout(Stdio::piped()).spawn().unwrap())
}

impl Desk {
    fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", home.path().join("bus").display());
        let mut daemon = Command::new("dbus-daemon");
        let mut daemon = start(daemon.args(["--session", "--nofork", "--print-address", "--address", &address]));
        // It listens once it has said where.
        BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        let mut portal = Command::new(env!("CARGO_BIN_EXE_dwerg-portal"));
        portal.env("DBUS_SESSION_BUS_ADDRESS", &address).env("HOME", home.path());
        portal.env_remove("XDG_CONFIG_HOME").env_remove("XDG_STATE_HOME");
        let portal = start(&mut portal);
        let frontend = Builder::address(&*address).unwrap().name("org.freedesktop.portal.Desktop").unwrap();
        let frontend = block_on(frontend.build()).unwrap();
        let rule = MatchRule::builder().msg_type(Type::Signal).interface(NOTIFICATION).unwrap().build();
        let presses = block_on(MessageStream::for_match_rule(rule, &frontend, None)).unwrap();
        let names = block_on(zbus::fdo::DBusProxy::new(&frontend)).unwrap();
        let begin = Instant::now();
        while !block_on(names.name_has_owner(BACKEND.try_into().unwrap())).unwrap() {
            assert!(begin.elapsed() < Duration::from_secs(20), "the portal does not come");
            std::thread::sleep(Duration::from_millis(5));
        }
        Self { address, frontend, presses, _runs: [portal, daemon], _home: home }
    }

    fn shell(&self) -> (Connection, Receiver<Asked>) {
        let (tells, asked) = channel();
        let bus = Builder::address(&*self.address).unwrap().serve_at(SHELL_PATH, Shell(tells)).unwrap();
        (block_on(bus.name(SHELL).unwrap().build()).unwrap(), asked)
    }

    fn adds(&self, id: &str, title: &str, action: &str) {
        let said = HashMap::from([("title", Value::from(title)), ("default-action", action.into())]);
        self.calls("AddNotification", &(APP, id, said));
    }

    fn removes(&self, id: &str) {
        self.calls("RemoveNotification", &(APP, id));
    }

    fn calls(&self, method: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) {
        block_on(self.frontend.call_method(Some(BACKEND), PATH, Some(NOTIFICATION), method, body)).unwrap();
    }

    /// The notification and the action of the next press.
    fn pressed(&mut self) -> (String, String) {
        let late = async {
            async_io::Timer::after(Duration::from_secs(10)).await;
            panic!("the app hears of no press");
        };
        let signal = block_on(futures_lite::future::or(self.presses.next(), late)).unwrap().unwrap();
        let (_, id, action, _) = signal.body().deserialize::<(String, String, String, Vec<OwnedValue>)>().unwrap();
        (id, action)
    }
}

fn shown(title: &str, replaces: u32) -> Asked {
    Asked::Shown { title: title.into(), replaces }
}

#[test]
fn what_the_user_does_before_the_answer_counts() {
    let mut desk = Desk::start();
    let (_shell, asked) = desk.shell();
    desk.adds("one", "pressed", "open");
    assert_eq!(desk.pressed(), ("one".into(), "open".into()));
    // It takes the place of the first, and has an action of its own.
    desk.adds("one", "pressed again", "show");
    assert_eq!(desk.pressed(), ("one".into(), "show".into()));
    desk.removes("one");
    desk.adds("two", "closed", "open");
    desk.removes("two");
    desk.adds("three", "last", "open");
    let all = [shown("pressed", 0), shown("pressed again", 7), Asked::Closed(7), shown("closed", 0), shown("last", 0)];
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), all, "one that was put away is not there to be closed");
}

#[test]
fn another_shell_is_told_nothing_of_what_the_last_one_showed() {
    let desk = Desk::start();
    let (first, asked) = desk.shell();
    desk.adds("one", "first", "open");
    desk.adds("two", "second", "open");
    assert_eq!(asked.try_iter().count(), 2);
    block_on(first.close()).unwrap();
    let (_shell, asked) = desk.shell();
    desk.removes("one");
    desk.adds("two", "second", "open");
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), [shown("second", 0)]);
}
