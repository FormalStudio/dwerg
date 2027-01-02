//! AirDrop and Quick Share, with a PolyDrop of the test's own.
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

mod players;
mod polydrop;
mod user;

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    fs,
    io::{ErrorKind, Read},
    os::unix::{fs::symlink, net::UnixStream},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_io::{Timer, block_on};
use dwerg_services::{
    agents::{self, About, Answer, Asker, Event, Kind, Request},
    nearby::{self, Change, Now, Order, Ordered, Orders, Protocol, Seen, Sharing},
};
use futures_lite::future::{or, zip};
use players::Bus;
use polydrop::{File, Installed, Mock, NAME, PolyDrop, installs, now};
use user::{User, soon};
use zbus::{
    Connection, MatchRule, Message, MessageStream, fdo, interface,
    message::Type,
    zvariant::{OwnedFd, OwnedValue},
};

/// What the shell hears.
struct Shell(Receiver<Event>);

impl Shell {
    async fn hears(&self) -> Event {
        soon("the shell", self.0.recv()).await.unwrap()
    }

    async fn asked(&self) -> Box<Request> {
        match self.hears().await {
            Event::Asked(request) => request,
            other => panic!("{other:?}"),
        }
    }

    async fn withdrawn(&self, request: &Request) {
        assert!(matches!(self.hears().await, Event::Withdrawn(id) if id == request.id));
    }
}

/// A logind that waits for whoever holds sleep up.
#[derive(Clone, Default)]
struct Logind(Arc<Mutex<Vec<UnixStream>>>);

#[interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn inhibit(&self, what: &str, _who: &str, _why: &str, mode: &str) -> OwnedFd {
        assert_eq!((what, mode), ("sleep", "delay"));
        let (theirs, ours) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        self.0.lock().unwrap().push(ours);
        std::os::fd::OwnedFd::from(theirs).into()
    }
}

impl Logind {
    /// Whether somebody holds sleep up now.
    fn is_held(&self) -> bool {
        let is_open =
            |mut held: &UnixStream| matches!(held.read(&mut [0]), Err(error) if error.kind() == ErrorKind::WouldBlock);
        self.0.lock().unwrap().iter().any(is_open)
    }

    async fn until(&self, is_held: bool) {
        let waits = async {
            while self.is_held() != is_held {
                Timer::after(Duration::from_millis(5)).await;
            }
        };
        soon("the word of who holds sleep up", waits).await;
    }

    async fn says(&self, bus: &Connection, sleeps: bool) {
        let (path, interface) = ("/org/freedesktop/login1", "org.freedesktop.login1.Manager");
        bus.emit_signal(None::<&str>, path, interface, "PrepareForSleep", &(sleeps,)).await.unwrap();
        // What another connection says after this comes after it for everybody.
        fdo::DBusProxy::new(bus).await.unwrap().get_id().await.unwrap();
    }
}

/// Hears all that is said on the bus.
struct Spy(MessageStream);

fn member(message: &Message) -> String {
    message.header().member().map(ToString::to_string).unwrap_or_default()
}

impl Spy {
    async fn new(bus: &Bus) -> Self {
        let spy = bus.connect().await;
        let heard = MessageStream::from(&spy);
        let all: [MatchRule<'_>; 0] = [];
        fdo::MonitoringProxy::new(&spy).await.unwrap().become_monitor(&all, 0).await.unwrap();
        Self(heard)
    }

    /// The next calls of this kind, as many as are wanted, once all of them are done. None of them may be refused. Nobody may
    /// start PolyDrop or call it by its name meanwhile.
    async fn answered(&mut self, method: &str, many: usize, is: impl Fn(&Message) -> bool) {
        let waits = async {
            let (mut open, mut done) = (Vec::new(), 0);
            while done < many {
                let message = futures_lite::StreamExt::next(&mut self.0).await.unwrap().unwrap();
                let header = message.header();
                if matches!(message.message_type(), Type::MethodReturn | Type::Error) {
                    let was = open.len();
                    let to = header.destination().map(ToString::to_string);
                    open.retain(|(from, serial)| *from != to || header.reply_serial() != Some(*serial));
                    done += was - open.len();
                    let is_mine = was > open.len();
                    assert!(!is_mine || message.message_type() == Type::MethodReturn, "{method} is refused");
                    continue;
                }
                let is_called = header.destination().is_some_and(|to| to.as_str() == NAME);
                let is_started = member(&message) == "StartServiceByName"
                    && message.body().deserialize::<(String, u32)>().unwrap().0 == NAME;
                assert!(!is_called && !is_started, "it is started by {}", member(&message));
                if member(&message) == method && open.len() + done < many && is(&message) {
                    open.push((header.sender().map(ToString::to_string), message.primary_header().serial_num()));
                }
            }
        };
        soon(method, waits).await;
    }
}

struct Scene {
    bus: Bus,
    polydrop: PolyDrop,
    user: User,
    shell: Shell,
    logind: Logind,
    machine: Connection,
    /// The one of who follows PolyDrop.
    own: Connection,
    orders: Orders,
    told: Receiver<Now>,
    /// What the user sees: the last that a test has taken in.
    seen: RefCell<Now>,
}

impl Scene {
    fn order(&self, order: Order) {
        self.orders.give(order, &self.seen.borrow());
    }

    /// Does something on other connections, all of which comes to who follows PolyDrop before that has a turn.
    fn at_once(&self, does: impl Future<Output = ()>) {
        block_on(async {
            does.await;
            fdo::DBusProxy::new(&self.own).await.unwrap().get_id().await.unwrap();
        });
    }

    fn locks(&self, is_locked: bool) {
        self.orders.locks(is_locked);
    }

    /// Gives each after the one before is done, while PolyDrop does not run. It is looked for anew after each, and the last
    /// of them says nothing that matters.
    async fn orders_in_turn(&self, spy: &mut Spy, orders: impl IntoIterator<Item = Order>) {
        for order in orders.into_iter().chain([Order::Hide(None); 2]) {
            self.order(order);
            spy.answered("ListActivatableNames", 1, |_| true).await;
        }
    }

    /// The question about the file that comes, and its notification once it is there.
    async fn receives(&self, polydrop: &PolyDrop, file: File, path: &str) -> u32 {
        self.receives_all(polydrop, file, &[path.to_owned()]).await
    }

    async fn receives_all(&self, polydrop: &PolyDrop, file: File, paths: &[String]) -> u32 {
        let id = file.id;
        polydrop.comes(file).await;
        self.shell.asked().await.answer(Answer::default());
        assert_eq!(polydrop.asked().await, format!("accept {id}"));
        polydrop.ends(id, "completed", "", paths).await;
        self.user.until(|shown| shown.title.starts_with("Received ")).await.id
    }

    /// Waits until PolyDrop is known in this way.
    async fn until(&self, what: &str, is: impl Fn(&Now) -> bool) -> Now {
        let waits = async {
            loop {
                let now = self.told.recv().await.unwrap();
                self.seen.replace(now.clone());
                if is(&now) {
                    return now;
                }
            }
        };
        soon(what, waits).await
    }

    async fn runs(&self) -> Sharing {
        self.polydrop.runs().await;
        match self.until("PolyDrop", |now| matches!(now, Now::Runs(_))).await {
            Now::Runs(sharing) => *sharing,
            other => panic!("{other:?}"),
        }
    }

    /// A file that the user takes.
    async fn takes(&self, file: File) {
        let id = file.id;
        self.polydrop.comes(file).await;
        self.shell.asked().await.answer(Answer::default());
        assert_eq!(self.polydrop.asked().await, format!("accept {id}"));
        assert_eq!(self.user.shown().await.title, "Receiving from Phone");
    }

    /// After everything that was said until now has come through.
    async fn settles(&self) {
        self.settles_with(&self.polydrop).await;
    }

    async fn settles_with(&self, polydrop: &PolyDrop) {
        // A device that comes and goes is the last thing that changes.
        polydrop.is(|mock| mock.name.push('.')).await;
        self.order(Order::Open);
        self.until("another name", |now| matches!(now, Now::Runs(sharing) if sharing.name.ends_with('.'))).await;
        polydrop.is(|mock| mock.name = "Desk".into()).await;
        self.order(Order::Open);
        self.until("its name", |now| matches!(now, Now::Runs(sharing) if sharing.name == "Desk")).await;
    }

    async fn starts(&self, installed: &Installed) {
        let starts = async {
            while !installed.is_started() {
                Timer::after(Duration::from_millis(5)).await;
            }
        };
        soon("its start", starts).await;
    }

    async fn is_quiet(&self) {
        self.settles().await;
        assert!(self.user.is_quiet() && self.shell.0.is_empty() && self.polydrop.is_quiet());
    }
}

fn scene(test: impl AsyncFnOnce(&Scene)) {
    block_on(async {
        let bus = Bus::start();
        let (own, user) = (bus.connect().await, User::start(bus.connect().await).await);
        let (logind, machine) = (Logind::default(), bus.connect().await);
        machine.object_server().at("/org/freedesktop/login1", logind.clone()).await.unwrap();
        machine.request_name("org.freedesktop.login1").await.unwrap();
        let (asker, events) = agents::channel();
        let ((orders, ordered), (tells, told)) = (nearby::orders(), async_channel::unbounded());
        let polydrop = PolyDrop::new(bus.connect().await).await;
        let (shell, seen) = (Shell(events), RefCell::default());
        let scene = Scene { bus, polydrop, user, shell, logind, machine, own: own.clone(), orders, told, seen };
        let follows = follows(&own, &asker, ordered, tells);
        or(test(&scene), follows).await;
    });
}

async fn follows(own: &Connection, asker: &Asker, orders: Ordered, tells: Sender<Now>) {
    nearby::follow(own, Some(own), asker, orders, tells).await.unwrap();
    panic!("the bus has gone");
}

#[test]
fn a_file_that_the_user_takes_is_followed_to_its_end_and_opened() {
    scene(async |scene| {
        scene.runs().await;
        let folder = scene.bus.folder.path();
        let there = folder.join("Photo.jpg");
        fs::write(&there, "from the phone").unwrap();
        scene.polydrop.comes(File::new("a")).await;
        let request = scene.shell.asked().await;
        let question = &request.question;
        assert_eq!(question.kind, Kind::Receive);
        assert_eq!(question.title, "Receive a File from \u{201c}Phone\u{201d}?");
        let code = Some("4831".into());
        let about = About::File { device: "Phone".into(), file: "Photo.jpg".into(), size: Some(1000), more: 0, code };
        assert_eq!(question.about, Some(about));
        assert_eq!((question.note.as_deref(), question.cancel.as_deref()), (None, Some("Decline")));
        assert!(question.timeout.is_some_and(|time| time <= Duration::from_secs(30)));
        request.answer(Answer::default());
        assert_eq!(scene.polydrop.asked().await, "accept a");

        let shown = scene.user.shown().await;
        assert_eq!((&*shown.title, shown.progress), ("Receiving from Phone", Some(0)));
        scene.polydrop.progress("another", 900).await;
        // It is told of often, and not each time shown.
        let moves = async {
            loop {
                scene.polydrop.progress("a", 500).await;
                Timer::after(Duration::from_millis(20)).await;
            }
        };
        assert_eq!(or(scene.user.until(|shown| shown.progress != Some(0)), moves).await.progress, Some(50));

        let paths = [there.to_str().unwrap().to_owned()];
        scene.polydrop.ends("a", "completed", "", &paths).await;
        let shown = scene.user.until(|shown| shown.progress.is_none() && !shown.title.is_empty()).await;
        assert_eq!((&*shown.title, &*shown.body), ("Received Photo.jpg", "From Phone"));
        assert_eq!(shown.buttons, ["default", "Open", "open", "Open", "show", "Show in Folder"]);
        scene.user.press(shown.id, "open").await;
        assert_eq!(scene.user.asked().await, format!("open {} token", fs::canonicalize(&there).unwrap().display()));
        scene.is_quiet().await;
    });
}

#[test]
fn several_files_are_one_question_and_are_opened_or_shown_in_their_folder() {
    scene(async |scene| {
        scene.runs().await;
        let paths = ["One.jpg", "Two.jpg"].map(|name| scene.bus.folder.path().join(name));
        for path in &paths {
            fs::write(path, "from the phone").unwrap();
        }
        let paths = paths.map(|path| path.to_str().unwrap().to_owned());
        let files = vec!["One.jpg".into(), "Two.jpg".into(), "Three.jpg".into()];
        let (protocol, code) = ("airdrop", None);
        scene.polydrop.comes(File { files, protocol, code, ..File::new("a") }).await;
        let request = scene.shell.asked().await;
        assert_eq!(request.question.title, "Receive 3 Files from \u{201c}Phone\u{201d}?");
        assert_eq!(request.question.note.as_deref(), Some("AirDrop does not verify this name"));
        assert!(
            matches!(&request.question.about, Some(About::File { file, more: 2, code: None, .. }) if file == "One.jpg")
        );
        request.answer(Answer::default());
        assert_eq!(scene.polydrop.asked().await, "accept a");
        scene.polydrop.ends("a", "completed", "", &paths).await;
        let shown = scene.user.until(|shown| shown.progress.is_none() && !shown.title.is_empty()).await;
        assert_eq!(shown.title, "Received 2 Files");
        assert_eq!(shown.buttons, ["default", "Show in Folder", "open", "Open", "show", "Show in Folder"]);
        scene.user.press(shown.id, "open").await;
        let [one, two] = paths.each_ref().map(|path| fs::canonicalize(path).unwrap().display().to_string());
        assert_eq!(scene.user.asked().await, format!("open {one} token"));
        assert_eq!(scene.user.asked().await, format!("open {two}"));

        let shown = scene.receives_all(&scene.polydrop, File::new("b"), &paths).await;
        scene.user.press(shown, "default").await;
        assert_eq!(scene.user.asked().await, format!("show file://{} file://{}", paths[0], paths[1]));
    });
}

#[test]
fn a_file_that_is_declined_here_or_answered_elsewhere_is_not_told_of() {
    scene(async |scene| {
        scene.runs().await;
        scene.polydrop.comes(File::new("a")).await;
        drop(scene.shell.asked().await);
        assert_eq!(scene.polydrop.asked().await, "reject a");

        scene.polydrop.comes(File::new("b")).await;
        let request = scene.shell.asked().await;
        scene.polydrop.ends("b", "declined", "", &[]).await;
        scene.shell.withdrawn(&request).await;
        scene.is_quiet().await;

        // Who takes it there sees here how far it is.
        scene.polydrop.comes(File::new("c")).await;
        let request = scene.shell.asked().await;
        scene.polydrop.is(|mock| mock.transfers[2].state = "transferring").await;
        scene.shell.withdrawn(&request).await;
        assert_eq!(scene.user.shown().await.title, "Receiving from Phone");
        assert!(scene.polydrop.is_quiet());
    });
}

#[test]
fn a_file_that_nobody_answers_is_not_asked_for_any_more_when_polydrop_declines_it() {
    scene(async |scene| {
        scene.runs().await;
        // PolyDrop has waited for most of its time already.
        scene.polydrop.comes(File { patience: 2, ..File::new("a") }).await;
        let request = scene.shell.asked().await;
        assert!(request.question.timeout.is_some_and(|time| time <= Duration::from_secs(2)));
        scene.shell.withdrawn(&request).await;
        scene.polydrop.ends("a", "expired", "Nobody answered.", &[]).await;
        // It is called for nothing that it does by itself.
        scene.is_quiet().await;
    });
}

#[test]
fn a_file_that_does_not_come_to_its_end_says_why() {
    scene(async |scene| {
        scene.runs().await;
        let ended = async || {
            let shown = scene.user.until(|shown| shown.progress.is_none() && !shown.title.is_empty()).await;
            assert_eq!(shown.title, "Not Received from Phone");
            shown.body
        };
        scene.takes(File::new("a")).await;
        scene.polydrop.ends("a", "failed", "The disk\nis full.", &[]).await;
        assert_eq!(ended().await, "The disk is full.");
        scene.takes(File::new("b")).await;
        scene.polydrop.ends("b", "cancelled", "", &[]).await;
        assert_eq!(ended().await, "The transfer was cancelled.");

        // Who ends it here knows that.
        scene.polydrop.comes(File::new("c")).await;
        scene.shell.asked().await.answer(Answer::default());
        assert_eq!(scene.polydrop.asked().await, "accept c");
        let shown = scene.user.shown().await;
        scene.user.press(shown.id, "cancel").await;
        assert_eq!(scene.polydrop.asked().await, "cancel c");
        assert_eq!(scene.user.until(|shown| shown.title.is_empty()).await.id, shown.id);
        scene.is_quiet().await;

        // What this computer sends is told of by the app that sends it.
        scene.polydrop.comes(File { comes: false, state: "transferring", ..File::new("d") }).await;
        scene.polydrop.ends("d", "failed", "The phone is gone.", &[]).await;
        scene.is_quiet().await;
    });
}

#[test]
fn a_service_that_ends_in_the_middle_leaves_no_question_and_no_progress() {
    scene(async |scene| {
        scene.runs().await;
        scene.takes(File::new("a")).await;
        scene.polydrop.comes(File::new("b")).await;
        let request = scene.shell.asked().await;
        scene.polydrop.bus.release_name(NAME).await.unwrap();
        scene.shell.withdrawn(&request).await;
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!((&*shown.title, &*shown.body), ("Not Received from Phone", "PolyDrop has stopped."));
        scene.until("its end", |now| *now == Now::Absent).await;
        assert!(scene.polydrop.is_quiet());
    });
}

#[test]
fn names_of_another_device_stay_in_their_line() {
    scene(async |scene| {
        scene.runs().await;
        let (device, file) = ("Ph\non\u{7}e\u{202e}", "a\r\nb".to_owned());
        scene.polydrop.comes(File { device: device.into(), files: vec![file], ..File::new("a") }).await;
        scene
            .polydrop
            .comes(File { device: "x".repeat(10_000), files: vec!["y".repeat(10_000) + ".jpg"], ..File::new("b") })
            .await;
        // Each is asked about by itself, and nobody says which comes first.
        let mut requests = [scene.shell.asked().await, scene.shell.asked().await];
        requests.sort_by_key(|request| request.question.message.len());
        for (request, ending) in requests.iter().zip(["b", ".jpg"]) {
            let question = &request.question;
            let Some(About::File { device, file, .. }) = &question.about else { panic!("{question:?}") };
            for (text, longest) in [(&question.title, 130), (&question.message, 232), (device, 101), (file, 203)] {
                assert!(!text.is_empty() && text.chars().count() <= longest, "{text}");
                assert!(!text.chars().any(|letter| letter.is_control() || letter == '\u{202e}'), "{text:?}");
            }
            assert!(file.ends_with(ending), "{file}");
        }
    });
}

#[test]
fn the_user_shows_the_computer_and_hides_it() {
    scene(async |scene| {
        let sharing = scene.runs().await;
        assert_eq!(Protocol::ALL.map(|one| sharing.of(one).seen), [Seen::Hidden; 2]);
        scene.order(Order::Show(None));
        assert_eq!(scene.polydrop.all().await, ["visible airdrop 600", "visible quickshare 600"]);
        let is_seen = |told: &Now| {
            let Now::Runs(sharing) = told else { return false };
            Protocol::ALL
                .into_iter()
                .all(|one| matches!(sharing.of(one).seen, Seen::Until(until) if until > now() + 590))
        };
        scene.until("both", is_seen).await;
        scene.order(Order::Hide(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.order(Order::Hide(None));
        scene.polydrop.is_hidden().await;

        scene.polydrop.is(|mock| mock.radio = "starting".into()).await;
        let starts = |now: &Now| matches!(now, Now::Runs(sharing) if sharing.airdrop.seen == Seen::Starting);
        scene.until("the start of the radio", starts).await;
        scene.polydrop.is(|mock| mock.radio = "The Wi-Fi card is busy.".into()).await;
        let fails = |now: &Now| matches!(now, Now::Runs(sharing) if sharing.airdrop.trouble.as_deref() == Some("The Wi-Fi card is busy."));
        scene.until("what the radio has", fails).await;

        scene.polydrop.is(|mock| mock.refuses = Some("Bluetooth is off.")).await;
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        let refused = |now: &Now| matches!(now, Now::Runs(sharing) if sharing.quick_share.trouble.as_deref() == Some("Bluetooth is off."));
        scene.until("PolyDrop's sentence", refused).await;

        // One that is off is left alone.
        scene.polydrop.is(|mock| (mock.is_on, mock.refuses) = ([false, true], None)).await;
        scene.order(Order::Show(None));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        scene.is_quiet().await;
    });
}

#[test]
fn the_lock_hides_the_computer_and_nobody_is_asked_until_it_ends() {
    scene(async |scene| {
        scene.runs().await;
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        // AirDrop may be on its way to be visible without a word of it.
        scene.locks(true);
        scene.polydrop.is_hidden().await;
        scene.order(Order::Show(None));
        scene.polydrop.comes(File::new("a")).await;
        assert_eq!(scene.polydrop.asked().await, "reject a");
        // Another program shows it again.
        let again = |mock: &mut Mock| mock.visibility.extend([("quickshare".to_owned(), now() + 600)]);
        scene.polydrop.is(again).await;
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.locks(false);
        scene.is_quiet().await;

        scene.polydrop.comes(File::new("b")).await;
        let request = scene.shell.asked().await;
        scene.locks(true);
        scene.shell.withdrawn(&request).await;
        request.answer(Answer::default());
        assert_eq!(scene.polydrop.all().await, ["reject b", "visible airdrop 0", "visible quickshare 0"]);
        scene.locks(false);
        scene.is_quiet().await;
    });
}

#[test]
fn a_file_that_is_on_its_way_at_the_lock_comes_first() {
    scene(async |scene| {
        scene.runs().await;
        scene.takes(File::new("a")).await;
        scene.locks(true);
        // Nothing comes by the other one.
        assert_eq!(scene.polydrop.asked().await, "visible airdrop 0");
        scene.polydrop.comes(File::new("b")).await;
        assert_eq!(scene.polydrop.asked().await, "reject b");
        scene.polydrop.ends("a", "completed", "", &["/files/Photo.jpg".into()]).await;
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.title, "Received Photo.jpg");
        assert!(scene.shell.0.is_empty());
    });
}

#[test]
fn a_service_that_starts_on_a_locked_screen_is_hidden_and_asks_nobody() {
    scene(async |scene| {
        scene.locks(true);
        scene.polydrop.is(|mock| mock.transfers.push(File::new("a"))).await;
        scene.runs().await;
        assert_eq!(scene.polydrop.all().await, ["reject a", "visible airdrop 0", "visible quickshare 0"]);
        assert!(scene.shell.0.is_empty());
    });
}

#[test]
fn sleep_waits_until_all_is_ended_and_hidden() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        scene.takes(File::new("a")).await;
        scene.polydrop.comes(File::new("b")).await;
        let request = scene.shell.asked().await;
        scene.logind.says(&scene.machine, true).await;
        scene.shell.withdrawn(&request).await;
        let asked = scene.polydrop.all().await;
        assert_eq!(asked, ["cancel a", "reject b", "visible airdrop 0", "visible quickshare 0"]);
        scene.logind.until(false).await;
        assert!(scene.user.is_quiet(), "nobody sees it before the machine is back");

        scene.logind.says(&scene.machine, false).await;
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.title, "Not Received from Phone");
        assert_eq!(shown.body, "It was cancelled because the computer went to sleep.");
        scene.logind.until(true).await;
        scene.is_quiet().await;
    });
}

#[test]
fn nobody_starts_it_until_the_user_looks_at_it() {
    let folder = tempfile::tempdir().unwrap();
    let installed = installs(folder.path());
    scene(async |scene| {
        assert_eq!(scene.until("that it rests", |_| true).await, Now::Rests);
        let mut spy = Spy::new(&scene.bus).await;
        scene.locks(true);
        scene.order(Order::Show(None));
        scene.locks(false);
        scene.orders_in_turn(&mut spy, [Order::Hide(None)]).await;
        for sleeps in [true, false] {
            scene.logind.says(&scene.machine, sleeps).await;
        }
        scene.orders_in_turn(&mut spy, [Order::Hide(Some(Protocol::AirDrop))]).await;
        assert!(!installed.is_started());
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        scene.starts(&installed).await;
        scene.runs().await;
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
    });
}

#[test]
fn what_the_user_wanted_before_sleep_is_not_done_after_it() {
    let folder = tempfile::tempdir().unwrap();
    let installed = installs(folder.path());
    scene(async |scene| {
        assert_eq!(scene.until("that it rests", |_| true).await, Now::Rests);
        scene.order(Order::Show(None));
        // It is on its way, and has no name yet.
        scene.starts(&installed).await;
        for sleeps in [true, false] {
            scene.logind.says(&scene.machine, sleeps).await;
        }
        scene.runs().await;
        scene.is_quiet().await;
    });
}

#[test]
fn without_it_nobody_is_called() {
    scene(async |scene| {
        assert_eq!(scene.until("that there is none", |_| true).await, Now::Absent);
        let mut spy = Spy::new(&scene.bus).await;
        scene.orders_in_turn(&mut spy, [Order::Open, Order::Show(None), Order::Hide(None)]).await;
        scene.locks(true);
        scene.locks(false);
        scene.orders_in_turn(&mut spy, []).await;
        assert!(scene.told.is_empty() && scene.shell.0.is_empty());
    });
}

/// Whoever has an answer in his hand when the screen is locked is too late, however long PolyDrop takes for anything.
#[test]
fn the_lock_comes_before_all_that_waits_for_an_answer() {
    scene(async |scene| {
        scene.runs().await;
        scene.polydrop.comes(File::new("a")).await;
        let request = scene.shell.asked().await;
        let hold = scene.polydrop.holds("read");
        scene.order(Order::Open);
        hold.has(1).await;
        // It is read once more as soon as the first time is over.
        scene.order(Order::Open);
        scene.locks(true);
        request.answer(Answer::default());
        // Who follows all of them has no turn before this is through, and who waits for the answer has.
        for bus in [&scene.own, &scene.polydrop.bus] {
            block_on(async { fdo::DBusProxy::new(bus).await.unwrap().get_id().await.unwrap() });
        }
        assert!(scene.polydrop.is_quiet(), "a file is taken on a locked screen");
        assert_eq!(scene.polydrop.all().await, ["reject a", "visible airdrop 0", "visible quickshare 0"]);
        assert_eq!(hold.many(), 1, "it has waited for PolyDrop");
        drop(hold);
        scene.locks(false);
        scene.settles().await;
        // It may have been answered before it was taken back.
        while let Ok(event) = scene.shell.0.try_recv() {
            assert!(matches!(event, Event::Withdrawn(id) if id == request.id));
        }
        scene.is_quiet().await;
    });
}

#[test]
fn sleep_cancels_and_hides_before_polydrop_can_be_read() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        scene.takes(File::new("a")).await;
        let hold = scene.polydrop.holds("read");
        scene.order(Order::Open);
        hold.has(1).await;
        scene.logind.says(&scene.machine, true).await;
        assert_eq!(scene.polydrop.all().await, ["cancel a", "visible airdrop 0", "visible quickshare 0"]);
        assert_eq!(hold.many(), 1, "it has waited for PolyDrop");
        drop(hold);
        scene.logind.until(false).await;
    });
}

/// Sleep does not wait for longer than it may, and the errors come when the machine is back.
#[test]
fn what_polydrop_has_not_answered_before_sleep_and_refuses_after_it_is_asked_for_again() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        scene.takes(File::new("a")).await;
        let all = ["cancel a", "visible airdrop 0", "visible quickshare 0"];
        let holds = all.map(|what| scene.polydrop.holds(what));
        scene.logind.says(&scene.machine, true).await;
        assert_eq!(scene.polydrop.all().await, all);
        scene.logind.until(false).await;
        scene.logind.says(&scene.machine, false).await;
        scene.logind.until(true).await;
        for hold in holds {
            hold.has(1).await;
            hold.refuses();
        }
        assert_eq!(scene.polydrop.all().await, all);
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.body, "It was cancelled because the computer went to sleep.");
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

#[test]
fn a_sleep_that_is_over_before_anybody_has_seen_it_ends_and_hides_all_the_same() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        scene.takes(File::new("a")).await;
        scene.at_once(async {
            for sleeps in [true, false] {
                scene.logind.says(&scene.machine, sleeps).await;
            }
        });
        assert_eq!(scene.polydrop.all().await, ["cancel a", "visible airdrop 0", "visible quickshare 0"]);
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.body, "It was cancelled because the computer went to sleep.");
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

#[test]
fn a_file_that_is_found_only_after_sleep_is_ended_by_it() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        let hold = scene.polydrop.holds("read");
        scene.order(Order::Open);
        hold.has(1).await;
        // Nobody is told of it.
        scene.polydrop.changes(|mock| mock.transfers.push(File { state: "transferring", ..File::new("a") }));
        scene.logind.says(&scene.machine, true).await;
        scene.polydrop.is_hidden().await;
        scene.logind.until(false).await;
        scene.logind.says(&scene.machine, false).await;
        scene.logind.until(true).await;
        assert!(scene.polydrop.is_quiet());
        drop(hold);
        assert_eq!(scene.polydrop.asked().await, "cancel a");
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.body, "It was cancelled because the computer went to sleep.");
        scene.is_quiet().await;
    });
}

#[test]
fn a_file_that_the_user_takes_after_sleep_is_not_ended_by_it() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        let hold = scene.polydrop.holds("read");
        scene.order(Order::Open);
        hold.has(1).await;
        scene.logind.says(&scene.machine, true).await;
        scene.polydrop.is_hidden().await;
        scene.logind.until(false).await;
        scene.logind.says(&scene.machine, false).await;
        scene.logind.until(true).await;
        // PolyDrop was not read since.
        scene.polydrop.comes(File::new("a")).await;
        scene.shell.asked().await.answer(Answer::default());
        assert_eq!(scene.polydrop.asked().await, "accept a");
        drop(hold);
        assert_eq!(scene.user.shown().await.title, "Receiving from Phone");
        scene.is_quiet().await;
    });
}

#[test]
fn what_could_not_be_hidden_before_sleep_is_hidden_after_it() {
    scene(async |scene| {
        scene.runs().await;
        scene.logind.until(true).await;
        scene.polydrop.changes(|mock| mock.stays = Some("The radio is busy."));
        scene.logind.says(&scene.machine, true).await;
        scene.polydrop.is_hidden().await;
        scene.logind.until(false).await;
        scene.polydrop.changes(|mock| mock.stays = None);
        scene.logind.says(&scene.machine, false).await;
        scene.polydrop.is_hidden().await;
        scene.is_quiet().await;
    });
}

#[test]
fn a_computer_that_is_shown_after_the_lock_is_hidden_again() {
    scene(async |scene| {
        scene.runs().await;
        let hold = scene.polydrop.holds("visible quickshare 600");
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        hold.has(1).await;
        scene.locks(true);
        scene.polydrop.is_hidden().await;
        // PolyDrop does it only now.
        drop(hold);
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.locks(false);
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

#[test]
fn a_computer_that_another_program_shows_right_before_the_unlock_is_hidden_again() {
    scene(async |scene| {
        scene.runs().await;
        scene.locks(true);
        scene.polydrop.is_hidden().await;
        scene.settles().await;
        let hold = scene.polydrop.holds("read");
        scene.polydrop.is(|mock| mock.visibility.extend([("quickshare".to_owned(), now() + 600)])).await;
        hold.has(1).await;
        scene.locks(false);
        drop(hold);
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

/// A call that is given up after its 5 s is still with PolyDrop.
#[test]
fn a_computer_that_is_shown_long_after_the_lock_is_hidden_again() {
    scene(async |scene| {
        scene.runs().await;
        let hold = scene.polydrop.holds("visible quickshare 600");
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        hold.has(1).await;
        let trouble = |now: &Now| matches!(now, Now::Runs(sharing) if sharing.quick_share.trouble.is_some());
        scene.until("that it does not answer", trouble).await;
        scene.locks(true);
        scene.polydrop.is_hidden().await;
        scene.locks(false);
        scene.is_quiet().await;
        drop(hold);
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

/// The same with the lock before the 5 s are over.
#[test]
fn a_computer_whose_time_to_be_shown_ends_on_a_locked_screen_is_hidden_again() {
    scene(async |scene| {
        scene.runs().await;
        let hold = scene.polydrop.holds("visible quickshare 600");
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        hold.has(1).await;
        scene.locks(true);
        scene.polydrop.is_hidden().await;
        Timer::after(Duration::from_millis(5500)).await;
        scene.locks(false);
        scene.is_quiet().await;
        drop(hold);
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

#[test]
fn a_computer_that_the_user_shows_again_after_the_lock_is_not_hidden() {
    scene(async |scene| {
        scene.runs().await;
        let hold = scene.polydrop.holds("visible quickshare 600");
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        hold.has(1).await;
        scene.locks(true);
        scene.polydrop.is_hidden().await;
        scene.locks(false);
        scene.settles().await;
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        scene.settles().await;
        // The first one is done only now.
        drop(hold);
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        scene.is_quiet().await;
        assert!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]) > now());
    });
}

#[test]
fn who_takes_the_place_of_the_one_that_the_user_saw_is_not_shown() {
    scene(async |scene| {
        scene.runs().await;
        let next = PolyDrop::new(scene.bus.connect().await).await;
        scene.at_once(async {
            scene.polydrop.bus.release_name(NAME).await.unwrap();
            next.runs().await;
        });
        scene.order(Order::Show(Some(Protocol::AirDrop)));
        scene.settles_with(&next).await;
        // Now they see that one.
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(next.asked().await, "visible quickshare 600");
        scene.settles_with(&next).await;
        assert!(next.is_quiet() && scene.polydrop.is_quiet());
    });
}

/// Nothing tells it that the radio works again, and what happens next gives it another try.
#[test]
fn a_polydrop_that_does_not_hide_the_computer_is_asked_again_only_when_something_happens() {
    scene(async |scene| {
        scene.runs().await;
        scene.order(Order::Show(Some(Protocol::QuickShare)));
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 600");
        scene.settles().await;
        scene.polydrop.changes(|mock| mock.stays = Some("The radio is busy."));
        for is_locked in [true, false] {
            scene.locks(is_locked);
            scene.polydrop.is_hidden().await;
            Timer::after(Duration::from_millis(300)).await;
            assert!(scene.polydrop.is_quiet(), "it is asked for nothing");
        }
        scene.polydrop.changes(|mock| mock.stays = None);
        scene.order(Order::Open);
        scene.polydrop.is_hidden().await;
        scene.is_quiet().await;
        assert_eq!(scene.polydrop.changes(|mock| mock.visibility["quickshare"]), 0);
    });
}

/// AirDrop ends with the computer's visibility, and a file with it.
#[test]
fn a_polydrop_that_says_nothing_for_a_while_keeps_its_file_at_the_lock() {
    scene(async |scene| {
        scene.runs().await;
        scene.takes(File { protocol: "airdrop", ..File::new("a") }).await;
        let hold = scene.polydrop.holds("read");
        scene.order(Order::Open);
        hold.has(1).await;
        scene.order(Order::Open);
        // The second one is read when the first has had its time.
        hold.has(2).await;
        scene.locks(true);
        assert_eq!(scene.polydrop.asked().await, "visible quickshare 0");
        scene.polydrop.ends("a", "completed", "", &["/files/Photo.jpg".into()]).await;
        assert_eq!(scene.polydrop.asked().await, "visible airdrop 0");
        let shown = scene.user.until(|shown| shown.progress.is_none()).await;
        assert_eq!(shown.title, "Received Photo.jpg");
    });
}

/// Each begins to count its files with the same number.
#[test]
fn a_file_of_the_next_polydrop_is_not_taken_for_one_of_the_last() {
    scene(async |scene| {
        scene.runs().await;
        let there = scene.bus.folder.path().join("Photo.jpg");
        fs::write(&there, "from the phone").unwrap();
        let first = scene.receives(&scene.polydrop, File::new("a"), there.to_str().unwrap()).await;
        let next = PolyDrop::new(scene.bus.connect().await).await;
        scene.polydrop.bus.release_name(NAME).await.unwrap();
        next.runs().await;
        let second = scene.receives(&next, File::new("a"), "/files/Another.jpg").await;
        assert_ne!(first, second);
        scene.user.press(first, "open").await;
        assert_eq!(scene.user.asked().await, format!("open {} token", fs::canonicalize(&there).unwrap().display()));
        assert!(scene.polydrop.is_quiet() && next.is_quiet());
    });
}

#[test]
fn a_file_that_is_taken_elsewhere_before_it_is_asked_about_is_only_followed() {
    scene(async |scene| {
        scene.runs().await;
        scene.polydrop.comes_and_is_taken(File::new("a")).await;
        assert_eq!(scene.user.shown().await.title, "Receiving from Phone");
        scene.is_quiet().await;
    });
}

#[test]
fn a_file_that_polydrop_does_not_cancel_is_followed_on() {
    scene(async |scene| {
        scene.runs().await;
        scene.polydrop.changes(|mock| mock.runs_on = Some("It is at its end."));
        scene.polydrop.comes(File::new("a")).await;
        scene.shell.asked().await.answer(Answer::default());
        assert_eq!(scene.polydrop.asked().await, "accept a");
        let shown = scene.user.shown().await;
        scene.user.press(shown.id, "cancel").await;
        assert_eq!(scene.polydrop.asked().await, "cancel a");
        let moves = async {
            loop {
                scene.polydrop.progress("a", 500).await;
                Timer::after(Duration::from_millis(20)).await;
            }
        };
        let moved = or(scene.user.shown(), moves).await;
        assert_eq!((moved.id, &*moved.title, moved.progress), (shown.id, "Receiving from Phone", Some(50)));
        scene.settles().await;
        scene.polydrop.changes(|mock| mock.runs_on = None);
        scene.user.press(shown.id, "cancel").await;
        assert_eq!(scene.polydrop.asked().await, "cancel a");
        assert_eq!(scene.user.until(|shown| shown.title.is_empty()).await.id, shown.id);
        scene.is_quiet().await;
    });
}

/// PolyDrop agrees before the other device has heard of it.
#[test]
fn a_cancel_that_polydrop_agrees_to_is_over_only_when_the_file_is() {
    scene(async |scene| {
        scene.runs().await;
        scene.polydrop.changes(|mock| mock.is_slow = true);
        for (id, state) in [("a", "failed"), ("b", "cancelled")] {
            scene.polydrop.comes(File::new(id)).await;
            scene.shell.asked().await.answer(Answer::default());
            assert_eq!(scene.polydrop.asked().await, format!("accept {id}"));
            let shown = scene.user.shown().await;
            scene.user.press(shown.id, "cancel").await;
            assert_eq!(scene.polydrop.asked().await, format!("cancel {id}"));
            scene.settles().await;
            let moves = async {
                loop {
                    scene.polydrop.progress(id, 500).await;
                    Timer::after(Duration::from_millis(20)).await;
                }
            };
            assert_eq!(or(scene.user.until(|shown| shown.progress != Some(0)), moves).await.progress, Some(50));
            scene.polydrop.ends(id, state, if state == "failed" { "The phone is gone." } else { "" }, &[]).await;
            let over = scene.user.until(|shown| shown.progress.is_none()).await;
            let says = if state == "failed" { ("Not Received from Phone", "The phone is gone.") } else { ("", "") };
            assert_eq!((over.id, (&*over.title, &*over.body)), (shown.id, says));
        }
        scene.is_quiet().await;
    });
}

/// The one after them in the same notification is opened by the same press, so nothing else comes before it.
#[test]
fn what_is_in_the_place_of_a_file_is_not_opened() {
    scene(async |scene| {
        scene.runs().await;
        let folder = scene.bus.folder.path();
        for name in ["inbox", "other", "elsewhere"] {
            fs::create_dir(folder.join(name)).unwrap();
        }
        symlink("elsewhere", folder.join("linked")).unwrap();
        let names = ["inbox/Photo.jpg", "Link.jpg", "New.jpg", "linked/Last.jpg"];
        for name in names.into_iter().chain(["other/Photo.jpg"]) {
            fs::write(folder.join(name), "something").unwrap();
        }
        let paths = names.map(|name| folder.join(name).to_str().unwrap().to_owned());
        let shown = scene.receives_all(&scene.polydrop, File::new("a"), &paths).await;
        // The folder is another one that has a file of this name.
        fs::rename(folder.join("inbox"), folder.join("away")).unwrap();
        symlink("other", folder.join("inbox")).unwrap();
        for name in ["Link.jpg", "New.jpg"] {
            fs::remove_file(folder.join(name)).unwrap();
        }
        symlink("other/Photo.jpg", folder.join("Link.jpg")).unwrap();
        fs::write(folder.join("New.jpg"), "something else").unwrap();
        scene.user.press(shown, "open").await;
        let last = fs::canonicalize(folder.join("elsewhere/Last.jpg")).unwrap();
        assert_eq!(scene.user.asked().await, format!("open {} token", last.display()));
    });
}

#[test]
fn a_release_of_another_form_is_not_used() {
    scene(async |scene| {
        scene.polydrop.is(|mock| mock.is_new = true).await;
        scene.polydrop.comes(File::new("a")).await;
        scene.polydrop.runs().await;
        scene.until("a release that is not known", |now| *now == Now::Unsupported).await;
        scene.polydrop.comes(File::new("b")).await;
        // What it says now is known, and nothing is there any more.
        scene.polydrop.changes(|mock| (mock.is_new, mock.transfers) = (false, Vec::new()));
        scene.order(Order::Open);
        scene.until("one that is known", |now| matches!(now, Now::Runs(_))).await;
        scene.is_quiet().await;
    });
}

#[test]
fn the_settings_are_polydrops_own() {
    block_on(async {
        let bus = Bus::start();
        let (own, polydrop) = (bus.connect().await, PolyDrop::new(bus.connect().await).await);
        polydrop.is(|mock| mock.is_on = [false, true]).await;
        polydrop.runs().await;
        let ((changes, changed), (tells, told)) = (async_channel::unbounded(), async_channel::unbounded());
        let follows = async {
            nearby::settings(&own, changed, tells).await.unwrap();
            panic!("the bus has gone");
        };
        let until = async |what: &str, is: &dyn Fn(&Sharing, Option<&str>) -> bool| {
            let waits = async {
                loop {
                    let (now, wrong) = told.recv().await.unwrap();
                    if matches!(&now, Now::Runs(sharing) if is(sharing, wrong.as_deref())) {
                        return;
                    }
                }
            };
            soon(what, waits).await;
        };
        let test = async {
            until("what it has", &|sharing, wrong| {
                let airdrop = sharing.airdrop.lacks.as_deref();
                wrong.is_none() && airdrop == Some("There is no awdl0.") && sharing.quick_share.is_usable()
            })
            .await;
            let change = |change| changes.try_send(change).unwrap();
            change(Change::Name("Atelier".into()));
            until("the name", &|sharing, _| sharing.name == "Atelier").await;
            change(Change::Use(Protocol::QuickShare, false));
            until("the switch", &|sharing, _| !sharing.quick_share.is_on).await;
            change(Change::Folder("nowhere".into()));
            until("a sentence", &|sharing, wrong| {
                wrong == Some("The folder is not there.") && sharing.folder == "/home/user/Downloads"
            })
            .await;
            change(Change::Folder("/srv".into()));
            until("the folder", &|sharing, wrong| wrong.is_none() && sharing.folder == "/srv").await;
        };
        or(test, follows).await;
    });
}

/// `dev/polydrop` runs it, with the program of the release in `POLYDROPD`.
#[test]
#[ignore = "needs PolyDrop's release"]
fn the_released_service_is_understood() {
    let program = std::env::var_os("POLYDROPD").expect("the path of polydropd");
    let folder = tempfile::tempdir().unwrap();
    for (name, place) in
        [("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_DATA_HOME", "data"), ("HOME", "")]
    {
        fs::create_dir_all(folder.path().join(place)).unwrap();
        // SAFETY: nextest gives each test a process, and nothing in this one reads the environment yet.
        unsafe { std::env::set_var(name, folder.path().join(place)) };
    }
    block_on(async {
        let bus = Bus::start();
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut service =
            std::process::Command::new(program).env("DBUS_SESSION_BUS_ADDRESS", &bus.address).spawn().unwrap();
        let (own, asker) = (bus.connect().await, agents::channel().0);
        let ((orders, ordered), (tells, told)) = (nearby::orders(), async_channel::unbounded());
        let ((changes, changed), (says, said)) = (async_channel::unbounded(), async_channel::unbounded());
        let runs = async {
            let set = async { nearby::settings(&own, changed, says).await.unwrap() };
            zip(nearby::follow(&own, None, &asker, ordered, tells), set).await.0.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            let known = async {
                loop {
                    match told.recv().await.unwrap() {
                        Now::Runs(sharing) => return *sharing,
                        Now::Unsupported => panic!("the release has another form than is known"),
                        Now::Absent | Now::Rests => {}
                    }
                }
            };
            let sharing = soon("PolyDrop", known).await;
            assert!(!sharing.name.is_empty() && !sharing.folder.is_empty());
            assert!(!sharing.airdrop.is_on && sharing.quick_share.is_on, "{sharing:?}");
            let until = async |what: &str, is: &dyn Fn(&Sharing, Option<&str>) -> bool| {
                let waits = async {
                    loop {
                        let (now, wrong) = said.recv().await.unwrap();
                        if matches!(&now, Now::Runs(sharing) if is(sharing, wrong.as_deref())) {
                            return;
                        }
                    }
                };
                soon(what, waits).await;
            };
            changes.try_send(Change::Name("Atelier".into())).unwrap();
            until("the name", &|sharing, wrong| sharing.name == "Atelier" && wrong.is_none()).await;
            changes.try_send(Change::Use(Protocol::AirDrop, true)).unwrap();
            // A computer without the radio for it cannot turn it on, and is told why.
            until("the switch", &|sharing, wrong| {
                let lacks = sharing.airdrop.lacks.as_deref();
                if lacks.is_some() { wrong == lacks } else { sharing.airdrop.is_on }
            })
            .await;
            for is_on in [false, true] {
                changes.try_send(Change::Use(Protocol::QuickShare, is_on)).unwrap();
                until("the other switch", &|sharing, _| sharing.quick_share.is_on == is_on).await;
            }
            changes.try_send(Change::Folder("/no/such/folder".into())).unwrap();
            until("a sentence", &|_, wrong| wrong.is_some_and(|wrong| !wrong.is_empty())).await;
            let place = folder.path().to_str().unwrap().to_owned();
            changes.try_send(Change::Folder(place.clone())).unwrap();
            until("the folder", &|sharing, wrong| sharing.folder == place && wrong.is_none()).await;

            // A computer without the radios for it says so, and one with them is visible.
            let seen = Now::Runs(Box::new(sharing.clone()));
            orders.give(Order::Show(Some(Protocol::QuickShare)), &seen);
            let shown = async {
                if sharing.quick_share.lacks.is_some() {
                    return;
                }
                loop {
                    let Now::Runs(sharing) = told.recv().await.unwrap() else { continue };
                    let side = sharing.quick_share;
                    if matches!(side.seen, Seen::Until(until) if until > now()) || side.trouble.is_some() {
                        eprintln!("Quick Share: {:?}, {:?}", side.seen, side.trouble);
                        return;
                    }
                }
            };
            soon("Quick Share", shown).await;
            let mut spy = Spy::new(&bus).await;
            let hidden = RefCell::new(BTreeSet::new());
            let hides = |call: &Message| {
                let (protocol, seconds) = call.body().deserialize::<(String, u32)>().unwrap();
                seconds == 0 && hidden.borrow_mut().insert(protocol)
            };
            orders.locks(true);
            spy.answered("SetVisibility", 2, hides).await;
            assert_eq!(hidden.take().into_iter().collect::<Vec<_>>(), ["airdrop", "quickshare"]);
            let (who, what) = (sharing.who.as_ref().unwrap().as_str(), ("io.github.v4sj4n.PolyDrop1", "Visibility"));
            let properties = Some("org.freedesktop.DBus.Properties");
            let visible = own.call_method(Some(who), polydrop::PATH, properties, "Get", &what).await.unwrap();
            let visible = visible.body().deserialize::<OwnedValue>().unwrap();
            let visible = HashMap::<String, u64>::try_from(visible).unwrap();
            assert!(visible.values().all(|until| *until == 0), "{visible:?}");
            orders.locks(false);
            orders.give(Order::Show(Some(Protocol::AirDrop)), &seen);
            spy.answered("GetAll", 1, |_| true).await;
        };
        or(test, runs).await;
        service.kill().unwrap();
        service.wait().unwrap();
    });
}
