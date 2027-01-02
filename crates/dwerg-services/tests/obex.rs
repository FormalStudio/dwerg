//! Files over Bluetooth, with an obexd of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod players;
mod user;

use std::{collections::HashMap, fs, path::PathBuf, sync::LazyLock, time::Duration};

use async_channel::{Receiver, Sender};
use async_io::{Timer, block_on};
use dwerg_services::{
    agents::{self, About, Answer, Event, Kind, Request},
    obex::{self, Progress, Target, Transfer, TransferError, Way},
};
use futures_lite::future::{or, zip};
use players::Bus;
use user::{User, soon};
use zbus::{
    Connection, interface,
    message::Header,
    object_server::InterfaceRef,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

const ROOT: &str = "/org/bluez/obex";
const SESSION: &str = "/org/bluez/obex/client/session0";
const SENT: &str = "/org/bluez/obex/client/session0/transfer0";
const FROM: &str = "/org/bluez/obex/server/session1";
const ADDRESS: &str = "00:11:22:33:44:55";

fn path(path: &str) -> OwnedObjectPath {
    path.try_into().unwrap()
}

/// A transfer, which does nothing by itself.
struct Moves {
    asked: Sender<String>,
    status: &'static str,
    done: u64,
    name: &'static str,
    session: &'static str,
}

#[interface(name = "org.bluez.obex.Transfer1")]
impl Moves {
    fn cancel(&self) {
        self.asked.try_send("cancel".into()).unwrap();
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        self.status
    }

    #[zbus(property)]
    fn transferred(&self) -> u64 {
        self.done
    }

    #[zbus(property)]
    fn size(&self) -> u64 {
        1000
    }

    #[zbus(property)]
    fn name(&self) -> &str {
        self.name
    }

    #[zbus(property)]
    fn session(&self) -> ObjectPath<'_> {
        self.session.try_into().unwrap()
    }
}

struct Session;

#[interface(name = "org.bluez.obex.Session1")]
impl Session {
    #[zbus(property)]
    fn destination(&self) -> &str {
        ADDRESS
    }
}

struct Pushes(Sender<String>);

#[interface(name = "org.bluez.obex.ObjectPush1")]
impl Pushes {
    async fn send_file(
        &self,
        file: &str,
        #[zbus(connection)] bus: &Connection,
    ) -> (OwnedObjectPath, HashMap<String, OwnedValue>) {
        let moves = Moves { asked: self.0.clone(), status: "queued", done: 0, name: "", session: SESSION };
        bus.object_server().remove::<Moves, _>(SENT).await.ok();
        bus.object_server().at(SENT, moves).await.unwrap();
        self.0.try_send(format!("send {}", file.rsplit('/').next().unwrap())).unwrap();
        (path(SENT), HashMap::new())
    }
}

struct Client {
    asked: Sender<String>,
    is_near: bool,
    /// A session is there only once this says so.
    late: Option<Receiver<()>>,
}

#[interface(name = "org.bluez.obex.Client1")]
impl Client {
    async fn create_session(
        &self,
        to: &str,
        options: HashMap<String, OwnedValue>,
        #[zbus(connection)] bus: &Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let target = <&str>::try_from(&options["Target"]).unwrap();
        self.asked.try_send(format!("session {target} {to}")).unwrap();
        if !self.is_near {
            return Err(zbus::fdo::Error::Failed("Unable to find service record".into()));
        }
        if let Some(late) = &self.late {
            late.recv().await.unwrap();
        }
        bus.object_server().at(SESSION, Pushes(self.asked.clone())).await.unwrap();
        Ok(path(SESSION))
    }

    fn remove_session(&self, _session: OwnedObjectPath) {
        self.asked.try_send("end".into()).unwrap();
    }
}

struct Manager(Sender<String>);

#[interface(name = "org.bluez.obex.AgentManager1")]
impl Manager {
    fn register_agent(&self, path: OwnedObjectPath, #[zbus(header)] header: Header<'_>) {
        self.0.try_send(format!("{} {path}", header.sender().unwrap())).unwrap();
    }
}

/// The phone, as BlueZ knows it.
struct Phone;

#[interface(name = "org.bluez.Device1")]
impl Phone {
    #[zbus(property)]
    fn address(&self) -> &str {
        ADDRESS
    }

    #[zbus(property)]
    fn alias(&self) -> &str {
        "Phone"
    }
}

struct Obexd {
    bus: Connection,
    asks: Sender<String>,
    asked: Receiver<String>,
}

impl Obexd {
    async fn start(bus: Connection, is_near: bool) -> Self {
        Self::with(bus, is_near, None).await
    }

    async fn with(bus: Connection, is_near: bool, late: Option<Receiver<()>>) -> Self {
        let (asks, asked) = async_channel::unbounded();
        let server = bus.object_server();
        server.at(ROOT, Client { asked: asks.clone(), is_near, late }).await.unwrap();
        server.at(ROOT, Manager(asks.clone())).await.unwrap();
        server.at(FROM, Session).await.unwrap();
        bus.request_name("org.bluez.obex").await.unwrap();
        Self { bus, asks, asked }
    }

    async fn asked(&self) -> String {
        soon("something for obexd", self.asked.recv()).await.unwrap()
    }

    async fn at(&self, path: &str) -> InterfaceRef<Moves> {
        self.bus.object_server().interface::<_, Moves>(path).await.unwrap()
    }

    /// So many bytes of a file are there.
    async fn moves(&self, path: &str, done: u64) {
        let of = self.at(path).await;
        of.get_mut().await.done = done;
        of.get().await.transferred_changed(of.signal_emitter()).await.unwrap();
    }

    async fn is(&self, path: &str, status: &'static str) {
        let of = self.at(path).await;
        of.get_mut().await.status = status;
        of.get().await.status_changed(of.signal_emitter()).await.unwrap();
    }

    /// A file comes, and the answer is where it is to go.
    async fn comes(&self, agent: &str, at: &str, name: &'static str) -> Result<PathBuf, String> {
        let moves = Moves { asked: self.asks.clone(), status: "queued", done: 0, name, session: FROM };
        self.bus.object_server().at(at, moves).await.unwrap();
        let (who, agent) = agent.split_once(' ').unwrap();
        let interface = Some("org.bluez.obex.Agent1");
        let said = self.bus.call_method(Some(who), agent, interface, "AuthorizePush", &path(at)).await;
        match said {
            Ok(said) => Ok(said.body().deserialize::<String>().unwrap().into()),
            Err(zbus::Error::MethodError(name, ..)) => Err(name.to_string()),
            Err(error) => panic!("{error}"),
        }
    }
}

fn target() -> &'static Target {
    static TO: LazyLock<Target> = LazyLock::new(|| Target { address: ADDRESS.into(), name: "Phone".into() });
    &TO
}

/// Two files to send, of 1000 bytes each.
fn files(bus: &Bus) -> Vec<PathBuf> {
    let made = ["one.txt", "two.txt"].map(|name| bus.folder.path().join(name));
    made.iter().for_each(|file| fs::write(file, [b'x'; 1000]).unwrap());
    made.into()
}

#[test]
fn files_are_sent_one_after_the_other_and_it_is_said_how_far_they_are() {
    let bus = Bus::start();
    let files = files(&bus);
    block_on(async {
        let (own, user) = (bus.connect().await, User::start(bus.connect().await).await);
        let obexd = Obexd::start(bus.connect().await, true).await;
        let mut told = Vec::<Transfer>::new();
        let sends = obex::send(&own, target(), &files, |transfer| told.push(transfer));
        let test = async {
            assert_eq!(obexd.asked().await, format!("session opp {ADDRESS}"));
            let shown = user.shown().await;
            assert_eq!((&*shown.title, &*shown.body), ("Sending to Phone", "Connecting"));
            assert_eq!((shown.progress, shown.buttons), (Some(0), vec!["cancel".into(), "Cancel".into()]));
            assert_eq!(obexd.asked().await, "send one.txt");
            // It is not said more than once a second.
            Timer::after(Duration::from_millis(1100)).await;
            obexd.is(SENT, "active").await;
            obexd.moves(SENT, 500).await;
            let shown = user.shown().await;
            assert_eq!((shown.id, &*shown.body, shown.progress), (1, "one.txt", Some(25)));
            obexd.is(SENT, "complete").await;
            assert_eq!(obexd.asked().await, "send two.txt");
            obexd.is(SENT, "complete").await;
            let shown = user.until(|shown| shown.progress.is_none()).await;
            assert_eq!((shown.id, &*shown.title, &*shown.body), (1, "Sent to Phone", "2 files"));
            assert_eq!(obexd.asked().await, "end");
        };
        zip(async { sends.await.unwrap() }, test).await;
        let ways = told.iter().all(|it| it.way == Way::Out && it.device == "Phone" && it.id.as_str() == SENT);
        assert!(ways, "{told:?}");
        assert!(told.iter().any(|it| it.file == "one.txt" && it.progress == Progress::Runs(500, Some(1000))));
        let done: Vec<_> =
            told.iter().filter(|it| matches!(it.progress, Progress::Done(_))).map(|it| &*it.file).collect();
        assert_eq!(done, ["one.txt", "two.txt"]);
    });
}

#[test]
fn a_file_that_is_not_sent_says_why() {
    let bus = Bus::start();
    let files = files(&bus);
    block_on(async {
        let (own, user) = (bus.connect().await, User::start(bus.connect().await).await);
        let nothing = [bus.folder.path().join("nothing")];
        assert_eq!(obex::send(&own, target(), &nothing, |_| ()).await, Err(TransferError::NotAFile));
        assert_eq!(obex::send(&own, target(), &[], |_| ()).await, Err(TransferError::NotAFile));
        assert!(user.is_quiet());
        assert_eq!(obex::send(&own, target(), &files, |_| ()).await, Err(TransferError::NoService));
        let shown = user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.title, "Not Sent to Phone");

        let far = Obexd::start(bus.connect().await, false).await;
        assert_eq!(obex::send(&own, target(), &files, |_| ()).await, Err(TransferError::Unreachable));
        assert_eq!(user.until(|shown| shown.progress.is_none()).await.title, "Not Sent to Phone");
        far.bus.release_name("org.bluez.obex").await.unwrap();

        let obexd = Obexd::start(bus.connect().await, true).await;
        let stops = async {
            while obexd.asked().await != "send one.txt" {}
            obexd.is(SENT, "error").await;
        };
        let sends = obex::send(&own, target(), &files, |_| ());
        assert_eq!(zip(sends, stops).await.0, Err(TransferError::Stopped));
        assert_eq!(user.until(|shown| shown.progress.is_none()).await.title, "Not Sent to Phone");
    });
}

#[test]
fn the_user_ends_what_is_sent_and_so_does_whoever_lets_go_of_it() {
    let bus = Bus::start();
    let files = files(&bus);
    block_on(async {
        let (own, user) = (bus.connect().await, User::start(bus.connect().await).await);
        let obexd = Obexd::start(bus.connect().await, true).await;
        let presses = async {
            while obexd.asked().await != "send one.txt" {}
            user.press(1, "cancel").await;
            assert_eq!(obexd.asked().await, "cancel");
            assert_eq!(obexd.asked().await, "end");
            let away = user.until(|shown| shown.title.is_empty()).await;
            assert_eq!(away.id, 1);
        };
        let sends = obex::send(&own, target(), &files, |_| ());
        assert_eq!(zip(sends, presses).await.0, Err(TransferError::Cancelled));

        obexd.bus.object_server().remove::<Pushes, _>(SESSION).await.unwrap();
        let begun = async {
            while obexd.asked().await != "send one.txt" {}
            Err(TransferError::NotSaved)
        };
        assert_eq!(or(obex::send(&own, target(), &files, |_| ()), begun).await, Err(TransferError::NotSaved));
        assert_eq!(obexd.asked().await, "end");
        assert_eq!(user.until(|shown| shown.title.is_empty()).await.id, 2);
    });
}

#[test]
fn a_session_that_comes_after_the_user_has_ended_it_is_ended_too() {
    let bus = Bus::start();
    let files = files(&bus);
    block_on(async {
        let (own, user) = (bus.connect().await, User::start(bus.connect().await).await);
        let (opens, late) = async_channel::unbounded();
        let obexd = Obexd::with(bus.connect().await, true, Some(late)).await;
        let begun = async || assert_eq!(obexd.asked().await, format!("session opp {ADDRESS}"));
        let presses = async {
            begun().await;
            let shown = user.shown().await;
            user.press(shown.id, "cancel").await;
        };
        let sends = obex::send(&own, target(), &files, |_| ());
        assert_eq!(zip(sends, presses).await.0, Err(TransferError::Cancelled));
        assert_eq!(user.until(|shown| shown.title.is_empty()).await.id, 1, "nobody waits for obexd to see that");
        assert!(obexd.asked.is_empty());
        opens.try_send(()).unwrap();
        assert_eq!(obexd.asked().await, "end");

        // The same where whoever sends lets go of it.
        obexd.bus.object_server().remove::<Pushes, _>(SESSION).await.unwrap();
        let lets_go = async {
            begun().await;
            Err(TransferError::NotSaved)
        };
        assert_eq!(or(obex::send(&own, target(), &files, |_| ()), lets_go).await, Err(TransferError::NotSaved));
        opens.try_send(()).unwrap();
        assert_eq!(obexd.asked().await, "end");
    });
}

struct Shell(Receiver<Event>);

impl Shell {
    async fn asked(&self) -> Request {
        loop {
            match soon("a question", self.0.recv()).await.unwrap() {
                Event::Asked(request) => return *request,
                Event::Withdrawn(_) | Event::Received(_) => {}
            }
        }
    }

    /// The end of a file.
    async fn ended(&self) -> Transfer {
        loop {
            if let Event::Received(transfer) = soon("the end of a file", self.0.recv()).await.unwrap()
                && !matches!(transfer.progress, Progress::Runs(..))
            {
                return transfer;
            }
        }
    }
}

/// Runs a test beside what receives files, and gives it the folder that they go to.
fn receiving(test: impl AsyncFnOnce(&Obexd, &str, &User, &Shell, PathBuf)) {
    let bus = Bus::start();
    let folder = bus.folder.path().join("Downloads");
    block_on(async {
        let (own, user) = (bus.connect().await, User::start(bus.connect().await).await);
        let (asker, events) = agents::channel();
        let obexd = Obexd::start(bus.connect().await, true).await;
        let bluez = bus.connect().await;
        bluez.object_server().at("/", zbus::fdo::ObjectManager).await.unwrap();
        bluez.object_server().at("/org/bluez/hci0/dev_00_11_22_33_44_55", Phone).await.unwrap();
        bluez.request_name("org.bluez").await.unwrap();
        let receives = async {
            obex::receive(&own, &own, &asker, folder.clone()).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            let agent = obexd.asked().await;
            test(&obexd, &agent, &user, &Shell(events), folder.clone()).await;
        };
        or(test, receives).await;
    });
}

const COMES: [&str; 3] = [
    "/org/bluez/obex/server/session1/transfer1",
    "/org/bluez/obex/server/session1/transfer2",
    "/org/bluez/obex/server/session1/transfer3",
];

#[test]
fn a_file_that_the_user_takes_is_in_their_downloads() {
    receiving(async |obexd, agent, user, shell, folder| {
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Photo.jpg"), "the user's own").unwrap();
        let takes = async {
            let request = shell.asked().await;
            assert_eq!(request.question.kind, Kind::Receive);
            let (device, file) = ("Phone".into(), "Photo.jpg".into());
            let about = About::File { device, file, size: Some(1000), more: 0, code: None };
            assert_eq!(request.question.about, Some(about));
            request.answer(Answer { checks: vec![true], ..Answer::default() });
        };
        let part = zip(obexd.comes(agent, COMES[0], "../Photo.jpg"), takes).await.0.unwrap();
        assert_eq!(part, folder.join(".Photo.jpg.part"));
        fs::write(&part, "from the phone").unwrap();
        assert_eq!(user.shown().await.title, "Receiving from Phone");
        obexd.is(COMES[0], "complete").await;
        let shown = user.until(|shown| shown.progress.is_none()).await;
        assert_eq!((&*shown.title, &*shown.body), ("Received from Phone", "Photo (2).jpg"));
        let there = folder.join("Photo (2).jpg");
        let ended = shell.ended().await;
        assert_eq!((ended.way, ended.progress), (Way::In, Progress::Done(there.clone())));
        assert_eq!(fs::read_to_string(&there).unwrap(), "from the phone");
        assert_eq!(fs::read_to_string(folder.join("Photo.jpg")).unwrap(), "the user's own");
        assert!(!part.exists());
        user.press(shown.id, "show").await;
        assert!(user.asked().await.ends_with("/Downloads/Photo%20(2).jpg"));

        // The user takes all of this session, and one that is not finished leaves nothing.
        let part = obexd.comes(agent, COMES[1], "Film.mp4").await.unwrap();
        assert!(part.exists());
        obexd.is(COMES[1], "error").await;
        assert_eq!(shell.ended().await.progress, Progress::Failed(TransferError::Stopped));
        assert!(!part.exists() && !folder.join("Film.mp4").exists());
        assert_eq!(user.until(|shown| shown.progress.is_none()).await.title, "Not Received from Phone");

        obexd.comes(agent, COMES[2], "Song.mp3").await.unwrap();
        let shown = user.shown().await;
        user.press(shown.id, "cancel").await;
        assert_eq!(obexd.asked().await, "cancel");
        assert_eq!(shell.ended().await.progress, Progress::Failed(TransferError::Cancelled));
    });
}

#[test]
fn a_file_that_the_user_does_not_take_goes_nowhere() {
    receiving(async |obexd, agent, user, shell, folder| {
        let rejected = Err("org.bluez.obex.Error.Rejected".to_owned());
        let no = async { drop(shell.asked().await) };
        assert_eq!(zip(obexd.comes(agent, COMES[0], "Photo.jpg"), no).await.0, rejected);
        // obexd takes it back while the user is asked.
        let taken_back = async {
            let _request = shell.asked().await;
            let (who, path) = agent.split_once(' ').unwrap();
            obexd.bus.call_method(Some(who), path, Some("org.bluez.obex.Agent1"), "Cancel", &()).await.unwrap();
            Timer::after(Duration::from_millis(100)).await;
        };
        assert_eq!(zip(obexd.comes(agent, COMES[1], "Photo.jpg"), taken_back).await.0, rejected);
        assert!(user.is_quiet() && !folder.exists());
    });
}
