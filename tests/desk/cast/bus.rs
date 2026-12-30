//! The way of an app that uses the portal: the frontend asks the real backend over D-Bus.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command as Program, Stdio},
    thread::{self, JoinHandle},
};

use async_io::block_on;
use dwerg_test::program;
use tempfile::TempDir;
use x11rb::protocol::xproto::ConnectionExt as _;
use zbus::{
    Connection as Bus, MatchRule, MessageStream,
    connection::Builder,
    export::ordered_stream::OrderedStreamExt,
    message::Type,
    zvariant::{ObjectPath, OwnedValue, Value},
};

use super::*;
use crate::x11::client::{x11_app, x11_app_of_nobody};

pub(super) const BACKEND: &str = "org.freedesktop.impl.portal.desktop.dwerg";
pub(super) const PATH: &str = "/org/freedesktop/portal/desktop";
const CAST: &str = "org.freedesktop.impl.portal.ScreenCast";
const PICTURE: &str = "org.freedesktop.impl.portal.Screenshot";
const BACKGROUND: &str = "org.freedesktop.impl.portal.Background";
pub(super) const APP: &str = "org.example.Call";

pub(super) type Results = (u32, HashMap<String, OwnedValue>);
type Streams = Vec<(u32, HashMap<String, OwnedValue>)>;

struct Runs(Child);

impl Drop for Runs {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// The frontend, with the backend beside it.
pub(super) struct Frontend {
    pub bus: Bus,
    _backend: Runs,
    _daemon: Runs,
    address: String,
    pub home: TempDir,
}

/// A bus with nobody on it, in a folder that is the home of who comes.
pub(super) struct Daemon {
    runs: Runs,
    pub address: String,
    home: TempDir,
}

impl Daemon {
    #[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
    pub fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", home.path().join("bus").display());
        let mut daemon = Program::new("dbus-daemon");
        daemon.args(["--session", "--nofork", "--print-address", "--address", &address]).stdout(Stdio::piped());
        let mut runs = Runs(daemon.spawn().unwrap());
        // It listens once it has said where.
        BufReader::new(runs.0.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self { runs, address, home }
    }
}

pub(super) fn path(name: &str) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/{name}")).unwrap()
}

impl Frontend {
    pub fn start(desk: &Desk) -> Self {
        Self::on(desk, Daemon::start())
    }

    /// The same on a bus that others are on as well.
    #[allow(clippy::disallowed_methods, reason = "this process is no compositor that has to protect what it starts")]
    pub fn on(desk: &Desk, daemon: Daemon) -> Self {
        let Daemon { runs: daemon, address, home } = daemon;
        let mut backend = Program::new(program("dwerg-portal"));
        backend.env("DBUS_SESSION_BUS_ADDRESS", &address).env("HOME", home.path());
        backend.env("WAYLAND_DISPLAY", desk.listen(Client::Portal));
        for name in ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] {
            backend.env_remove(name);
        }
        let backend = Runs(backend.spawn().unwrap());
        let bus = Builder::address(&*address).unwrap().name("org.freedesktop.portal.Desktop").unwrap();
        let own = Self { bus: block_on(bus.build()).unwrap(), _backend: backend, _daemon: daemon, address, home };
        let names = block_on(zbus::fdo::DBusProxy::new(&own.bus)).unwrap();
        let begun = Instant::now();
        while !block_on(names.name_has_owner(BACKEND.try_into().unwrap())).unwrap() {
            assert!(begun.elapsed() < Duration::from_secs(20), "the backend does not come");
            thread::sleep(Duration::from_millis(5));
        }
        own
    }

    /// Another program on the same bus.
    pub fn stranger(&self) -> Bus {
        block_on(Builder::address(&*self.address).unwrap().build()).unwrap()
    }

    /// Begins with a cast that uses this session, to be remembered while the app runs or longer, with what was allowed before.
    fn select(&self, session: &str, persists: u32, restore: Option<Value<'_>>) {
        let (request, session, none) = (path("select"), path(session), HashMap::<&str, Value<'_>>::new());
        let ask = |method, options: &HashMap<&str, Value<'_>>| {
            let body = (&request, &session, APP, options);
            let answer = block_on(self.bus.call_method(Some(BACKEND), PATH, Some(CAST), method, &body)).unwrap();
            assert_eq!(answer.body().deserialize::<Results>().unwrap().0, 0, "{method}");
        };
        ask("CreateSession", &none);
        let mut options = HashMap::from([("types", 3_u32.into()), ("persist_mode", persists.into())]);
        options.extend(restore.map(|data| ("restore_data", data)));
        ask("SelectSources", &options);
    }

    /// Asks for something that the user can take a while for.
    pub fn asks<B>(&self, interface: &'static str, method: &'static str, body: B) -> JoinHandle<Results>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType + Send + Sync + 'static,
    {
        let bus = self.bus.clone();
        thread::spawn(move || {
            let answer = block_on(bus.call_method(Some(BACKEND), PATH, Some(interface), method, &body)).unwrap();
            answer.body().deserialize().unwrap()
        })
    }

    /// Asks for something that is there at once, or not.
    pub fn call<A>(
        &self,
        interface: &str,
        method: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> zbus::Result<A>
    where
        A: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        block_on(self.bus.call_method(Some(BACKEND), PATH, Some(interface), method, body))?.body().deserialize()
    }

    /// What the backend tells of from now on.
    pub fn signals(&self) -> MessageStream {
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(BACKEND).unwrap().build();
        block_on(MessageStream::for_match_rule(rule, &self.bus, None)).unwrap()
    }

    fn begin(&self, session: &str) -> JoinHandle<Results> {
        let none = HashMap::<&str, Value<'_>>::new();
        self.asks(CAST, "Start", (path("start"), path(session), APP, "", none))
    }

    fn waits(desk: &Desk, answer: JoinHandle<Results>) -> Results {
        let begun = Instant::now();
        while !answer.is_finished() {
            assert!(begun.elapsed() < Duration::from_secs(20), "no answer comes");
            desk.frame();
            thread::sleep(Duration::from_millis(5));
        }
        answer.join().unwrap()
    }

    pub fn close(&self, object: &str, interface: &str) {
        let interface = format!("org.freedesktop.impl.portal.{interface}");
        block_on(self.bus.call_method(Some(BACKEND), path(object), Some(&*interface), "Close", &())).unwrap();
    }
}

fn streams(answer: &Results) -> Streams {
    assert_eq!(answer.0, 0);
    Streams::try_from(answer.1["streams"].try_clone().unwrap()).unwrap()
}

#[test]
fn an_app_casts_through_the_portal_and_is_told_when_it_is_over() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);

    frontend.select("one", 2, None);
    let begins = frontend.begin("one");
    user.answers(&[Choice::Display(1)], Answer::Allow);
    let first = begins.join().unwrap();
    let all = streams(&first);
    let [(node, about)] = &all[..] else { panic!("{all:?}") };
    assert_eq!(<(i32, i32)>::try_from(about["size"].try_clone().unwrap()).unwrap(), (320, 240));
    assert_eq!(u32::try_from(&about["source_type"]).unwrap(), 1);
    let reader = Reader::start(*node, None);
    desk.frame();
    let now = opaque(desk.capture(1));
    reader.until(frames(&desk), shows(&now));
    user.hears("Share {");
    frontend.close("one", "Session");
    user.hears("ShareGone");

    // What came with it is enough the next time, and the user can end it.
    let restore = first.1["restore_data"].try_clone().unwrap();
    frontend.select("two", 2, Some(restore.into()));
    streams(&frontend.begin("two").join().unwrap());
    let share = number(&user.hears("Share {"), "share");
    let closed = MatchRule::builder().msg_type(Type::Signal).member("Closed").unwrap().build();
    let mut closed = block_on(MessageStream::for_match_rule(closed, &frontend.bus, None)).unwrap();
    user.desktop.end_share(share);
    user.app.sync();
    let closed = block_on(closed.next()).unwrap().unwrap();
    assert_eq!(closed.header().path().unwrap().as_str(), "/two");
}

/// How long the frontend is to keep what comes with an answer, and that.
fn kept(answer: &Results) -> (u32, Value<'static>) {
    streams(answer);
    (u32::try_from(&answer.1["persist_mode"]).unwrap(), answer.1["restore_data"].try_clone().unwrap().into())
}

#[test]
fn an_app_is_remembered_after_its_end_only_when_the_user_wants_that() {
    let desk = Desk::start(&["320x240@60", "320x240@60+twin"]);
    let _pipewire = PipeWire::start(desk.dir());
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let sessions = std::cell::Cell::new(0);
    let begin = |persists, restore: Option<&Value<'static>>| {
        sessions.set(sessions.get() + 1);
        let session = format!("s{}", sessions.get());
        frontend.select(&session, persists, restore.map(|restore| restore.try_clone().unwrap()));
        (frontend.begin(&session), session)
    };
    let mut answer = |remembers: bool, answer| {
        let asked = user.hears("ShareQuestion");
        let serial = number(&asked, "serial");
        user.choose(serial, &[Choice::Display(2)]);
        if remembers {
            user.desktop.remember(serial);
        }
        user.desktop.answer(serial, answer);
        user.app.sync();
        number(&asked, "can_be_remembered") == 1
    };
    // The app's own, whether it offers more, whether the user wants it, and what it gets.
    let mut asked = Vec::new();
    for (persists, remembers) in [(1, false), (1, true), (2, false), (2, true)] {
        let (begins, session) = begin(persists, None);
        let is_offered = answer(remembers, Answer::Allow);
        let (keeps, data) = kept(&begins.join().unwrap());
        frontend.close(&session, "Session");
        asked.push((persists, remembers, is_offered, keeps, data));
    }
    let got: Vec<_> = asked
        .iter()
        .map(|(persists, remembers, offered, keeps, _)| (*persists, *remembers, *offered, *keeps))
        .collect();
    assert_eq!(got, [(1, false, false, 1), (1, true, false, 1), (2, false, true, 1), (2, true, true, 2)]);

    // What was not to last does not begin to when the app shows it and wants more. Nobody is asked, or this would wait.
    for (.., keeps, data) in &asked {
        let (begins, session) = begin(2, Some(data));
        assert_eq!(kept(&begins.join().unwrap()).0, *keeps);
        frontend.close(&session, "Session");
    }

    // A no leaves nothing behind, and what was allowed before is as good as it was.
    let lasting = &asked[3].4;
    desk.control(&Command::Disconnect { output: 2 });
    desk.frame();
    let (begins, session) = begin(2, Some(lasting));
    answer(true, Answer::Deny);
    let (end, results) = begins.join().unwrap();
    assert_eq!((end, results.len()), (1, 0));
    frontend.close(&session, "Session");
    desk.control(&Command::Connect { output: "320x240@60+twin".into() });
    desk.frame();
    let (begins, _) = begin(2, Some(lasting));
    assert_eq!(kept(&begins.join().unwrap()).0, 2);
}

#[test]
fn a_question_goes_with_the_app_and_a_cast_with_the_frontend() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    frontend.select("one", 2, None);
    let begins = frontend.begin("one");
    user.hears("ShareQuestion");
    frontend.close("start", "Request");
    assert_eq!(begins.join().unwrap().0, 1);
    user.hears("QuestionGone");

    let begins = frontend.begin("one");
    user.answers(&[Choice::Display(1)], Answer::Allow);
    streams(&begins.join().unwrap());
    user.hears("Share {");
    block_on(frontend.bus.release_name("org.freedesktop.portal.Desktop")).unwrap();
    user.hears("ShareGone");
}

/// Any program of the user is on the bus. One that says itself what it was allowed gets nothing.
#[test]
fn a_program_that_is_not_the_frontend_gets_nothing() {
    let desk = Desk::start(&["320x240@60"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    frontend.select("one", 2, None);
    let other = frontend.stranger();
    let denied = |interface, method, body: &dyn Fn(&str) -> zbus::Result<zbus::Message>| {
        let error = body(method).unwrap_err().to_string();
        assert!(error.contains("AccessDenied"), "{interface} {method}: {error}");
    };
    let none = || HashMap::<&str, Value<'_>>::new();
    let yes = || HashMap::from([("permission_store_checked", Value::from(true))]);
    let (request, session) = (path("other"), path("one"));
    denied(CAST, "CreateSession", &|method| {
        block_on(other.call_method(Some(BACKEND), PATH, Some(CAST), method, &(&request, path("own"), APP, none())))
    });
    denied(CAST, "SelectSources", &|method| {
        block_on(other.call_method(Some(BACKEND), PATH, Some(CAST), method, &(&request, &session, APP, none())))
    });
    denied(CAST, "Start", &|method| {
        block_on(other.call_method(Some(BACKEND), PATH, Some(CAST), method, &(&request, &session, APP, "", none())))
    });
    for method in ["Screenshot", "PickColor"] {
        denied(PICTURE, method, &|method| {
            block_on(other.call_method(Some(BACKEND), PATH, Some(PICTURE), method, &(&request, APP, "", yes())))
        });
    }
    assert!(!user.has_heard("ShareQuestion"));
}

#[test]
fn an_app_gets_a_picture_and_a_colour() {
    let desk = Desk::start(&["320x240@60"]);
    let frontend = Frontend::start(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (60., 50.), (120, 80), GREEN);
    let mut user = User::new(&desk);
    desk.frame();
    let before = opaque(desk.capture(1));
    let picture = |options: HashMap<&'static str, Value<'static>>| {
        frontend.asks(PICTURE, "Screenshot", (path("picture"), APP, "", options))
    };
    let read = |answer: &Results| {
        assert_eq!(answer.0, 0);
        let uri = <&str>::try_from(&answer.1["uri"]).unwrap();
        let file = uri.strip_prefix("file://").unwrap();
        assert!(file.starts_with(frontend.home.path().to_str().unwrap()), "{file}");
        let picture = image::open(file).unwrap().into_rgba8();
        Image { width: picture.width(), height: picture.height(), pixels: picture.into_raw() }
    };
    let whole = picture(HashMap::from([("permission_store_checked", true.into())]));
    assert!(read(&Frontend::waits(&desk, whole)) == before);

    // One that the frontend has not asked about is a question.
    let piece = picture(HashMap::new());
    let mut answers = |area: [f64; 4]| {
        let serial = number(&user.hears("ShareQuestion"), "serial");
        let [x, y, width, height] = area;
        user.desktop.choose_area(serial, 1, x, y, width, height);
        user.desktop.answer(serial, Answer::Allow);
        user.app.sync();
    };
    answers([50., 40., 100., 60.]);
    assert!(read(&Frontend::waits(&desk, piece)) == before.part((50, 40, 100, 60)));

    let none = HashMap::<&str, Value<'_>>::new();
    let colour = frontend.asks(PICTURE, "PickColor", (path("colour"), APP, "", none));
    answers([100., 90., 1., 1.]);
    let (end, said) = Frontend::waits(&desk, colour);
    let said = <(f64, f64, f64)>::try_from(said["color"].try_clone().unwrap()).unwrap();
    let [red, green, blue, _] = rgba(GREEN).map(|part| f64::from(part) / 255.);
    assert_eq!((end, said), (0, (red, green, blue)));
}

#[test]
fn an_app_goes_on_without_a_window() {
    let desk = Desk::start(&["320x240@60"]);
    let frontend = Frontend::start(&desk);
    let ask = |bus: &Bus, method, body: &(ObjectPath<'_>, &str, &str)| {
        block_on(bus.call_method(Some(BACKEND), PATH, Some(BACKGROUND), method, body))
    };
    let question = (path("notify"), APP, "Call");
    let answer = ask(&frontend.bus, "NotifyBackground", &question).unwrap();
    let (_, results) = answer.body().deserialize::<Results>().unwrap();
    assert_eq!(u32::try_from(&results["result"]).unwrap(), 1);

    let refused = |answer: zbus::Result<_>| match answer {
        Err(zbus::Error::MethodError(name, ..)) => name.to_string(),
        other => panic!("{other:?}"),
    };
    let other = frontend.stranger();
    assert_eq!(refused(ask(&other, "NotifyBackground", &question)), "org.freedesktop.DBus.Error.AccessDenied");
    let state = block_on(other.call_method(Some(BACKEND), PATH, Some(BACKGROUND), "GetAppState", &()));
    assert_eq!(refused(state), "org.freedesktop.DBus.Error.AccessDenied");
}

/// The frontend ends an app that is not in an answer and may not go on without a window.
#[test]
fn the_frontend_hears_which_sandboxed_apps_have_windows() {
    let desk = Desk::start(&["800x600@60"]);
    let frontend = Frontend::start(&desk);
    let rule = MatchRule::builder().msg_type(Type::Signal).interface(BACKGROUND).unwrap();
    let rule = rule.member("RunningApplicationsChanged").unwrap().build();
    let mut changes = block_on(MessageStream::for_match_rule(rule, &frontend.bus, None)).unwrap();
    let apps = || {
        let answer = block_on(frontend.bus.call_method(Some(BACKEND), PATH, Some(BACKGROUND), "GetAppState", &()));
        let states = answer.ok()?.body().deserialize::<HashMap<String, OwnedValue>>().unwrap();
        Some(states.into_iter().map(|(app, state)| (app, u32::try_from(state).unwrap())).collect::<Vec<_>>())
    };
    // When they are not known, that is an error and not an empty answer.
    let mut are_told = |wanted: Option<&[&str]>| {
        let wanted = wanted.map(|apps| apps.iter().map(|app| ((*app).to_owned(), 1)).collect::<Vec<_>>());
        while apps() != wanted {
            let told = async { changes.next().await.is_some() };
            let late = async {
                async_io::Timer::after(Duration::from_secs(20)).await;
                false
            };
            assert!(block_on(futures_lite::future::or(told, late)), "the frontend is not told: {:?}", apps());
        }
    };
    are_told(Some(&[]));
    let mut sandboxed = App::new(desk.connect_as(Client::Sandboxed).connection.clone());
    let window = sandboxed.window((200, 100), RED);
    // It says so of itself, and is not in a sandbox.
    let mut other = app(&desk);
    let named = other.window((200, 100), GREEN);
    named.toplevel.set_app_id("org.example.Other".into());
    other.sync();
    let x11 = x11_app(&desk);
    x11.show(x11.window("X11", (0, 0, 100, 80), BLUE));
    desk.until("all are there", |report| report.places.len() == 3);
    are_told(Some(&["org.example.Sandboxed"]));

    // One that is in no list of windows is a window all the same.
    let nobody = x11_app_of_nobody(&desk);
    let palette = nobody.window("palette", (0, 0, 100, 80), BLUE);
    nobody.atoms(palette, "_NET_WM_STATE", &["_NET_WM_STATE_SKIP_TASKBAR"]);
    nobody.show(palette);
    are_told(None);
    nobody.connection.destroy_window(palette).unwrap();
    nobody.sync();
    are_told(Some(&["org.example.Sandboxed"]));

    // It has another one left.
    let second = sandboxed.window((200, 100), RED);
    window.toplevel.destroy();
    window.xdg.destroy();
    sandboxed.sync();
    desk.settle();
    are_told(Some(&["org.example.Sandboxed"]));
    second.toplevel.destroy();
    second.xdg.destroy();
    sandboxed.sync();
    are_told(Some(&[]));
}
