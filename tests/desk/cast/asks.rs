//! What the portal asks for an app in the real shell, and what comes of the answer.

use std::{
    collections::HashMap,
    sync::mpsc::{Receiver, channel},
    thread::JoinHandle,
};

use async_io::block_on;
use dwerg_test::{golden, root};
use zbus::{
    Message,
    export::ordered_stream::OrderedStreamExt,
    fdo::{DBusProxy, IntrospectableProxy},
    interface,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use super::{
    bus::{APP, BACKEND, Daemon, Frontend, PATH, Results, path},
    *,
};
use crate::stage::{DOWN, ENTER, ESCAPE, Scene, Stage, TAB};

const SHORTCUTS: &str = "org.freedesktop.impl.portal.GlobalShortcuts";
const CHOOSER: &str = "org.freedesktop.impl.portal.AppChooser";
const ACCESS: &str = "org.freedesktop.impl.portal.Access";
const LAUNCHER: &str = "org.freedesktop.impl.portal.DynamicLauncher";
const NOTIFICATION: &str = "org.freedesktop.impl.portal.Notification";
const SPACE: u32 = 57;
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const F9: u32 = 67;

type Options = HashMap<&'static str, Value<'static>>;

fn open() -> (Stage, Frontend) {
    let daemon = Daemon::start();
    let environment = [format!("DBUS_SESSION_BUS_ADDRESS={}", daemon.address), "STAGE_AGENTS=1".to_owned()];
    let environment: Vec<_> = environment.iter().map(|variable| &**variable).collect();
    let apps = &[("Reader", "text-editor"), ("Writer", "text-editor"), ("Call", "text-editor")];
    let stage = Scene { outputs: &["1000x800"], environment: &environment, apps, ..Scene::default() }.open();
    let frontend = Frontend::on(&stage.desk, daemon);
    let names = block_on(DBusProxy::new(&frontend.bus)).unwrap();
    let has = |name: &str| block_on(names.name_has_owner(name.try_into().unwrap())).unwrap();
    stage.desk.until("the shell asks for the portal", |_| has("org.dwerg.Asks"));
    (stage, frontend)
}

fn wait(stage: &Stage, open: bool) {
    let is_open = |report: &dwerg_test::Report| {
        report.surfaces.iter().any(|surface| surface.name == "ask" && surface.picture.is_some() && surface.open)
    };
    stage.rest(|report| is_open(report) == open);
    stage.settle();
    // As long as nothing has to be pressed before the dialog takes anything.
    std::thread::sleep(Duration::from_millis(510));
}

fn keys(stage: &Stage, codes: &[u32]) {
    codes.iter().for_each(|code| stage.key(*code));
}

/// Presses keys together.
fn chord(stage: &Stage, codes: &[u32]) {
    crate::input::press(&stage.desk, codes);
}

fn text(results: &HashMap<String, OwnedValue>, key: &str) -> String {
    <&str>::try_from(&results[key]).unwrap().to_owned()
}

#[test]
fn the_app_that_the_user_picks_opens_it() {
    let (stage, frontend) = open();
    let asks = |request: &str| {
        let choices = ["org.example.Reader", "org.example.Gone", "org.example.Writer"].map(ToOwned::to_owned).to_vec();
        let options = Options::from([
            ("last_choice", "org.example.Writer".into()),
            ("filename", "notes.txt".into()),
            ("activation_token", "asdf".into()),
        ]);
        frontend.asks(CHOOSER, "ChooseApplication", (path(request), APP, "", choices, options))
    };
    // The one of the last time is the first, and is taken.
    let picks = asks("one");
    wait(&stage, true);
    golden!("portal", "choose-app", stage.desk.capture(1));
    keys(&stage, &[DOWN, DOWN, DOWN, DOWN, ENTER]);
    let (result, results) = picks.join().unwrap();
    assert_eq!((result, text(&results, "choice")), (0, "org.example.Writer".into()));
    assert_eq!(text(&results, "activation_token"), "asdf");
    wait(&stage, false);

    let picks = asks("two");
    wait(&stage, true);
    keys(&stage, &[DOWN, DOWN, SPACE, DOWN, DOWN, ENTER]);
    let (result, results) = picks.join().unwrap();
    assert_eq!((result, text(&results, "choice")), (0, "org.example.Reader".into()));
    wait(&stage, false);

    // Others come while it is open, and none is taken then.
    let picks = asks("three");
    wait(&stage, true);
    let others = vec!["org.example.Call".to_owned()];
    frontend.call::<()>(CHOOSER, "UpdateChoices", &(path("three"), others)).unwrap();
    wait(&stage, true);
    keys(&stage, &[DOWN, SPACE, DOWN, DOWN, ENTER]);
    let (result, results) = picks.join().unwrap();
    assert_eq!((result, text(&results, "choice")), (0, "org.example.Call".into()));
    wait(&stage, false);

    let picks = asks("four");
    wait(&stage, true);
    keys(&stage, &[ESCAPE]);
    assert_eq!(picks.join().unwrap().0, 1);
    wait(&stage, false);

    // The app takes its question back.
    let picks = asks("five");
    wait(&stage, true);
    frontend.close("five", "Request");
    assert_ne!(picks.join().unwrap().0, 0);
    wait(&stage, false);
}

/// Binds two shortcuts for a session.
fn binds(frontend: &Frontend, session: &'static str) -> JoinHandle<Results> {
    let made: Results =
        frontend.call(SHORTCUTS, "CreateSession", &(path("make"), path(session), APP, Options::new())).unwrap();
    assert_eq!(made.0, 0);
    let one = |id: &str, description: &'static str, keys: &'static str| {
        (id.to_owned(), Options::from([("description", description.into()), ("preferred_trigger", keys.into())]))
    };
    let all = vec![one("quick", "Quick Access", "CTRL+SHIFT+space"), one("lock", "Lock", "CTRL+SHIFT+F8")];
    frontend.asks(SHORTCUTS, "BindShortcuts", (path("bind"), path(session), all, "", Options::new()))
}

/// The ids of the shortcuts and the keys of each, as the app is told.
fn told(results: &HashMap<String, OwnedValue>) -> Vec<(String, String)> {
    type All = Vec<(String, HashMap<String, OwnedValue>)>;
    let all = All::try_from(results["shortcuts"].try_clone().unwrap()).unwrap();
    all.into_iter().map(|(id, about)| (id, text(&about, "trigger_description"))).collect()
}

#[test]
fn return_accepts_the_shortcuts_only_once_the_user_has_gone_to_them() {
    let (stage, frontend) = open();
    let bound = binds(&frontend, "one");
    wait(&stage, true);
    // It can have been meant for the app that was in front.
    keys(&stage, &[ENTER]);
    wait(&stage, true);
    assert!(!bound.is_finished());
    keys(&stage, &[TAB, ENTER]);
    wait(&stage, false);
    assert_eq!(bound.join().unwrap().0, 0);
}

#[test]
fn return_accepts_the_shortcuts_after_recording_modified_return() {
    let (stage, frontend) = open();
    let bound = binds(&frontend, "one");
    wait(&stage, true);
    keys(&stage, &[TAB]);
    chord(&stage, &[CTRL, SHIFT, ENTER]);
    wait(&stage, true);
    assert!(!bound.is_finished());
    keys(&stage, &[ENTER]);
    wait(&stage, false);
    let (result, results) = bound.join().unwrap();
    assert_eq!(result, 0);
    assert_eq!(told(&results)[0].1, "Ctrl+Shift+Enter");
}

#[test]
fn a_shortcut_is_bound_after_a_yes_fires_and_is_over_with_its_session() {
    let (stage, frontend) = open();
    let mut signals = frontend.signals();
    let (tells, heard): (_, Receiver<(String, String, bool)>) = channel();
    std::thread::spawn(move || {
        while let Some(Ok(signal)) = block_on(signals.next()) {
            let name = signal.header().member().unwrap().to_string();
            let Ok((_, id, _, about)) = deserialized(&signal) else { continue };
            if tells.send((name, id, about.contains_key("activation_token"))).is_err() {
                return;
            }
        }
    });
    let next = || heard.recv_timeout(Duration::from_secs(20)).unwrap();
    let is_quiet = || heard.recv_timeout(Duration::from_millis(500)).is_err();

    let bound = binds(&frontend, "one");
    wait(&stage, true);
    golden!("portal", "shortcuts", stage.desk.capture(1));
    keys(&stage, &[ESCAPE]);
    assert_eq!(bound.join().unwrap().0, 1);
    wait(&stage, false);
    chord(&stage, &[CTRL, SHIFT, SPACE]);
    assert!(is_quiet(), "the user has said no");
    frontend.close("one", "Session");

    // The user has other keys for the second.
    let bound = binds(&frontend, "two");
    wait(&stage, true);
    keys(&stage, &[TAB, TAB]);
    chord(&stage, &[CTRL, SHIFT, F9]);
    stage.settle();
    keys(&stage, &[TAB, TAB, ENTER]);
    let (result, results) = bound.join().unwrap();
    assert_eq!(result, 0);
    let wanted = [("quick", "Ctrl+Shift+Space"), ("lock", "Ctrl+Shift+F9")];
    let wanted = wanted.map(|(id, keys)| (id.to_owned(), keys.to_owned()));
    assert_eq!(told(&results), wanted);
    wait(&stage, false);
    for (code, id) in [(SPACE, "quick"), (F9, "lock")] {
        chord(&stage, &[CTRL, SHIFT, code]);
        assert_eq!(next(), ("Activated".into(), id.into(), true));
        assert_eq!(next(), ("Deactivated".into(), id.into(), false));
    }
    let listed = (path("list"), path("two"));
    assert_eq!(told(&frontend.call::<Results>(SHORTCUTS, "ListShortcuts", &listed).unwrap().1), wanted);

    frontend.close("two", "Session");
    std::thread::sleep(Duration::from_millis(200));
    chord(&stage, &[CTRL, SHIFT, SPACE]);
    assert!(is_quiet(), "the session is over");

    // The user has said what they are, and is not asked again.
    assert_eq!(told(&binds(&frontend, "three").join().unwrap().1), wanted);
    chord(&stage, &[CTRL, SHIFT, F9]);
    assert_eq!(next().1, "lock");
}

type Fired = (OwnedObjectPath, String, u64, HashMap<String, OwnedValue>);

fn deserialized(signal: &Message) -> zbus::Result<Fired> {
    signal.body().deserialize()
}

/// Its id, what it is, its options, and which is on at first.
type Choice = (&'static str, &'static str, Vec<(&'static str, &'static str)>, &'static str);

#[test]
fn an_app_is_let_in_and_can_add_another_after_a_yes() {
    let (stage, frontend) = open();
    let asks = |request: &str| {
        let choices: Vec<Choice> = vec![("always", "Always", vec![], "false")];
        let options = Options::from([("grant_label", "Turn On".into()), ("choices", choices.into())]);
        let body = (path(request), APP, "", "Use the Camera?", "It can see you.", "", options);
        frontend.asks(ACCESS, "AccessDialog", body)
    };
    let said = asks("one");
    wait(&stage, true);
    golden!("portal", "access", stage.desk.capture(1));
    // The box, then the two buttons.
    keys(&stage, &[TAB, SPACE, TAB, TAB, ENTER]);
    let (result, results) = said.join().unwrap();
    let choices = Vec::<(String, String)>::try_from(results["choices"].try_clone().unwrap()).unwrap();
    assert_eq!((result, choices), (0, vec![("always".into(), "true".into())]));
    wait(&stage, false);
    let said = asks("two");
    wait(&stage, true);
    keys(&stage, &[TAB, TAB, ENTER]);
    assert_eq!(said.join().unwrap().0, 1);
    wait(&stage, false);

    let picture = std::fs::read(root().join("tests/desk/cast/icon.svg")).unwrap();
    let icon = Value::new(("bytes", Value::new(picture)));
    let body = (path("three"), APP, "", "Notes", icon, Options::new());
    let said = frontend.asks(LAUNCHER, "PrepareInstall", body);
    wait(&stage, true);
    golden!("portal", "launcher", stage.desk.capture(1));
    // An S at the end of the name, which is where the dialog begins.
    keys(&stage, &[31, ENTER]);
    let (result, results) = said.join().unwrap();
    assert_eq!((result, text(&results, "name")), (0, "Notess".into()));
    assert!(results.contains_key("icon"));
}

/// Who shows notifications, and what it was given.
struct Notes(std::sync::mpsc::Sender<(String, String, Vec<String>)>);

#[interface(name = "org.freedesktop.Notifications")]
impl Notes {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    fn notify(
        &self,
        _app_name: String,
        _replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        _expires: i32,
    ) -> u32 {
        assert_eq!(text(&hints, "desktop-entry"), APP);
        self.0.send((summary, body, actions)).unwrap();
        7
    }

    fn close_notification(&self, _id: u32) {}
}

#[test]
fn an_app_hears_what_is_done_with_its_notification() {
    let desk = Desk::start(&["320x240"]);
    let frontend = Frontend::start(&desk);
    let (tells, shown) = channel();
    block_on(async {
        frontend.bus.object_server().at("/org/freedesktop/Notifications", Notes(tells)).await.unwrap();
        frontend.bus.request_name("org.freedesktop.Notifications").await.unwrap();
    });
    let button = Options::from([("label", "Answer".into()), ("action", "answer".into())]);
    let said = Options::from([
        ("title", "Kai calls".into()),
        ("body", "2 < 3".into()),
        ("buttons", vec![button].into()),
        ("default-action", "show".into()),
    ]);
    let added = frontend.call::<()>(NOTIFICATION, "AddNotification", &(APP, "call", said));
    assert!(added.is_ok(), "{added:?}, and the shell was asked: {:?}", shown.try_recv());
    let (title, body, actions) = shown.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!((&*title, &*body), ("Kai calls", "2 &lt; 3"));
    let key = actions.chunks(2).find(|action| action[1] == "Answer").unwrap()[0].clone();

    let mut signals = frontend.signals();
    let press = (7_u32, key);
    let presses = frontend.bus.emit_signal(
        None::<&str>,
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "ActionInvoked",
        &press,
    );
    block_on(presses).unwrap();
    let signal = block_on(signals.next()).unwrap().unwrap();
    assert_eq!(signal.header().member().unwrap().as_str(), "ActionInvoked");
    let (app, id, action, _) = signal.body().deserialize::<(String, String, String, Vec<OwnedValue>)>().unwrap();
    assert_eq!([&*app, &*id, &*action], [APP, "call", "answer"]);
}

#[test]
fn the_frontend_is_told_of_every_interface_that_there_is() {
    let desk = Desk::start(&["320x240"]);
    let frontend = Frontend::start(&desk);
    let there = async {
        let proxy = IntrospectableProxy::builder(&frontend.bus).destination(BACKEND)?.path(PATH)?.build().await?;
        zbus::Result::Ok(proxy.introspect().await?)
    };
    let there = block_on(there).unwrap();
    let names = there.split("<interface name=\"").skip(1).map(|rest| rest.split('"').next().unwrap());
    let mut names: Vec<_> = names.filter(|name| name.starts_with("org.freedesktop.impl.portal.")).collect();
    names.sort_unstable();
    let folder = root().join("packaging/xdg-desktop-portal");
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    let (portal, routes) = (read("dwerg.portal"), read("dwerg-portals.conf"));
    let listed = portal.lines().find_map(|line| line.strip_prefix("Interfaces=")).unwrap();
    assert_eq!(listed.split_terminator(';').collect::<Vec<_>>(), names);
    let routed: Vec<_> = routes.lines().filter_map(|line| line.strip_suffix("=dwerg")).collect();
    assert_eq!(routed, names);
}
