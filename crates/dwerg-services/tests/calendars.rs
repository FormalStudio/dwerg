//! Calendars from a file and from a small CalDAV server of the test's own, the network that they need, and reminders by a
//! clock of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod fake;
#[path = "players/cider.rs"]
#[allow(dead_code, reason = "only its keyring is needed")]
mod keyring;
mod user;

use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
};

use async_io::block_on;
use base64::{Engine, engine::general_purpose::STANDARD};
use dwerg_services::{
    calendars::{Calendars, Event, Login, Sources, Store, read, sync},
    clock::{ClockFormat, Locale, NaiveDate},
    feeds::{PERIOD, WebError},
    online::{self, Link},
    reminders::{Clock, Coming, Reminder, SNOOZE, tell},
};
use fake::Fake;
use futures_lite::future::or;
use keyring::Safe;
use user::{User, soon};
use zbus::{
    connection::Builder,
    zvariant::{OwnedValue, Value},
};
use zeroize::Zeroizing;

const CHANGES: &str = include_str!("calendars/changes.ics");
const FREE: Link = Link { online: true, metered: false };

/// Seconds of a time in UTC.
fn utc(day: &str, time: &str) -> i64 {
    let day: NaiveDate = day.parse().unwrap();
    let (hour, minute) = time.split_once(':').unwrap();
    day.and_hms_opt(hour.parse().unwrap(), minute.parse().unwrap(), 0).unwrap().and_utc().timestamp()
}

fn of<'a>(events: &'a [Event], uid: &str) -> Vec<&'a Event> {
    events.iter().filter(|event| event.uid.starts_with(uid)).collect()
}

#[test]
fn a_recurring_event_keeps_its_time_on_the_wall_over_the_change_of_the_clock() {
    let zone = "Atlantic/Canary".parse().unwrap();
    let march = utc("2027-03-01", "00:00")..utc("2027-05-01", "00:00");
    let events = read(CHANGES, zone, std::slice::from_ref(&march));

    let weekly = of(&events, "weekly");
    let starts: Vec<_> = weekly.iter().map(|event| event.starts).collect();
    // 9:00 in Madrid is 8:00 UTC until 28 March and 7:00 after it. That of the 30th is two hours later, that of 6 April is not.
    let wanted = [
        utc("2027-03-16", "08:00"),
        utc("2027-03-23", "08:00"),
        utc("2027-03-30", "09:00"),
        utc("2027-04-13", "07:00"),
    ];
    assert_eq!(starts, wanted);
    assert_eq!(weekly[0].title, "Weekly meeting, all of us");
    assert_eq!(weekly[0].place, "Room 2");
    assert_eq!(weekly[2].title, "Weekly meeting, later");
    assert_eq!(weekly[3].ends - weekly[3].starts, 30 * 60);
    // The mail is the server's to send.
    assert_eq!(weekly[3].alarms, [utc("2027-04-13", "06:45")]);

    let own = of(&events, "own-zone")[0];
    assert_eq!((own.starts, own.ends), (utc("2027-03-29", "07:00"), utc("2027-03-29", "08:00")));
    assert_eq!(own.alarms, [utc("2027-03-28", "18:00"), utc("2027-03-29", "07:55")]);

    // Outlook's zones begin with the calendar.
    let outlook = CHANGES.replace("19810329T", "16010101T").replace("19961027T", "16010101T");
    assert_eq!(*of(&read(&outlook, zone, std::slice::from_ref(&march)), "own-zone")[0], *own);

    // 2:30 is not there on the 28th, when the clock goes from 2:00 to 3:00.
    let nights: Vec<_> = of(&events, "gap").iter().map(|event| event.starts).collect();
    assert_eq!(nights, [utc("2027-03-27", "01:30"), utc("2027-03-28", "01:30"), utc("2027-03-29", "00:30")]);

    assert_eq!(of(&events, "endless").len(), 61, "one each day, though it began 27 years before");
    assert!(of(&events, "gone").is_empty() && of(&events, "broken").is_empty());
    assert!(events.is_sorted_by_key(|event| event.starts));
}

#[test]
fn an_event_of_whole_days_is_on_them_in_every_zone() {
    let march = utc("2027-03-01", "00:00")..utc("2027-05-01", "00:00");
    let day = |day| NaiveDate::from_ymd_opt(2027, 3, day).unwrap();
    for (zone, begins, reminds) in [
        ("Atlantic/Canary", utc("2027-03-27", "00:00"), utc("2027-03-26", "09:00")),
        ("America/New_York", utc("2027-03-27", "04:00"), utc("2027-03-26", "13:00")),
        ("Pacific/Auckland", utc("2027-03-26", "11:00"), utc("2027-03-25", "20:00")),
    ] {
        let events = read(CHANGES, zone.parse().unwrap(), std::slice::from_ref(&march));
        let holiday = of(&events, "holiday")[0];
        assert_eq!(holiday.days, Some((day(27), day(29))), "{zone}");
        assert_eq!(holiday.starts, begins, "{zone}");
        assert_eq!(holiday.alarms, [reminds], "{zone}");
        assert_eq!(of(&events, "birthday")[0].days, Some((day(28), day(28))), "{zone}");
    }
}

/// What the server has: a tag and a text for each path.
#[derive(Default)]
struct Shelf {
    ctag: u32,
    items: BTreeMap<String, (u32, String)>,
    asked: Vec<String>,
}

const USER: &str = "somebody@example.org";
const HOME: &str = "/dav/home/";
const WORK: &str = "/dav/home/work/";

struct Server(Arc<Mutex<Shelf>>, u16);

impl Server {
    fn start(password: &str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shelf = Arc::new(Mutex::new(Shelf::default()));
        let login = format!("basic {}", STANDARD.encode(format!("{USER}:{password}"))).to_lowercase();
        let served = shelf.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                answer(stream.unwrap(), &login, &served);
            }
        });
        Self(shelf, port)
    }

    fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.1)
    }

    fn put(&self, name: &str, title: &str) {
        let mut shelf = self.0.lock().unwrap();
        shelf.ctag += 1;
        let text = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{name}\r\nSUMMARY:{title}\r\nDTSTART:20270316T080000Z\r\nDTEND:20270316T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let tag = shelf.ctag;
        shelf.items.insert(format!("{WORK}{name}.ics"), (tag, text));
    }

    fn delete(&self, name: &str) {
        let mut shelf = self.0.lock().unwrap();
        shelf.ctag += 1;
        shelf.items.remove(&format!("{WORK}{name}.ics"));
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().asked)
    }
}

fn answer(stream: TcpStream, login: &str, shelf: &Mutex<Shelf>) {
    let mut reader = BufReader::new(stream);
    let (mut first, mut length, mut known) = (String::new(), 0, false);
    reader.read_line(&mut first).unwrap();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim().split_once(": ") else { break };
        match &*name.to_ascii_lowercase() {
            "content-length" => length = value.parse().unwrap(),
            "authorization" => known = value.to_lowercase() == login,
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    let mut parts = first.split(' ');
    let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
    let mut shelf = shelf.lock().unwrap();
    let hrefs = body.matches("<d:href>").count();
    shelf.asked.push(if hrefs == 0 { format!("{method} {path}") } else { format!("{method} {path} {hrefs}") });
    let (status, more, body) = reply(&shelf, known, method, path, &body);
    let head = format!("HTTP/1.1 {status} So\r\nconnection: close\r\n{more}content-length: {}\r\n\r\n", body.len());
    reader.get_mut().write_all((head + &body).as_bytes()).unwrap();
}

fn reply(shelf: &Shelf, known: bool, method: &str, path: &str, body: &str) -> (u16, &'static str, String) {
    if !known {
        return (401, "WWW-Authenticate: Basic realm=\"x\"\r\n", String::new());
    }
    let response = |href: &str, props: &str| {
        format!(
            "<response><href>{href}</href><propstat><prop>{props}</prop><status>HTTP/1.1 200 OK</status></propstat><propstat><prop><C:missing/></prop><status>HTTP/1.1 404 Not Found</status></propstat></response>"
        )
    };
    let all = match (method, path) {
        ("PROPFIND", "/.well-known/caldav") => return (301, "Location: /dav/\r\n", String::new()),
        ("PROPFIND", "/dav/") => {
            response("/dav/", "<current-user-principal><href>/dav/me/</href></current-user-principal>")
        }
        ("PROPFIND", "/dav/me/") => {
            response("/dav/me/", &format!("<C:calendar-home-set><href>{HOME}</href></C:calendar-home-set>"))
        }
        ("PROPFIND", HOME) => {
            let calendar = "<resourcetype><collection/><C:calendar/></resourcetype>";
            let kind = |kind| {
                format!(
                    "<C:supported-calendar-component-set><C:comp name=\"{kind}\"/></C:supported-calendar-component-set>"
                )
            };
            let ctag = format!("<S:getctag>{}</S:getctag>", shelf.ctag);
            response(HOME, "<resourcetype><collection/></resourcetype>")
                + &response(WORK, &format!("{calendar}{ctag}{}", kind("VEVENT")))
                + &response("/dav/home/tasks/", &format!("{calendar}{}", kind("VTODO")))
        }
        ("REPORT", WORK) if body.contains("calendar-query") => {
            let tag =
                |(path, (tag, _)): (&String, &(u32, String))| response(path, &format!("<getetag>\"{tag}\"</getetag>"));
            shelf.items.iter().map(tag).collect()
        }
        ("REPORT", WORK) => {
            let wanted = shelf.items.iter().filter(|(path, _)| body.contains(&format!("<d:href>{path}</d:href>")));
            let item = |(path, (tag, text)): (&String, &(u32, String))| {
                response(path, &format!("<getetag>\"{tag}\"</getetag><C:calendar-data>{text}</C:calendar-data>"))
            };
            wanted.map(item).collect()
        }
        _ => return (404, "", String::new()),
    };
    let names = "xmlns=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\" xmlns:S=\"http://calendarserver.org/ns/\"";
    (207, "", format!("<?xml version=\"1.0\"?><multistatus {names}>{all}</multistatus>"))
}

fn titles(store: &Store, sources: &Sources) -> Vec<String> {
    let march = utc("2027-03-01", "00:00")..utc("2027-04-01", "00:00");
    store.events(sources, "Etc/UTC".parse().unwrap(), &[march]).into_iter().map(|event| event.title).collect()
}

#[test]
fn an_account_is_found_and_only_what_changed_is_fetched_again() {
    let server = Server::start("app-password");
    server.put("one", "First");
    server.put("two", "Second");
    server.put("three", "Third");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("plugins/calendar.json");
    let login = Login { url: server.address(), user: USER.into() };
    let sources = Sources { accounts: vec![login.clone()], ..Sources::default() };
    let password = |_: &Login| Some(Zeroizing::new("app-password".to_owned()));
    let mut store = Store::open(file.clone());

    store.refresh(&sources, 0, Link { online: false, metered: false }, password);
    store.refresh(&sources, 0, Link { online: true, metered: true }, password);
    store.refresh(&sources, 0, FREE, |_| None);
    assert!(server.asked().is_empty(), "offline, metered or without a password");

    store.refresh(&sources, 0, FREE, password);
    let discovery = ["PROPFIND /.well-known/caldav", "PROPFIND /dav/", "PROPFIND /dav/me/", "PROPFIND /dav/home/"];
    let asked = server.asked();
    assert_eq!(asked[..4], discovery);
    assert_eq!(asked[4..], ["REPORT /dav/home/work/", "REPORT /dav/home/work/ 3"], "the list of tasks is not read");
    assert_eq!(titles(&store, &sources), ["First", "Second", "Third"]);

    store.refresh(&sources, PERIOD - 1, FREE, password);
    assert!(server.asked().is_empty());
    store.refresh(&sources, PERIOD, FREE, password);
    assert_eq!(server.asked(), discovery, "nothing has changed");

    server.put("two", "Second, moved");
    server.delete("three");
    server.put("four", "New");
    // A new session goes on from what was kept.
    let mut store = Store::open(file.clone());
    assert_eq!(titles(&store, &sources), ["First", "Second", "Third"]);
    store.refresh(&sources, 2 * PERIOD, FREE, password);
    assert_eq!(server.asked()[4..], ["REPORT /dav/home/work/", "REPORT /dav/home/work/ 2"]);
    assert_eq!(titles(&store, &sources), ["First", "New", "Second, moved"]);

    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(!kept.contains("app-password") && !kept.contains(&STANDARD.encode(format!("{USER}:app-password"))));
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    store.refresh(&Sources::default(), 2 * PERIOD, FREE, password);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("Second"), "an account that is removed leaves nothing");
}

#[test]
fn a_wrong_password_is_tried_once_and_goes_nowhere_else() {
    let server = Server::start("right");
    let mut calendars = Calendars::new();
    assert_eq!(sync(&server.address(), (USER, "wrong"), &mut calendars), Err(WebError::Refused));
    assert_eq!(server.asked().len(), 1);
    assert_eq!(sync("http://example.org/", (USER, "right"), &mut calendars), Err(WebError::Address));

    // A server that sends the account to another owner's does not get it there.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let to = format!("http://localhost:{}/dav/", server.1);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let head = format!("HTTP/1.1 302 So\r\nconnection: close\r\nlocation: {to}\r\ncontent-length: 0\r\n\r\n");
            reader.get_mut().write_all(head.as_bytes()).unwrap();
        }
    });
    let sent = sync(&format!("http://127.0.0.1:{port}"), (USER, "right"), &mut calendars);
    assert_eq!(sent, Err(WebError::Address));
    assert!(server.asked().is_empty());
}

#[test]
fn the_password_of_an_account_is_in_the_keyring() {
    let machine = Fake::start();
    block_on(async {
        let safe = Arc::new(Mutex::new(Safe::default()));
        let _keyring = keyring::keyring(&machine.address, &safe).await;
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let login = Login { url: "https://dav.example.org".into(), user: USER.into() };
        assert_eq!(login.password(&bus).await.unwrap(), (None, false));
        login.save(&bus, "app-password").await.unwrap();
        let (kept, _) = login.password(&bus).await.unwrap();
        assert_eq!(kept.unwrap().as_str(), "app-password");
        let (attributes, _) = safe.lock().unwrap().kept.clone().unwrap();
        assert_eq!(attributes["url"], login.url);
        assert!(!attributes.values().any(|value| value.contains("app-password")));
    });
}

#[test]
fn a_file_of_the_user_is_read_and_one_that_is_gone_is_left_out() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("own.ics");
    std::fs::write(&file, CHANGES).unwrap();
    let sources = Sources { files: vec![file, folder.path().join("gone.ics")], ..Sources::default() };
    let store = Store::open(folder.path().join("kept.json"));
    assert!(titles(&store, &sources).iter().any(|title| title == "Holiday"));
}

#[test]
fn networkmanager_says_whether_the_way_is_free() {
    let machine = Fake::start();
    let set = |state: u32, metered: u32| {
        let value = |value: u32| OwnedValue::try_from(Value::from(value)).unwrap();
        let new = HashMap::from([("State".to_owned(), value(state)), ("Metered".to_owned(), value(metered))]);
        machine.put("/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", new);
    };
    set(20, 0);
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let (hears, heard) = async_channel::unbounded();
        let follows = async {
            online::follow(&bus, |link| hears.try_send(link).unwrap()).await;
            panic!("the bus has gone");
        };
        let test = async {
            let until = async |wanted: Link| while soon("the link", heard.recv()).await.unwrap() != wanted {};
            until(Link { online: false, metered: false }).await;
            set(70, 1);
            until(Link { online: true, metered: true }).await;
            set(70, 4);
            until(FREE).await;
        };
        or(test, follows).await;
    });
}

/// It is only later when the test says so.
struct Virtual(Rc<Cell<i64>>, async_channel::Receiver<()>);

impl Clock for Virtual {
    fn now(&self) -> i64 {
        self.0.get()
    }

    async fn until(&self, at: i64) {
        while self.0.get() < at {
            self.1.recv().await.unwrap();
        }
    }
}

#[test]
fn a_reminder_comes_at_its_time_once_and_again_after_a_snooze() {
    let machine = Fake::start();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("reminders.json");
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let user = User::start(Builder::address(&*machine.address).unwrap().build().await.unwrap()).await;
        let now = Rc::new(Cell::new(1000));
        let (moves, moved) = async_channel::unbounded();
        let clock = Virtual(now.clone(), moved);
        let to = |at: i64| {
            now.set(at);
            moves.try_send(()).unwrap();
        };
        let format = ClockFormat { hours_24: true, ..ClockFormat::of_region(Locale::en_US) };
        let one = |title: &str, at, ends| Reminder {
            at,
            title: title.into(),
            place: "<a href=\"x\">Room</a> 2".into(),
            starts: at + 900,
            ends,
            all_day: false,
        };
        let all = vec![one("Before", 900, 9000), one("Meeting", 2000, 9000), one("Over", 2500, 2600)];
        let coming = || Coming { all: all.clone(), format: format.clone() };

        let (sends, changes) = async_channel::unbounded();
        sends.try_send(coming()).unwrap();
        let test = async {
            async_io::Timer::after(std::time::Duration::from_millis(200)).await;
            to(1999);
            async_io::Timer::after(std::time::Duration::from_millis(200)).await;
            assert!(user.is_quiet(), "a second too early");
            to(2000);
            let shown = user.shown().await;
            assert_eq!(shown.title, "Meeting");
            assert!(shown.body.ends_with(", &lt;a href=\"x\"&gt;Room&lt;/a&gt; 2"), "{}", shown.body);
            assert_eq!(shown.buttons, ["snooze", "Snooze"]);
            // The same again, as after a sync, is not told again.
            sends.try_send(coming()).unwrap();
            user.press(shown.id, "snooze").await;
            async_io::Timer::after(std::time::Duration::from_millis(200)).await;
            assert!(user.is_quiet());
        };
        or(test, async { tell(&bus, &clock, file.clone(), changes).await.unwrap() }).await;

        // The desktop starts again, after what is over and after the snooze.
        let (sends, changes) = async_channel::unbounded();
        sends.try_send(coming()).unwrap();
        now.set(2000 + SNOOZE - 1);
        let test = async {
            async_io::Timer::after(std::time::Duration::from_millis(200)).await;
            now.set(2000 + SNOOZE);
            moves.try_send(()).unwrap();
            // The first was missed and its event is not over yet.
            let titles = [user.shown().await.title, user.shown().await.title];
            assert_eq!(titles, ["Over", "Meeting"]);
            assert!(user.is_quiet());
        };
        or(test, async { tell(&bus, &clock, file.clone(), changes).await.unwrap() }).await;
        assert!(Path::new(&file).exists());
    });
}
