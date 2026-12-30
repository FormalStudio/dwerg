//! Notifications on a bus of the test's own, sent as apps do by both interfaces.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use async_io::{Timer, block_on};
use dwerg_services::{
    asked::{self, Asks},
    notices::{Act, BUTTONS, Button, End, Event, Id, Notice, Notices, Picture, Urgency},
};
use futures_lite::{StreamExt, future};
use zbus::{
    Connection, MatchRule, MessageStream,
    connection::Builder,
    fdo::DBusProxy,
    interface,
    message::Type,
    zvariant::{OwnedValue, Value},
};

struct Bus {
    daemon: Child,
    address: String,
    _folder: tempfile::TempDir,
}

impl Bus {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("bus").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut daemon = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self { daemon, address, _folder: folder }
    }

    fn builder(&self) -> Builder<'static> {
        Builder::address(&*self.address).unwrap()
    }

    async fn connect(&self) -> Connection {
        self.builder().build().await.unwrap()
    }

    /// Has Dwerg serve until `test` is done.
    fn serve<T>(&self, test: impl AsyncFnOnce(Arc<Notices>, Heard) -> T) -> T {
        block_on(async {
            let (tells, hears) = async_channel::unbounded();
            let (gives, given) = async_channel::bounded(1);
            let serves = async {
                let hear = |event| tells.try_send(event).unwrap();
                let there = |notices| gives.try_send(notices).unwrap();
                Notices::serve_on(self.builder(), self.connect().await, hear, there).await.unwrap();
                panic!("the bus is gone");
            };
            let late = async {
                Timer::after(Duration::from_secs(30)).await;
                panic!("it did not come to that");
            };
            let test = async { test(given.recv().await.unwrap(), Heard(hears)).await };
            future::or(test, future::or(serves, late)).await
        })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().unwrap();
        self.daemon.wait().unwrap();
    }
}

struct Heard(async_channel::Receiver<Event>);

impl Heard {
    async fn shown(&self) -> Notice {
        match self.0.recv().await.unwrap() {
            Event::Shown(notice) => *notice,
            Event::Gone(id) => panic!("{id:?} is gone"),
        }
    }

    async fn gone(&self) -> Id {
        match self.0.recv().await.unwrap() {
            Event::Gone(id) => id,
            Event::Shown(notice) => panic!("{:?} is there", notice.id),
        }
    }
}

type Hints<'a> = HashMap<&'a str, Value<'a>>;

async fn send(from: &Connection, title: &str, actions: &[&str], hints: Hints<'_>) -> u32 {
    let said = ("Boats", 0_u32, "", title, "<b>Two</b> of them", actions, hints, -1_i32);
    let name = "org.freedesktop.Notifications";
    let path = "/org/freedesktop/Notifications";
    from.call_method(Some(name), path, Some(name), "Notify", &said).await.unwrap().body().deserialize().unwrap()
}

async fn gtk(from: &Connection, method: &str, said: &(impl serde::Serialize + zbus::zvariant::DynamicType)) -> bool {
    let name = "org.gtk.Notifications";
    from.call_method(Some(name), "/org/gtk/Notifications", Some(name), method, said).await.is_ok()
}

#[test]
fn a_notice_of_any_program_is_read_and_answered() {
    let bus = Bus::start();
    bus.serve(async |notices, heard| {
        let app = bus.connect().await;
        let rule = MatchRule::builder().msg_type(Type::Signal).interface("org.freedesktop.Notifications").unwrap();
        let mut signals = MessageStream::for_match_rule(rule.build(), &app, None).await.unwrap();
        let hints = HashMap::from([
            ("urgency", Value::from(2_u8)),
            ("desktop-entry", "org.example.Boats".into()),
            ("transient", true.into()),
            ("value", 40_i32.into()),
            ("category", "call.incoming".into()),
            ("image-path", "file:///tmp/boat.png".into()),
        ]);
        let number = send(&app, "Boats in", &["default", "Open", "later", "Later"], hints).await;
        let notice = heard.shown().await;
        assert_eq!(notice.id, Id::Number(number));
        assert_eq!((notice.app.as_deref(), &*notice.app_name), (Some("org.example.Boats"), "Boats"));
        assert_eq!((&*notice.title, &*notice.body), ("Boats in", "Two of them"));
        assert_eq!((notice.urgency, notice.is_passing, notice.stays), (Urgency::Critical, true, false));
        assert_eq!((notice.progress, notice.is_call), (Some(0.4), true));
        assert!(matches!(&notice.picture, Some(Picture::File(file)) if file.ends_with("boat.png")));
        assert_eq!(notice.buttons.iter().map(|button| &*button.label).collect::<Vec<_>>(), ["Later"]);
        assert_eq!(notice.opens, Some(Act::Key("default".into())));

        notices.act(&notice, &notice.buttons[0].act, Some("token")).await;
        let mut told = Vec::new();
        while told.len() < 3 {
            let message = signals.next().await.unwrap().unwrap();
            let (of, what) = match message.body().deserialize::<(u32, String)>() {
                Ok(said) => said,
                Err(_) => message.body().deserialize::<(u32, u32)>().map(|(of, why)| (of, why.to_string())).unwrap(),
            };
            assert_eq!(of, number);
            told.push((message.header().member().unwrap().to_string(), what));
        }
        let wanted = [("ActivationToken", "token"), ("ActionInvoked", "later"), ("NotificationClosed", "2")];
        assert_eq!(told, wanted.map(|(member, what)| (member.to_owned(), what.to_owned())));
    });
}

#[test]
fn a_picture_is_a_square_of_the_size_that_is_wanted() {
    let red = |count| [200, 20, 30, 255].repeat(count);
    let pixels = |width, height, rgba: Vec<u8>| Picture::Pixels { width, height, rgba: rgba.into() };
    assert_eq!(pixels(6, 3, red(18)).square(2), Some(red(4)));
    assert_eq!(pixels(6, 3, red(3)).square(2), None);
    assert_eq!(pixels(0, 0, Vec::new()).square(2), None);
    let icon = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/research/gnome/shots/banner-dark-1.png");
    let bytes = std::fs::read(icon).unwrap();
    let of_file = Picture::File(std::path::Path::new(icon).into()).square(4).unwrap();
    assert_eq!((of_file.len(), Picture::Bytes(bytes.into()).square(4)), (64, Some(of_file)));
    let others = [
        Picture::Icon("mail".into()),
        Picture::Bytes(b"none"[..].into()),
        Picture::File(std::path::Path::new("/dev").into()),
    ];
    assert!(others.iter().all(|picture| picture.square(4).is_none()));
}

#[test]
fn a_notice_whose_buttons_nobody_hears_goes_with_who_sent_it_and_the_others_stay() {
    let bus = Bus::start();
    bus.serve(async |_, heard| {
        let (first, second) = (bus.connect().await, bus.connect().await);
        send(&first, "plain", &[], Hints::new()).await;
        let button = send(&first, "with a button", &["later", "Later"], Hints::new()).await;
        let press = send(&first, "with a press", &["default", ""], Hints::new()).await;
        send(&second, "of another", &["later", "Later"], Hints::new()).await;
        for _ in 0..4 {
            heard.shown().await;
        }
        first.close().await.unwrap();
        let mut gone = [heard.gone().await, heard.gone().await];
        gone.sort_by_key(|id| if let Id::Number(number) = id { *number } else { 0 });
        assert_eq!(gone, [Id::Number(button), Id::Number(press)]);
        // Nothing else came before this one.
        send(&second, "last", &[], Hints::new()).await;
        assert_eq!(&*heard.shown().await.title, "last");
    });
}

#[test]
fn what_a_sender_takes_back_is_gone() {
    let bus = Bus::start();
    bus.serve(async |notices, heard| {
        let app = bus.connect().await;
        let name = "org.freedesktop.Notifications";
        let number = send(&app, "one", &[], Hints::new()).await;
        let notice = heard.shown().await;
        let path = "/org/freedesktop/Notifications";
        app.call_method(Some(name), path, Some(name), "CloseNotification", &(number,)).await.unwrap();
        assert_eq!(heard.gone().await, notice.id);
        // Ending it once more is no mistake.
        notices.end(&notice.id, End::Dismissed).await;
    });
}

/// What an app sends for the server to keep has a size that one of its notices can need.
#[test]
fn what_is_kept_of_a_notice_is_small() {
    let bus = Bus::start();
    bus.serve(async |_, heard| {
        let app = bus.connect().await;
        let long = "a".repeat(100_000);
        let hints = HashMap::from([("desktop-entry", Value::from(&*long)), ("image-path", format!("/{long}").into())]);
        let actions: Vec<_> = (0..8).flat_map(|_| ["key", "Label"]).collect();
        send(&app, "one", &actions, hints).await;
        let notice = heard.shown().await;
        assert_eq!((notice.app.is_none(), notice.picture.is_none(), notice.buttons.len()), (true, true, BUTTONS));

        let button = |action: &str, target: &str| {
            HashMap::from([
                ("label", Value::from("Answer")),
                ("action", format!("app.{action}").into()),
                ("target", target.to_owned().into()),
            ])
        };
        let mut buttons = vec![button("answer", &long), button(&long, "ana")];
        buttons.extend((0..8).map(|_| button("answer", "ana")));
        let said = HashMap::from([
            ("default-action", Value::from("app.open")),
            ("default-action-target", (&*long).into()),
            ("buttons", buttons.into()),
        ]);
        assert!(!gtk(&app, "AddNotification", &("org.example.Mail", &*long, said.clone())).await, "a name of 100 KB");
        assert!(gtk(&app, "AddNotification", &("org.example.Mail", "ana", said)).await);
        let notice = heard.shown().await;
        assert_eq!(notice.opens, Some(Act::Action(None)), "without what it is for the action would do something else");
        let answers = |button: &Button| {
            matches!(&button.act, Act::Action(Some((name, Some(target))))
                if &**name == "answer" && target.downcast_ref::<&str>().is_ok_and(|target| target == "ana"))
        };
        assert!(notice.buttons.len() == BUTTONS && notice.buttons.iter().all(answers));
    });
}

/// An app that GLib has made one of the bus.
struct App(Sender<(String, Vec<OwnedValue>, HashMap<String, OwnedValue>)>);

#[interface(name = "org.freedesktop.Application")]
impl App {
    fn activate(&self, platform: HashMap<String, OwnedValue>) {
        self.0.send(("".into(), Vec::new(), platform)).unwrap();
    }

    fn activate_action(&self, name: String, with: Vec<OwnedValue>, platform: HashMap<String, OwnedValue>) {
        self.0.send((name, with, platform)).unwrap();
    }
}

#[test]
fn a_notice_of_a_gtk_app_stays_without_it_and_a_press_reaches_it() {
    let bus = Bus::start();
    bus.serve(async |notices, heard| {
        let app = bus.connect().await;
        let button = HashMap::from([
            ("label", Value::from("Answer")),
            ("action", "app.answer".into()),
            ("target", "ana".into()),
        ]);
        let bad = HashMap::from([("label", Value::from("Bad")), ("action", "win.close".into())]);
        let said = HashMap::from([
            ("title", Value::from("Ana")),
            ("body", "1 < 2 &amp; so on".into()),
            ("priority", "high".into()),
            ("buttons", vec![button, bad].into()),
            ("icon", ("themed", Value::from(vec!["mail-unread", "mail"])).into()),
        ]);
        assert!(gtk(&app, "AddNotification", &("org.example.Mail-App", "ana", said.clone())).await);
        assert!(!gtk(&app, "AddNotification", &("no id", "ana", said)).await, "nobody could be told of a press");
        app.close().await.unwrap();

        let notice = heard.shown().await;
        assert_eq!(notice.id, Id::Named("org.example.Mail-App".into(), "ana".into()));
        assert_eq!(format!("{:?}", notice.id), "one of org.example.Mail-App");
        assert_eq!((&*notice.title, &*notice.body), ("Ana", "1 < 2 &amp; so on"), "this one has no markup");
        assert_eq!(notice.urgency, Urgency::High);
        assert!(matches!(&notice.picture, Some(Picture::Icon(name)) if &**name == "mail-unread"));
        assert_eq!(notice.buttons.len(), 1, "an action of a window can not be reached");

        let (tells, told): (_, Receiver<_>) = channel();
        let builder = bus.builder().name("org.example.Mail-App").unwrap();
        let _there = builder.serve_at("/org/example/Mail_App", App(tells)).unwrap().build().await.unwrap();
        notices.act(&notice, &notice.buttons[0].act, Some("token")).await;
        let (name, with, platform) = told.recv().unwrap();
        assert_eq!(name, "answer");
        assert_eq!(with[0].downcast_ref::<&str>().unwrap(), "ana");
        assert_eq!(platform["activation-token"].downcast_ref::<&str>().unwrap(), "token");
        notices.act(&notice, notice.opens.as_ref().unwrap(), None).await;
        let (name, _, platform) = told.recv().unwrap();
        assert_eq!((&*name, platform.len()), ("", 0), "without an action the app is only opened");

        let other = bus.connect().await;
        assert!(gtk(&other, "RemoveNotification", &("org.example.Mail-App", "ana")).await);
        assert_eq!(heard.gone().await, notice.id);
    });
}

#[test]
fn a_name_stays_with_who_has_it_and_then_stays_here() {
    const NAMES: [&str; 3] = ["org.freedesktop.Notifications", "org.gtk.Notifications", asked::NAME];
    let bus = Bus::start();
    let before = block_on(bus.connect());
    for name in NAMES {
        // Even one that would let it go.
        block_on(before.request_name(name)).unwrap();
    }
    bus.serve(async |_, _| {
        let mut asks = Asks::start_on(bus.builder()).await.unwrap();
        let app = bus.connect().await;
        let names = DBusProxy::new(&app).await.unwrap();
        let first = before.unique_name().unwrap().clone();
        for name in NAMES {
            let owner = names.get_name_owner(name.try_into().unwrap()).await.unwrap();
            assert_eq!(owner, first, "{name} is taken from its owner");
        }
        before.close().await.unwrap();
        while names.name_has_owner(first.clone().into()).await.unwrap() {
            Timer::after(Duration::from_millis(5)).await;
        }
        for name in NAMES {
            let taken = app.request_name(name).await;
            assert!(matches!(taken, Err(zbus::Error::NameTaken)), "{name} can be taken from here");
        }
        let token = HashMap::from([("activation-token", Value::from("a-token"))]);
        let said = (asked::EMOJI_PICKER, Vec::<Value<'_>>::new(), token);
        let interface = Some("org.freedesktop.Application");
        let calls = app.call_method(Some(asked::NAME), asked::PATH, interface, "ActivateAction", &said);
        let (heard, answer) = future::zip(asks.next(), calls).await;
        let Ok(Some(asked::Request::Open(asked::Picker::Emoji, token))) = heard else { panic!("{heard:?}") };
        assert_eq!(token, "a-token");
        answer.unwrap();
        for why in [None, Some("no login screen")] {
            let said = (asked::SWITCH_USER, Vec::<Value<'_>>::new(), HashMap::<&str, Value<'_>>::new());
            let calls = app.call_method(Some(asked::NAME), asked::PATH, interface, "ActivateAction", &said);
            let gives = async {
                let Ok(Some(asked::Request::SwitchUser(answer))) = asks.next().await else { panic!("not heard") };
                answer.give(why.map_or(Ok(()), |why| Err(why.into()))).await;
            };
            let (answer, ()) = future::zip(calls, gives).await;
            let failed = answer.err().map(|error| error.to_string());
            assert_eq!(failed.is_some_and(|error| error.contains("no login screen")), why.is_some());
        }
    });
}
