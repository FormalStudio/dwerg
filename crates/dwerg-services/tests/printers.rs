//! Printers, against a CUPS of the test's own that speaks IPP over a socket, and an Avahi and a `cups-pk-helper` on a bus
//! of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
#![allow(clippy::too_many_arguments, reason = "the interfaces have them")]

use std::{
    cell::RefCell,
    fs,
    io::{BufRead, BufReader, Cursor, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use async_io::{Timer, block_on};
use dwerg_services::printers::{self, Cups, Error, Found, Job, JobState, Level, State, Trouble};
use futures_lite::future::or;
use ipp::{
    attribute::{IppAttribute, IppAttributeGroup},
    model::{DelimiterTag, IppVersion, StatusCode},
    parser::IppParser,
    reader::IppReader,
    request::IppRequestResponse,
    value::IppValue,
};
use zbus::{Connection, DBusError, interface, object_server::SignalEmitter, zvariant::OwnedObjectPath};

mod players;
mod user;
use players::Bus;
use user::{User, soon};

type Attributes = Vec<(&'static str, IppValue)>;

fn word(text: &str) -> IppValue {
    IppValue::new_keyword(text).unwrap()
}

fn words(texts: &[&str]) -> IppValue {
    IppValue::Array(texts.iter().map(|text| IppValue::new_name_without_language(*text).unwrap()).collect())
}

#[derive(Default)]
struct Server {
    printers: Vec<Attributes>,
    jobs: Vec<Attributes>,
    default: Option<String>,
    /// What only an administrator may do is refused.
    refuses: bool,
    /// Each request: where, what, about what, and the start of the document.
    asked: Vec<String>,
    subscriptions: Vec<i32>,
}

#[derive(Clone)]
struct Fake {
    server: Arc<Mutex<Server>>,
    socket: PathBuf,
}

fn printer(name: &str, uri: &str) -> Attributes {
    vec![
        ("printer-name", words(&[name])),
        ("printer-info", IppValue::new_text_without_language(format!("{name} (label)")).unwrap()),
        ("device-uri", IppValue::new_uri(uri).unwrap()),
        ("printer-state", IppValue::Enum(3)),
        ("printer-state-reasons", word("none")),
        ("printer-is-accepting-jobs", IppValue::new_boolean(true)),
        ("queued-job-count", IppValue::Integer(0)),
    ]
}

fn job(id: i32, name: Option<&str>, user: Option<&str>, printer: &str, state: i32) -> Attributes {
    let mut all = vec![
        ("job-id", IppValue::Integer(id)),
        ("job-printer-uri", IppValue::new_uri(format!("ipp://localhost/printers/{printer}")).unwrap()),
        ("job-state", IppValue::Enum(state)),
        ("time-at-creation", IppValue::Integer(1_767_000_000)),
    ];
    all.extend(name.map(|name| ("job-name", words(&[name]))));
    all.extend(user.map(|user| ("job-originating-user-name", words(&[user]))));
    all
}

impl Fake {
    fn start(bus: &Bus) -> Self {
        let fake = Self { server: Arc::default(), socket: bus.folder.path().join("cups.sock") };
        let listener = UnixListener::bind(&fake.socket).unwrap();
        let serves = fake.clone();
        thread::spawn(move || listener.incoming().flatten().for_each(|stream| serves.answer(stream)));
        fake
    }

    fn with<T>(&self, change: impl FnOnce(&mut Server) -> T) -> T {
        change(&mut self.server.lock().unwrap())
    }

    fn asked(&self) -> Vec<String> {
        self.with(|server| std::mem::take(&mut server.asked))
    }

    fn answer(&self, stream: UnixStream) {
        let mut reader = BufReader::new(stream);
        let mut head = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            head.push(line.trim().to_owned());
        }
        assert!(head.contains(&"Authorization: PeerCred me".into()), "{head:?}");
        let length = head.iter().find_map(|line| line.strip_prefix("Content-Length: ")).unwrap().parse().unwrap();
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let (header, attributes, rest) = IppParser::new(IppReader::new(Cursor::new(body))).parse_parts().unwrap();
        let mut document = Vec::new();
        rest.into_payload().read_to_end(&mut document).unwrap();
        let path = head[0].split(' ').nth(1).unwrap();
        let mut value = {
            let all: Vec<_> = attributes.groups().iter().flat_map(IppAttributeGroup::attributes).cloned().collect();
            move |name: &str| all.iter().find(|it| &**it.name() == name).map(|it| it.value().to_string())
        };
        let operation = header.operation_or_status;
        if operation == 0x02 && path == "/printers/Silent" {
            return;
        }
        let said = self.with(|server| server.serve(path, operation, &mut value, &document));
        let mut stream = reader.into_inner();
        let Some((status, tag, groups)) = said else {
            return stream.write_all(b"HTTP/1.0 401 Unauthorized\r\nContent-Length: 0\r\n\r\n").unwrap();
        };
        let mut answer = IppRequestResponse::new_response(IppVersion::v2_0(), status, header.request_id).unwrap();
        for attributes in groups {
            let named = attributes.into_iter().map(|(name, value)| IppAttribute::with_name(name, value).unwrap());
            // There is only one group of these, which begins with the language.
            if tag == DelimiterTag::OperationAttributes {
                named.for_each(|attribute| answer.attributes_mut().add(tag, attribute));
                continue;
            }
            let mut group = IppAttributeGroup::new(tag);
            group.attributes_mut().extend(named);
            answer.attributes_mut().groups_mut().push(group);
        }
        stream.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: application/ipp\r\n\r\n").unwrap();
        stream.write_all(&answer.to_bytes()).unwrap();
    }
}

type Said = Option<(StatusCode, DelimiterTag, Vec<Attributes>)>;

impl Server {
    fn serve(
        &mut self,
        path: &str,
        operation: i16,
        value: &mut dyn FnMut(&str) -> Option<String>,
        document: &[u8],
    ) -> Said {
        let mut note = |what: &str, about: Option<String>| {
            self.asked.push(format!("{path} {what} {}", about.unwrap_or_default()).trim_end().to_owned());
        };
        let name = |uri: String| uri.rsplit('/').next().unwrap().to_owned();
        let done = |tag, groups| Some((StatusCode::SuccessfulOk, tag, groups));
        let not_there = Some((StatusCode::ClientErrorNotFound, DelimiterTag::PrinterAttributes, vec![]));
        let is = |of: &Attributes, name: &str, value: &str| {
            of.iter().any(|(key, there)| *key == name && there.into_iter().any(|there| there.to_string() == value))
        };
        if self.refuses && path != "/" {
            return None;
        }
        match operation {
            0x4001 => match &self.default {
                Some(name) => done(DelimiterTag::PrinterAttributes, vec![vec![("printer-name", words(&[name]))]]),
                None => not_there,
            },
            0x4002 if self.printers.is_empty() => not_there,
            0x4002 => done(DelimiterTag::PrinterAttributes, self.printers.clone()),
            0x4003 => {
                assert_eq!(value("ppd-name").as_deref(), Some("everywhere"));
                let (at, uri) = (name(value("printer-uri").unwrap()), value("device-uri").unwrap());
                if uri.contains("asleep") {
                    let words = IppValue::new_text_without_language("The printer is not responding.").unwrap();
                    let said = vec![vec![("status-message", words)]];
                    return Some((StatusCode::ServerErrorInternalError, DelimiterTag::OperationAttributes, said));
                }
                note("add", Some(format!("{at} {uri} {}", value("printer-info").unwrap())));
                self.printers.push(printer(&at, &uri));
                done(DelimiterTag::PrinterAttributes, vec![])
            }
            0x4004 => {
                let at = name(value("printer-uri").unwrap());
                if !self.printers.iter().any(|it| is(it, "printer-name", &at)) {
                    return not_there;
                }
                note("remove", Some(at.clone()));
                self.printers.retain(|it| !is(it, "printer-name", &at));
                done(DelimiterTag::PrinterAttributes, vec![])
            }
            0x400a => {
                let at = name(value("printer-uri").unwrap());
                note("default", Some(at.clone()));
                self.default = Some(at);
                done(DelimiterTag::PrinterAttributes, vec![])
            }
            0x02 => {
                let text = String::from_utf8_lossy(&document[..8]).into_owned();
                note("print", Some(format!("{} {text}", value("document-format").unwrap())));
                done(DelimiterTag::JobAttributes, vec![vec![("job-id", IppValue::Integer(12))]])
            }
            0x08 => {
                note("cancel", value("job-uri"));
                let id = name(value("job-uri").unwrap());
                self.jobs.retain(|it| !is(it, "job-id", &id));
                done(DelimiterTag::JobAttributes, vec![])
            }
            0x09 => {
                let id = name(value("job-uri").unwrap());
                let job = self.jobs.iter().find(|it| is(it, "job-id", &id)).cloned();
                job.map_or(not_there, |job| done(DelimiterTag::JobAttributes, vec![job]))
            }
            0x0a => {
                let of = value("printer-uri").unwrap();
                let all = self.jobs.iter().filter(|it| of == "ipp://localhost/" || is(it, "job-printer-uri", &of));
                done(DelimiterTag::JobAttributes, all.cloned().collect())
            }
            0x16 => {
                assert_eq!(value("notify-recipient-uri").as_deref(), Some("dbus://"));
                self.subscriptions.push(7);
                let id = IppValue::Integer(7);
                done(DelimiterTag::SubscriptionAttributes, vec![vec![("notify-subscription-id", id)]])
            }
            0x19 => {
                let of = |id: &i32| {
                    let whose = if *id == 1 { "another" } else { "dwerg" };
                    vec![
                        ("notify-subscription-id", IppValue::Integer(*id)),
                        ("notify-user-data", IppValue::OctetString(whose.into())),
                    ]
                };
                done(DelimiterTag::SubscriptionAttributes, self.subscriptions.iter().map(of).collect())
            }
            0x1b => {
                let id = value("notify-subscription-id").unwrap();
                self.subscriptions.retain(|it| it.to_string() != id);
                done(DelimiterTag::SubscriptionAttributes, vec![])
            }
            other => panic!("nobody asks for {other:#x}"),
        }
    }
}

async fn cups(bus: &Bus, fake: &Fake) -> Cups {
    Cups::new(fake.socket.clone(), bus.folder.path().join("etc"), "me", bus.connect().await)
}

fn set(attributes: &mut Attributes, name: &'static str, value: IppValue) {
    attributes.retain(|(there, _)| *there != name);
    attributes.push((name, value));
}

#[test]
fn printers_are_listed_with_what_they_do_and_need() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        assert_eq!(cups.printers().await, Ok(vec![]));
        let mut hall = printer("Hall", "ipp://hall/ipp/print");
        set(&mut hall, "printer-state", IppValue::Enum(5));
        set(&mut hall, "printer-state-reasons", IppValue::Array(vec![word("media-empty-error"), word("paused")]));
        set(&mut hall, "marker-names", words(&["Black", "Cyan"]));
        set(&mut hall, "marker-levels", IppValue::Array(vec![IppValue::Integer(40), IppValue::Integer(-1)]));
        set(&mut hall, "queued-job-count", IppValue::Integer(2));
        fake.with(|server| {
            server.printers = vec![printer("Desk", "usb://desk"), hall];
            server.default = Some("Hall".into());
        });
        let all = cups.printers().await.unwrap();
        let names: Vec<_> = all.iter().map(|it| (&*it.name, &*it.label, it.is_default, it.state, it.waiting)).collect();
        let desk = ("Desk", "Desk (label)", false, State::Idle, 0);
        assert_eq!(names, [desk, ("Hall", "Hall (label)", true, State::Stopped, 2)]);
        assert_eq!(all[1].troubles, [Trouble::NoPaper]);
        assert_eq!(all[1].levels, [Level { name: "Black".into(), left: 40 }]);
        assert!(all[0].accepts && all[0].troubles.is_empty());
        fs::remove_file(&fake.socket).unwrap();
        assert_eq!(cups.printers().await, Err(Error::Missing));
    });
}

#[test]
fn a_printer_is_added_made_the_default_and_removed() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        let hall = Found::at("192.168.1.4").unwrap();
        assert_eq!(cups.add(&hall).await.as_deref(), Ok("192_168_1_4"));
        let added = "/admin/ add 192_168_1_4 ipp://192.168.1.4/ipp/print 192.168.1.4";
        assert_eq!(fake.asked(), [added, "/admin/ default 192_168_1_4"], "the first one is the default");
        assert_eq!(cups.add(&hall).await, Err(Error::AlreadyAdded));
        assert!(fake.asked().is_empty());
        let other = Found::at("192.168.1.4/ipp/photo").unwrap();
        assert_eq!(cups.add(&other).await.as_deref(), Ok("192_168_1_4-2"));
        assert_eq!(fake.asked(), ["/admin/ add 192_168_1_4-2 ipp://192.168.1.4/ipp/photo 192.168.1.4"]);
        let asleep = cups.add(&Found::at("asleep").unwrap()).await;
        assert_eq!(asleep, Err(Error::Failed("The printer is not responding.".into())));
        cups.set_default("192_168_1_4-2").await.unwrap();
        cups.remove("192_168_1_4").await.unwrap();
        assert_eq!(fake.asked(), ["/admin/ default 192_168_1_4-2", "/admin/ remove 192_168_1_4"]);
        let left = cups.printers().await.unwrap();
        assert_eq!(left.iter().map(|it| (&*it.name, it.is_default)).collect::<Vec<_>>(), [("192_168_1_4-2", true)]);
    });
}

#[test]
fn removing_an_absent_queue_succeeds() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        assert_eq!(cups.remove("Gone").await, Ok(()));
    });
}

#[test]
fn a_lost_print_reply_is_distinct_from_a_refusal() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        fake.with(|server| {
            server.printers = vec![printer("Silent", "ipp://silent/"), printer("Hall", "ipp://hall/")];
            server.refuses = true;
        });
        assert_eq!(cups.print_test_page("Hall").await, Err(Error::Refused));
        assert_eq!(cups.print_test_page("Silent").await, Err(Error::NoReply));
    });
}

#[test]
fn a_queue_is_seen_and_a_job_of_it_cancelled() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        fake.with(|server| {
            server.printers = vec![printer("Hall", "ipp://hall/ipp/print")];
            server.jobs = vec![
                job(3, Some("Report.pdf"), Some("me"), "Hall", 5),
                job(4, None, None, "Hall", 3),
                job(5, Some("Map"), Some("me"), "Desk%20two", 6),
            ];
        });
        let queue = cups.queue(Some("Hall")).await.unwrap();
        let report = Job {
            id: 3,
            name: Some("Report.pdf".into()),
            user: Some("me".into()),
            is_own: true,
            printer: "Hall".into(),
            state: JobState::Printing,
            since: 1_767_000_000,
        };
        let others = Job { id: 4, name: None, user: None, is_own: false, state: JobState::Waiting, ..report.clone() };
        assert_eq!(queue, [report, others]);
        assert_eq!(cups.queue(None).await.unwrap()[2].printer, "Desk two");
        cups.cancel(3).await.unwrap();
        assert_eq!(cups.queue(Some("Hall")).await.unwrap().len(), 1);
        assert_eq!(cups.print_test_page("Hall").await, Ok(12));
        assert_eq!(cups.print_test_page("Attic").await, Err(Error::Gone));
        let print = "/printers/Hall print application/pdf %PDF-1.4";
        assert_eq!(fake.asked(), ["/jobs/ cancel ipp://localhost/jobs/3", print]);
    });
}

struct Helper(Arc<Mutex<Vec<String>>>);

#[interface(name = "org.opensuse.CupsPkHelper.Mechanism")]
impl Helper {
    fn printer_add(&self, name: &str, uri: &str, driver: &str, label: &str, _place: &str) -> String {
        self.0.lock().unwrap().push(format!("add {name} {uri} {driver} {label}"));
        String::new()
    }

    fn printer_delete(&self, name: &str) -> String {
        self.0.lock().unwrap().push(format!("remove {name}"));
        "client-error-not-found".into()
    }

    fn printer_set_default(&self, name: &str) -> String {
        self.0.lock().unwrap().push(format!("default {name}"));
        String::new()
    }

    fn job_cancel_purge(&self, job: i32, purge: bool) -> String {
        self.0.lock().unwrap().push(format!("cancel {job} {purge}"));
        String::new()
    }
}

#[test]
fn what_cups_does_not_let_the_user_do_is_asked_of_the_helper() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        fake.with(|server| server.refuses = true);
        assert_eq!(cups.set_default("Hall").await, Err(Error::NoHelper));
        let (there, asked) = (bus.connect().await, Arc::default());
        there.object_server().at("/", Helper(Arc::clone(&asked))).await.unwrap();
        there.request_name("org.opensuse.CupsPkHelper.Mechanism").await.unwrap();
        cups.add(&Found::at("hall").unwrap()).await.unwrap();
        cups.remove("hall").await.unwrap();
        cups.cancel(3).await.unwrap();
        let wanted = ["add hall ipp://hall/ipp/print everywhere hall", "default hall", "remove hall", "cancel 3 false"];
        assert_eq!(*asked.lock().unwrap(), wanted);
    });
}

#[derive(Debug, DBusError)]
#[zbus(prefix = "org.opensuse.CupsPkHelper.Mechanism")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotPrivileged(String),
    GeneralError(String),
}

/// A helper that does nothing of what it is asked.
struct Unwilling;

#[interface(name = "org.opensuse.CupsPkHelper.Mechanism")]
impl Unwilling {
    fn printer_set_default(&self, name: &str) -> Result<String, Refusal> {
        Err(if name == "Hall" { Refusal::NotPrivileged("no".into()) } else { Refusal::GeneralError("broken".into()) })
    }

    /// Not the words that it is to answer with.
    fn printer_delete(&self, _name: &str) -> u32 {
        0
    }
}

#[test]
fn a_helper_that_says_no_and_one_that_is_broken_are_told_apart() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        fake.with(|server| server.refuses = true);
        let there = bus.connect().await;
        there.object_server().at("/", Unwilling).await.unwrap();
        there.request_name("org.opensuse.CupsPkHelper.Mechanism").await.unwrap();
        assert_eq!(cups.set_default("Hall").await, Err(Error::Refused));
        let broken = "org.opensuse.CupsPkHelper.Mechanism.GeneralError";
        assert_eq!(cups.set_default("Attic").await, Err(Error::Failed(broken.into())));
        assert!(matches!(cups.remove("Hall").await, Err(Error::Failed(_))), "that was no yes");
    });
}

struct Avahi;

const BROWSER: &str = "/Client1/ServiceBrowser1";

#[interface(name = "org.freedesktop.Avahi.Server")]
impl Avahi {
    async fn service_browser_new(
        &self,
        #[zbus(connection)] bus: &Connection,
        _card: i32,
        _version: i32,
        kind: &str,
        _domain: &str,
        _flags: u32,
    ) -> OwnedObjectPath {
        let to = SignalEmitter::new(bus, BROWSER).unwrap();
        // Each is heard over both versions of the addresses, and before the answer.
        for version in [0, 1] {
            for name in ["Hall", "Old"] {
                Browser::item_new(&to, 2, version, name, kind, "local", 0).await.unwrap();
            }
        }
        Browser::all_for_now(&to).await.unwrap();
        BROWSER.try_into().unwrap()
    }

    async fn service_resolver_new(
        &self,
        #[zbus(connection)] bus: &Connection,
        card: i32,
        version: i32,
        name: &str,
        kind: &str,
        domain: &str,
        _wanted: i32,
        _flags: u32,
    ) -> OwnedObjectPath {
        let path = "/Client1/ServiceResolver1";
        let to = SignalEmitter::new(bus, path).unwrap();
        let takes = if name == "Old" { "pdl=application/postscript" } else { "pdl=application/pdf,image/urf" };
        let text: Vec<_> = ["ty=Brother HL", "UUID=11-22", takes].map(|it| it.as_bytes().to_vec()).into();
        let (host, address) = ("hall.local", "192.168.1.4");
        Resolver::found(&to, card, version, name, kind, domain, host, 0, address, 631, text, 0).await.unwrap();
        path.try_into().unwrap()
    }
}

struct Browser;

#[interface(name = "org.freedesktop.Avahi.ServiceBrowser")]
impl Browser {
    #[zbus(signal)]
    async fn item_new(
        to: &SignalEmitter<'_>,
        card: i32,
        version: i32,
        name: &str,
        kind: &str,
        domain: &str,
        flags: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn item_remove(
        to: &SignalEmitter<'_>,
        card: i32,
        version: i32,
        name: &str,
        kind: &str,
        domain: &str,
        flags: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn all_for_now(to: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct Resolver;

#[interface(name = "org.freedesktop.Avahi.ServiceResolver")]
impl Resolver {
    #[zbus(signal)]
    async fn found(
        to: &SignalEmitter<'_>,
        card: i32,
        version: i32,
        name: &str,
        kind: &str,
        domain: &str,
        host: &str,
        address_version: i32,
        address: &str,
        port: u16,
        text: Vec<Vec<u8>>,
        flags: u32,
    ) -> zbus::Result<()>;
}

#[test]
fn printers_that_need_no_driver_are_found_until_they_leave_or_are_added() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        let cups = cups(&bus, &fake).await;
        assert_eq!(cups.discover(|_| {}).await, Err(Error::Missing), "there is no Avahi");
        let there = bus.connect().await;
        there.object_server().at("/", Avahi).await.unwrap();
        there.request_name("org.freedesktop.Avahi").await.unwrap();
        let heard = RefCell::new(Vec::new());
        let until = async |count: usize| {
            soon("a list of printers", async {
                while heard.borrow().last().is_none_or(|all: &Vec<Found>| all.len() != count) {
                    Timer::after(Duration::from_millis(5)).await;
                }
            })
            .await;
        };
        let checks = async {
            until(1).await;
            // Both kinds of it come one after the other.
            let is_encrypted = || heard.borrow().last().unwrap()[0].uri.contains("_ipps._tcp");
            while !is_encrypted() {
                Timer::after(Duration::from_millis(5)).await;
            }
            let hall = heard.borrow().last().unwrap()[0].clone();
            assert_eq!((&*hall.name, &*hall.model), ("Hall", "Brother HL"));
            assert_eq!(hall.uri, "dnssd://Hall._ipps._tcp.local/?uuid=11-22");
            let to = SignalEmitter::new(&there, BROWSER).unwrap();
            for kind in ["_ipp._tcp", "_ipps._tcp"] {
                Browser::item_remove(&to, 2, 0, "Hall", kind, "local", 0).await.unwrap();
            }
            Timer::after(Duration::from_millis(50)).await;
            assert_eq!(heard.borrow().last().unwrap().len(), 1, "it is still heard over the other version");
            for kind in ["_ipp._tcp", "_ipps._tcp"] {
                Browser::item_remove(&to, 2, 1, "Hall", kind, "local", 0).await.unwrap();
            }
            until(0).await;
        };
        or(checks, async {
            cups.discover(|all| heard.borrow_mut().push(all)).await.unwrap();
        })
        .await;
        fake.with(|server| server.printers = vec![printer("Hall", "ipps://Hall._ipps._tcp.local/")]);
        heard.borrow_mut().clear();
        let ends = async {
            Timer::after(Duration::from_millis(300)).await;
        };
        or(ends, async { cups.discover(|all| heard.borrow_mut().push(all)).await.unwrap() }).await;
        assert!(!heard.borrow().is_empty() && heard.borrow().iter().all(Vec::is_empty), "it is added already");
    });
}

struct Notifier;

#[interface(name = "org.cups.cupsd.Notifier")]
impl Notifier {
    #[zbus(signal)]
    async fn job_state(
        to: &SignalEmitter<'_>,
        text: &str,
        uri: &str,
        printer: &str,
        state: u32,
        reasons: &str,
        accepts: bool,
        job: u32,
        job_state: u32,
        job_reasons: &str,
        name: &str,
        pages: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn printer_state_changed(
        to: &SignalEmitter<'_>,
        text: &str,
        uri: &str,
        printer: &str,
        state: u32,
        reasons: &str,
        accepts: bool,
    ) -> zbus::Result<()>;
}

#[test]
fn the_user_hears_of_their_own_jobs_and_of_a_printer_that_needs_a_hand() {
    block_on(async {
        let bus = Bus::start();
        let fake = Fake::start(&bus);
        fake.with(|server| server.subscriptions = vec![1, 2]);
        let cups = cups(&bus, &fake).await;
        assert_eq!(printers::tell(&cups).await, Err(Error::Missing), "there is no CUPS");
        fs::create_dir(bus.folder.path().join("etc")).unwrap();
        let user = User::start(bus.connect().await).await;
        let us = bus.connect().await;
        let to = SignalEmitter::new(&us, "/org/cups/cupsd/Notifier").unwrap();
        let job_is = async |id, state, reasons: &str| {
            Notifier::job_state(&to, "", "", "Hall", 4, reasons, true, id, state, "", "", 1).await.unwrap();
        };
        let checks = async {
            Timer::after(Duration::from_millis(100)).await;
            assert_eq!(fake.with(|server| server.subscriptions.clone()), [1, 2], "without a printer CUPS may sleep");
            fake.with(|server| {
                server.printers = vec![printer("Hall", "ipp://hall/ipp/print")];
                server.jobs = vec![
                    job(3, Some("Report.pdf"), Some("me"), "Hall", 9),
                    job(4, None, None, "Hall", 9),
                    job(5, Some("Map"), Some("me"), "Hall", 6),
                ];
            });
            fs::write(bus.folder.path().join("etc/printers.conf"), "").unwrap();
            soon("a subscription in place of the one that was left", async {
                while fake.with(|server| server.subscriptions != [1, 7]) {
                    Timer::after(Duration::from_millis(5)).await;
                }
            })
            .await;
            job_is(4, 9, "none").await;
            for _ in 0..3 {
                job_is(3, 9, "none").await;
            }
            let shown = user.shown().await;
            assert_eq!((&*shown.title, &*shown.body), ("“Report.pdf” is printed", "Hall (label)"));
            assert_eq!(shown.app.as_deref(), Some("org.dwerg.Settings"));
            job_is(5, 6, "none").await;
            let stopped = user.shown().await;
            assert_eq!(stopped.title, "“Map” is not printed any further");
            job_is(5, 5, "none").await;
            assert_eq!(user.shown().await.id, stopped.id, "it goes on, and nothing is left of that");
            job_is(5, 8, "none").await;
            assert_eq!(user.shown().await.title, "“Map” could not be printed");
            job_is(7, 7, "none").await;
            let printer_is = async |reasons: &str| {
                Notifier::printer_state_changed(&to, "", "", "Hall", 5, reasons, true).await.unwrap();
            };
            printer_is("media-empty-error").await;
            let paper = user.shown().await;
            assert_eq!(paper.title, "Hall (label) is out of paper");
            printer_is("media-empty-error,toner-low-warning").await;
            assert_eq!(user.shown().await.title, "Hall (label) is low on ink or toner");
            printer_is("toner-low-warning").await;
            let gone = user.shown().await;
            assert_eq!((gone.id, &*gone.title), (paper.id, ""));
            Timer::after(Duration::from_millis(100)).await;
            assert!(user.is_quiet());
        };
        or(checks, async { printers::tell(&cups).await.unwrap() }).await;
    });
}
