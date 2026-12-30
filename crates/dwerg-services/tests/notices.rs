//! Notifications on a bus of the test's own, sent as apps do by both interfaces.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::{BTreeSet, HashMap},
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
    live::{Change, Progress, Source},
    notices::{Act, BUTTONS, Button, End, Event, Id, Notice, Notices, Picture, Urgency},
};
use futures_lite::{StreamExt, future};
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    connection::Builder,
    fdo::DBusProxy,
    interface,
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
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
            Event::Unheard(id) => panic!("nobody hears {id:?}"),
        }
    }

    async fn gone(&self) -> Id {
        match self.0.recv().await.unwrap() {
            Event::Gone(id) => id,
            Event::Shown(notice) => panic!("{:?} is there", notice.id),
            Event::Unheard(id) => panic!("nobody hears {id:?}"),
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

async fn replace(from: &Connection, id: u32, hints: Hints<'_>) -> zbus::Result<u32> {
    let said = ("Boats", id, "", "Crossing", "", Vec::<&str>::new(), hints, 0_i32);
    let name = "org.freedesktop.Notifications";
    let path = "/org/freedesktop/Notifications";
    from.call_method(Some(name), path, Some(name), "Notify", &said).await?.body().deserialize()
}

async fn withdraw(from: &Connection, id: u32) {
    let name = "org.freedesktop.Notifications";
    let path = "/org/freedesktop/Notifications";
    from.call_method(Some(name), path, Some(name), "CloseNotification", &(id,)).await.unwrap();
}

#[test]
fn reserved_numbers_stay_bounded_even_after_close() {
    let bus = Bus::start();
    bus.serve(async |_, _heard| {
        let mut apps = Vec::new();
        for n in 0..4 {
            let app = bus.connect().await;
            for id in (6 + n * 64..70 + n * 64).rev() {
                assert_eq!(replace(&app, id, Hints::new()).await.unwrap(), id);
                withdraw(&app, id).await;
            }
            assert_eq!(replace(&app, 600 + n, Hints::new()).await.unwrap(), n + 1);
            apps.push(app);
        }
        let other = bus.connect().await;
        assert_eq!(replace(&other, 261, Hints::new()).await.unwrap(), 261);
        assert_eq!(replace(&other, u32::MAX, Hints::new()).await.unwrap(), 5);
        assert_eq!(replace(&other, 0, Hints::new()).await.unwrap(), 262);
        assert_eq!(replace(&other, u32::MAX, Hints::new()).await.unwrap(), u32::MAX);
    });
}

#[test]
fn running_records_leave_room_for_ordinary_messages() {
    let bus = Bus::start();
    bus.serve(async |_, _heard| {
        let task = || Hints::from([("x-dwerg-live", "task".into())]);
        let mut apps = Vec::new();
        for count in [64, 64, 64, 64, 32] {
            let app = bus.connect().await;
            let first = replace(&app, 0, task()).await.unwrap();
            for _ in 1..count {
                replace(&app, 0, task()).await.unwrap();
            }
            // Extra work becomes an ordinary message, so a helper may withdraw it.
            let extra = replace(&app, 0, task()).await.unwrap();
            let other = bus.connect().await;
            withdraw(&other, extra).await;
            assert_eq!(replace(&other, extra, Hints::new()).await.unwrap(), extra);
            assert_eq!(replace(&app, first, task()).await.unwrap(), first);
            withdraw(&other, first).await;
            assert_ne!(replace(&other, first, Hints::new()).await.unwrap(), first);
            withdraw(&app, first).await;
            replace(&app, 0, task()).await.unwrap();
            apps.push(app);
        }
        assert_ne!(replace(&bus.connect().await, 0, Hints::new()).await.unwrap(), 0);
    });
}

#[test]
fn all_records_together_have_a_limit() {
    let bus = Bus::start();
    bus.serve(async |_, heard| {
        let mut first = Vec::new();
        let mut apps = Vec::new();
        for _ in 0..2 {
            let app = bus.connect().await;
            for i in 0..512 {
                let id = replace(&app, 0, Hints::new()).await.unwrap();
                assert_eq!(heard.shown().await.id, Id::Number(id));
                if i == 0 {
                    first.push(id);
                }
            }
            apps.push(app);
        }
        let more = replace(&apps[1], 0, Hints::new()).await.unwrap();
        assert_eq!(heard.gone().await, Id::Number(first[1]));
        assert_eq!(heard.shown().await.id, Id::Number(more));
        let other = bus.connect().await;
        let id = replace(&other, 0, Hints::new()).await.unwrap();
        assert_eq!(heard.gone().await, Id::Number(first[0]));
        assert_eq!(heard.shown().await.id, Id::Number(id));
    });
}

#[test]
fn only_the_owner_can_replace_by_number_or_tag() {
    let bus = Bus::start();
    bus.serve(async |_, _heard| {
        let (app, other) = (bus.connect().await, bus.connect().await);
        let tag = || Hints::from([("x-canonical-private-synchronous", "volume".into())]);
        let id = replace(&app, 0, tag()).await.unwrap();
        let by_tag = replace(&other, 0, tag()).await.unwrap();
        let by_number = replace(&other, id, Hints::new()).await.unwrap();
        assert_ne!(id, by_tag);
        assert_ne!(id, by_number);
        assert_eq!(replace(&app, 0, tag()).await.unwrap(), id);
        assert_eq!(replace(&app, id, Hints::new()).await.unwrap(), id);
    });
}

#[test]
fn helpers_can_close_ordinary_and_finished_messages() {
    let bus = Bus::start();
    bus.serve(async |_, heard| {
        let (app, other) = (bus.connect().await, bus.connect().await);
        let plain = replace(&app, 0, Hints::new()).await.unwrap();
        let mut task = Hints::from([("x-dwerg-live", "task".into())]);
        let id = replace(&app, 0, task.clone()).await.unwrap();
        withdraw(&other, id).await;
        task.insert("x-dwerg-live-state", "done".into());
        assert_eq!(replace(&app, id, task).await.unwrap(), id);
        for number in [plain, id, id] {
            assert_eq!(heard.shown().await.id, Id::Number(number));
        }
        assert_ne!(replace(&other, id, Hints::new()).await.unwrap(), id);
        heard.shown().await;
        for number in [plain, id] {
            withdraw(&other, number).await;
        }
        let marker = replace(&other, 0, Hints::new()).await.unwrap();
        for number in [plain, id] {
            assert_eq!(heard.gone().await, Id::Number(number));
        }
        assert_eq!(heard.shown().await.id, Id::Number(marker));
    });
}

#[test]
fn helpers_can_close_after_notify_send_has_left() {
    let bus = Bus::start();
    bus.serve(async |_, heard| {
        let (app, helper) = (bus.connect().await, bus.connect().await);
        let id = replace(&app, 0, Hints::new()).await.unwrap();
        assert_eq!(heard.shown().await.id, Id::Number(id));
        let name = app.unique_name().unwrap().clone();
        app.close().await.unwrap();
        let names = DBusProxy::new(&helper).await.unwrap();
        while names.name_has_owner(name.clone().into()).await.unwrap() {
            Timer::after(Duration::from_millis(5)).await;
        }
        withdraw(&helper, id).await;
        replace(&helper, 0, Hints::new()).await.unwrap();
        assert_eq!(heard.gone().await, Id::Number(id));
    });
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
        notices.end(&notice.id, notice.turn, End::Dismissed).await;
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

#[test]
fn a_script_can_replace_before_the_departure_signal_is_read() {
    let bus = Bus::start();
    bus.serve(async |_, _heard| {
        // Keep follow on this thread paused. The object server answers on its own executor.
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    block_on(async {
                        let (app, next) = (bus.connect().await, bus.connect().await);
                        let id = replace(&app, 0, Hints::new()).await.unwrap();
                        let name = app.unique_name().unwrap().clone();
                        app.close().await.unwrap();
                        let names = DBusProxy::new(&next).await.unwrap();
                        while names.name_has_owner(name.clone().into()).await.unwrap() {
                            Timer::after(Duration::from_millis(5)).await;
                        }
                        assert_eq!(replace(&next, id, Hints::new()).await.unwrap(), id);
                    })
                })
                .join()
                .unwrap();
        });
    });
}

/// How long everybody may wait for an answer while a burst is worked off.
const BOUND: Duration = Duration::from_secs(10);

/// Has a burst reach the shell's server before that reads any of it, and then runs `test` while the server does.
fn burst<T: Send>(
    sends: impl AsyncFnOnce(&Bus) -> T + Send,
    test: impl AsyncFnOnce(&Bus, T, async_channel::Receiver<Change>),
) {
    let bus = Bus::start();
    block_on(async {
        let (tells, told) = async_channel::unbounded();
        let (gives, given) = async_channel::bounded(1);
        let live = |change, _| tells.try_send(change).unwrap();
        let serves = async {
            Notices::serve_live(Some(&bus.address), |_| {}, live, |server| gives.try_send(server).unwrap())
                .await
                .unwrap();
            panic!("the bus is gone");
        };
        let test = async {
            let _server = given.recv().await.unwrap();
            // What follows the signals runs on this thread, so it waits until the burst is there.
            let sends = || {
                let late = async {
                    Timer::after(BOUND).await;
                    panic!("the burst does not get onto the bus");
                };
                block_on(future::or(sends(&bus), late))
            };
            let sent = std::thread::scope(|scope| scope.spawn(sends).join().unwrap());
            let late = async {
                Timer::after(BOUND).await;
                panic!("the burst holds up the answers");
            };
            future::or(test(&bus, sent, told), late).await;
        };
        future::or(test, serves).await;
    });
}

/// 200 senders that each send a finished activity and leave without waiting for the answer, by their names.
async fn many_leave(bus: &Bus) -> BTreeSet<String> {
    let mut apps = Vec::new();
    for _ in 0..200 {
        apps.push(bus.connect().await);
    }
    let hints = Hints::from([("x-dwerg-live", "task".into()), ("x-dwerg-live-state", "done".into())]);
    let said = ("Boats", 0_u32, "", "Crossing", "", Vec::<&str>::new(), hints, 0_i32);
    let name = "org.freedesktop.Notifications";
    let call = Message::method_call("/org/freedesktop/Notifications", "Notify").unwrap();
    let call = call.interface(name).unwrap().destination(name).unwrap().build(&said).unwrap();
    for app in &apps {
        app.send(&call).await.unwrap();
    }
    let senders: BTreeSet<_> = apps.iter().map(|app| app.unique_name().unwrap().to_string()).collect();
    for app in apps {
        app.close().await.unwrap();
    }
    // The bus has told of each departure once none of them is on it.
    let last = bus.connect().await;
    let names = DBusProxy::new(&last).await.unwrap();
    while names.list_names().await.unwrap().iter().any(|name| senders.contains(name.as_str())) {
        Timer::after(Duration::from_millis(5)).await;
    }
    senders
}

#[test]
fn what_senders_say_that_leave_at_once_is_all_told() {
    burst(many_leave, async |_, senders, told| {
        // One that has left before the server has got to its call has nothing that its departure could end.
        let (mut shown, mut left) = (BTreeSet::new(), BTreeSet::new());
        while shown.len() < senders.len() {
            match told.recv().await.unwrap() {
                Change::Set(activity) => {
                    assert!(shown.insert(activity.owner.clone()), "{} is there twice", activity.owner)
                }
                Change::Left(owner) => assert!(left.insert(owner.clone()), "{owner} leaves twice"),
                Change::Close(source) => panic!("{source:?} is taken back"),
            }
        }
        assert_eq!((senders.len(), &shown), (200, &senders));
    });
}

#[test]
fn a_burst_of_launcher_updates_ends_with_the_last_and_the_departure() {
    let sends = async |bus: &Bus| {
        let app = bus.connect().await;
        let sender = app.unique_name().unwrap().to_string();
        for done in 1..=200 {
            let progress = Value::from(f64::from(done) / 200.);
            let said = (
                "application://files.desktop",
                Hints::from([("progress", progress), ("progress-visible", true.into())]),
            );
            let interface = "com.canonical.Unity.LauncherEntry";
            app.emit_signal(None::<()>, "/launcher", interface, "Update", &said).await.unwrap();
        }
        // The bus has passed on all of them once it answers this.
        DBusProxy::new(&app).await.unwrap().get_id().await.unwrap();
        app.close().await.unwrap();
        sender
    };
    burst(sends, async |_, sender, told| {
        let mut last = 0.;
        loop {
            match told.recv().await.unwrap() {
                Change::Set(activity) => {
                    assert!(matches!(activity.source, Source::Launcher(..)));
                    let Progress::Fraction(now) = activity.progress else { panic!("{:?}", activity.progress) };
                    assert!(now > last, "{now} comes after {last}");
                    last = now;
                }
                Change::Left(owner) if owner == sender => break,
                Change::Left(_) => {}
                Change::Close(source) => panic!("{source:?} is taken back"),
            }
        }
        assert_eq!(last, 1.);
    });
}

#[test]
fn others_get_their_answers_during_a_burst() {
    burst(many_leave, async |bus, _senders, _told| {
        let (app, files, lock) = (bus.connect().await, bus.connect().await, bus.connect().await);
        let notice = async { assert_ne!(replace(&app, 0, Hints::new()).await.unwrap(), 0) };
        let job = async {
            let (name, interface) = ("org.kde.JobViewServer", "org.kde.JobViewServerV2");
            let said = ("files", 0_i32, Hints::new());
            let job = files.call_method(Some(name), "/JobViewServer", Some(interface), "requestView", &said).await;
            let job: OwnedObjectPath = job.unwrap().body().deserialize().unwrap();
            let said = (0_u32, "", Hints::new());
            files.call_method(Some(name), &job, Some("org.kde.JobViewV3"), "terminate", &said).await.unwrap();
        };
        let rows = async {
            let (name, interface) = ("org.freedesktop.Notifications", "org.dwerg.Live");
            lock.call_method(Some(name), "/org/dwerg/Live", Some(interface), "Rows", &()).await.unwrap();
        };
        future::zip(notice, future::zip(job, rows)).await;
    });
}
