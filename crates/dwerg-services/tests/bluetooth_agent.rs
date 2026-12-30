//! What a device that pairs by itself asks the user, with a BlueZ of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod players;
mod user;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_io::block_on;
use dwerg_services::{
    agents::{self, About, Answer, Event, Kind, Request},
    bluetooth_agent,
    machine::bluetooth::Wants,
};
use futures_lite::future::or;
use players::Bus;
use user::soon;
use zbus::{
    Connection, Message, interface,
    message::Header,
    zvariant::{DynamicType, OwnedObjectPath},
};

const PHONE: &str = "/org/bluez/hci0/dev_00_11_22_33_44_55";
/// Longer than any answer of a test takes.
const LONG: Duration = Duration::from_secs(15);

type Who = Arc<Mutex<Option<(String, OwnedObjectPath)>>>;

struct Manager(Sender<String>, Who);

#[interface(name = "org.bluez.AgentManager1")]
impl Manager {
    fn register_agent(&self, path: OwnedObjectPath, can: &str, #[zbus(header)] header: Header<'_>) {
        *self.1.lock().unwrap() = Some((header.sender().unwrap().to_string(), path));
        self.0.try_send(format!("agent {can}")).unwrap();
    }

    fn request_default_agent(&self, _path: OwnedObjectPath) {
        self.0.try_send("default".into()).unwrap();
    }
}

struct Phone {
    asked: Sender<String>,
    trusted: bool,
    paired: bool,
}

#[interface(name = "org.bluez.Device1")]
impl Phone {
    #[zbus(property)]
    fn alias(&self) -> &str {
        "Phone"
    }

    #[zbus(property)]
    fn paired(&self) -> bool {
        self.paired
    }

    #[zbus(property)]
    fn trusted(&self) -> bool {
        self.trusted
    }

    #[zbus(property)]
    fn set_trusted(&mut self, trusted: bool) {
        self.trusted = trusted;
        self.asked.try_send(format!("trusted {trusted}")).unwrap();
    }

    /// The phone has begun, so there is nothing to cancel from here.
    fn cancel_pairing(&self) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::Failed("it does not exist".into()))
    }

    fn disconnect(&self) {
        self.asked.try_send("disconnect".into()).unwrap();
    }
}

struct Bluez {
    bus: Connection,
    asked: Receiver<String>,
    agent: Who,
}

impl Bluez {
    async fn start(bus: Connection) -> Self {
        let (asks, asked) = async_channel::unbounded();
        let agent = Who::default();
        bus.object_server().at("/org/bluez", Manager(asks.clone(), agent.clone())).await.unwrap();
        bus.object_server().at(PHONE, Phone { asked: asks, trusted: false, paired: false }).await.unwrap();
        bus.request_name("org.bluez").await.unwrap();
        Self { bus, asked, agent }
    }

    async fn asked(&self) -> String {
        soon("something for BlueZ", self.asked.recv()).await.unwrap()
    }

    /// Asks the agent as BlueZ does, and gives its answer or the name of its error.
    async fn asks(&self, method: &str, body: impl serde::Serialize + DynamicType) -> Result<Message, String> {
        let (who, path) = self.agent.lock().unwrap().clone().unwrap();
        let answer = self.bus.call_method(Some(&*who), &path, Some("org.bluez.Agent1"), method, &body).await;
        answer.map_err(|error| match error {
            zbus::Error::MethodError(name, ..) => name.to_string(),
            error => panic!("{error}"),
        })
    }
}

fn phone() -> OwnedObjectPath {
    PHONE.try_into().unwrap()
}

const REJECTED: &str = "org.bluez.Error.Rejected";
const CANCELED: &str = "org.bluez.Error.Canceled";

struct Shell(Receiver<Event>);

impl Shell {
    async fn asked(&self) -> Request {
        match soon("a question", self.0.recv()).await.unwrap() {
            Event::Asked(request) => *request,
            event => panic!("{event:?}"),
        }
    }

    async fn withdrawn(&self) -> u64 {
        match soon("the end of a question", self.0.recv()).await.unwrap() {
            Event::Withdrawn(id) => id,
            event => panic!("{event:?}"),
        }
    }
}

fn says(code: &str) -> Answer {
    Answer { values: vec![code.to_owned().into()], ..Answer::default() }
}

fn wants(request: &Request) -> Wants {
    assert_eq!(request.question.kind, Kind::Pairing);
    match request.question.about.clone().unwrap() {
        About::Pairing { device, wants } => {
            assert_eq!(device, "Phone");
            wants
        }
        about => panic!("{about:?}"),
    }
}

/// Runs a test beside the agent, which waits this long for an answer.
fn with(patience: Duration, test: impl AsyncFnOnce(&Bluez, &Shell)) {
    let bus = Bus::start();
    block_on(async {
        let own = bus.connect().await;
        let (asker, events) = agents::channel();
        let bluez = Bluez::start(bus.connect().await).await;
        let agent = async {
            bluetooth_agent::serve(&own, &asker, patience).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            assert_eq!(bluez.asked().await, "agent KeyboardDisplay");
            assert_eq!(bluez.asked().await, "default");
            test(&bluez, &Shell(events)).await;
        };
        or(test, agent).await;
    });
}

/// What BlueZ hears, while the user does something.
async fn both<T>(asks: impl Future<Output = T>, user: impl Future<Output = ()>) -> T {
    futures_lite::future::zip(asks, user).await.0
}

#[test]
fn each_request_goes_to_the_user_and_the_answer_back() {
    with(LONG, async |bluez, shell| {
        let pin = both(bluez.asks("RequestPinCode", phone()), async {
            let request = shell.asked().await;
            assert_eq!((wants(&request), request.question.fields.len()), (Wants::Pin, 1));
            request.answer(says("a1b2"));
        });
        assert_eq!(pin.await.unwrap().body().deserialize::<String>().unwrap(), "a1b2");

        let number = both(bluez.asks("RequestPasskey", phone()), async {
            let request = shell.asked().await;
            assert_eq!(wants(&request), Wants::Number);
            let first = request.id;
            request.answer(says("12 34"));
            // It is asked for again in its place.
            let request = shell.asked().await;
            assert_eq!((request.question.replaces, request.question.note.is_some()), (Some(first), true));
            request.answer(says("004321"));
        });
        assert_eq!(number.await.unwrap().body().deserialize::<u32>().unwrap(), 4321);

        let same = both(bluez.asks("RequestConfirmation", (phone(), 1234_u32)), async {
            let request = shell.asked().await;
            assert_eq!(wants(&request), Wants::Confirm("001234".into()));
            assert!(request.question.message.contains("001234"));
            request.answer(Answer::default());
        });
        same.await.unwrap();

        let may = both(bluez.asks("RequestAuthorization", phone()), async {
            let request = shell.asked().await;
            assert_eq!(wants(&request), Wants::Allow);
            request.answer(Answer::default());
        });
        may.await.unwrap();

        let service = (phone(), "0000110b-0000-1000-8000-00805f9b34fb");
        let uses = both(bluez.asks("AuthorizeService", service), async {
            let request = shell.asked().await;
            let about = About::Service { device: "Phone".into(), service: "sound and calls" };
            assert_eq!(request.question.about, Some(about));
            request.answer(Answer { checks: vec![true], ..Answer::default() });
        });
        uses.await.unwrap();
        assert_eq!(bluez.asked().await, "trusted true");
    });
}

#[test]
fn a_no_is_a_no_for_each_request() {
    with(LONG, async |bluez, shell| {
        let no = async || drop(shell.asked().await);
        let error = |answer: Result<Message, String>| answer.unwrap_err();
        assert_eq!(error(both(bluez.asks("RequestPinCode", phone()), no()).await), REJECTED);
        assert_eq!(error(both(bluez.asks("RequestPasskey", phone()), no()).await), REJECTED);
        assert_eq!(error(both(bluez.asks("RequestConfirmation", (phone(), 1_u32)), no()).await), REJECTED);
        assert_eq!(error(both(bluez.asks("RequestAuthorization", phone()), no()).await), REJECTED);
        assert_eq!(error(both(bluez.asks("AuthorizeService", (phone(), "1124")), no()).await), REJECTED);
    });
}

#[test]
fn a_request_that_nobody_answers_is_cancelled() {
    with(Duration::from_millis(50), async |bluez, shell| {
        let late = async || {
            // It is still open when its time is over.
            let request = shell.asked().await;
            assert_eq!(shell.withdrawn().await, request.id);
        };
        let error = |answer: Result<Message, String>| answer.unwrap_err();
        assert_eq!(error(both(bluez.asks("RequestPinCode", phone()), late()).await), CANCELED);
        assert_eq!(error(both(bluez.asks("RequestPasskey", phone()), late()).await), CANCELED);
        assert_eq!(error(both(bluez.asks("RequestConfirmation", (phone(), 1_u32)), late()).await), CANCELED);
        assert_eq!(error(both(bluez.asks("RequestAuthorization", phone()), late()).await), CANCELED);
        assert_eq!(error(both(bluez.asks("AuthorizeService", (phone(), "1124")), late()).await), CANCELED);
        bluez.asks("DisplayPinCode", (phone(), "1234")).await.unwrap();
        late().await;
        bluez.asks("DisplayPasskey", (phone(), 1234_u32, 0_u16)).await.unwrap();
        late().await;
        assert!(bluez.asked.is_empty(), "to look away ends no pairing");
    });
}

#[test]
fn bluez_takes_back_what_it_asks() {
    with(LONG, async |bluez, shell| {
        let answer = both(bluez.asks("RequestConfirmation", (phone(), 1_u32)), async {
            let request = shell.asked().await;
            bluez.asks("Cancel", ()).await.unwrap();
            assert_eq!(shell.withdrawn().await, request.id);
        });
        assert_eq!(answer.await.unwrap_err(), CANCELED);
    });
}

#[test]
fn a_code_is_shown_until_the_device_is_paired_or_the_user_ends_it() {
    with(LONG, async |bluez, shell| {
        let shown = |typed| Wants::Type { code: "001234".into(), typed };
        bluez.asks("DisplayPasskey", (phone(), 1234_u32, 0_u16)).await.unwrap();
        let first = shell.asked().await;
        assert_eq!((wants(&first), first.question.cancel.as_deref()), (shown(0), None));
        bluez.asks("DisplayPasskey", (phone(), 1234_u32, 1_u16)).await.unwrap();
        let second = shell.asked().await;
        assert_eq!((wants(&second), second.question.replaces), (shown(1), Some(first.id)));
        assert_eq!(shell.withdrawn().await, first.id);

        let object = bluez.bus.object_server().interface::<_, Phone>(PHONE).await.unwrap();
        object.get_mut().await.paired = true;
        // The agent may only just begin to listen for this.
        let says = async {
            loop {
                object.get().await.paired_changed(object.signal_emitter()).await.unwrap();
                async_io::Timer::after(Duration::from_millis(50)).await;
            }
        };
        assert_eq!(or(shell.withdrawn(), says).await, second.id);

        // A new pairing must still be pending when the user cancels it.
        object.get_mut().await.paired = false;
        bluez.asks("DisplayPinCode", (phone(), "4711")).await.unwrap();
        let third = shell.asked().await;
        assert_eq!(wants(&third), Wants::Type { code: "4711".into(), typed: 0 });
        third.answer(Answer::default());
        assert_eq!(bluez.asked().await, "disconnect");
    });
}

#[test]
fn only_bluez_may_ask() {
    let bus = Bus::start();
    block_on(async {
        let own = bus.connect().await;
        let (asker, events) = agents::channel();
        let bluez = Bluez::start(bus.connect().await).await;
        let other = bus.connect().await;
        let agent = async {
            bluetooth_agent::serve(&own, &asker, LONG).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            bluez.asked().await;
            let (who, path) = bluez.agent.lock().unwrap().clone().unwrap();
            let phone = phone();
            let asks = other.call_method(Some(&*who), &path, Some("org.bluez.Agent1"), "RequestPinCode", &phone);
            assert!(asks.await.is_err());
            assert!(events.is_empty(), "the user is not asked");
        };
        or(test, agent).await;
    });
}
