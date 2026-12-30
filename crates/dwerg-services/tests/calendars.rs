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
    hash::{BuildHasher, Hasher, RandomState},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    rc::Rc,
    sync::{Arc, Mutex, mpsc::channel},
    thread,
};

use async_io::block_on;
use base64::{Engine, engine::general_purpose::STANDARD};
use dwerg_services::{
    calendars::{Calendars, Event, Login, Sources, Store, elsewhere, read, sync},
    clock::{ClockFormat, Locale, NaiveDate},
    feeds::{PERIOD, WebError},
    online::{self, Link, Way},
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

/// A password that no file has.
fn secret() -> String {
    format!("{:016x}", RandomState::new().build_hasher().finish())
}

/// What the server has: a tag and a text for each path.
#[derive(Default)]
struct Shelf {
    ctag: u32,
    items: BTreeMap<String, (u32, String)>,
    asked: Vec<String>,
    /// How many have connected, whatever they said.
    met: usize,
    /// The request, or the part of an answer, that leads to another server, and which.
    away: Option<(&'static str, String)>,
    /// The path that it has only this status for.
    fails: Option<(&'static str, u16)>,
    /// After how many connections the way there begins to cost.
    costs: Option<(usize, Way)>,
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
                let mut shelf = served.lock().unwrap();
                shelf.met += 1;
                if let Some((_, way)) = shelf.costs.as_ref().filter(|(after, _)| *after == shelf.met) {
                    way.hear(Link { online: true, metered: true });
                }
                drop(shelf);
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

fn reply(shelf: &Shelf, known: bool, method: &str, path: &str, body: &str) -> (u16, String, String) {
    if !known {
        return (401, "WWW-Authenticate: Basic realm=\"x\"\r\n".into(), String::new());
    }
    if let Some((_, status)) = shelf.fails.filter(|(at, _)| *at == path) {
        return (status, String::new(), String::new());
    }
    // The same calendar has this address as well.
    let path = path.strip_prefix("/new").unwrap_or(path);
    let to = |part: &str| shelf.away.as_ref().filter(|(at, _)| *at == part).map_or("", |(_, to)| to);
    let is_list = body.contains("calendar-query");
    let part = if is_list { "tags" } else { "items" };
    if method == "REPORT" && !to(part).is_empty() {
        return (307, format!("Location: {}{path}\r\n", to(part)), String::new());
    }
    let response = |href: &str, props: &str| {
        format!(
            "<response><href>{href}</href><propstat><prop>{props}</prop><status>HTTP/1.1 200 OK</status></propstat><propstat><prop><C:missing/></prop><status>HTTP/1.1 404 Not Found</status></propstat></response>"
        )
    };
    let all = match (method, path) {
        ("PROPFIND", "/.well-known/caldav") => {
            return (301, format!("Location: {}/dav/\r\n", to("well-known")), String::new());
        }
        ("PROPFIND", "/dav/") => {
            let me = to("principal");
            response("/dav/", &format!("<current-user-principal><href>{me}/dav/me/</href></current-user-principal>"))
        }
        ("PROPFIND", "/dav/me/") => {
            let home = to("home");
            response("/dav/me/", &format!("<C:calendar-home-set><href>{home}{HOME}</href></C:calendar-home-set>"))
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
                + &response(&format!("{}{WORK}", to("calendar")), &format!("{calendar}{ctag}{}", kind("VEVENT")))
                + &response("/dav/home/tasks/", &format!("{calendar}{}", kind("VTODO")))
        }
        ("REPORT", WORK) if is_list => {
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
        _ => return (404, String::new(), String::new()),
    };
    let names = "xmlns=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\" xmlns:S=\"http://calendarserver.org/ns/\"";
    (207, String::new(), format!("<?xml version=\"1.0\"?><multistatus {names}>{all}</multistatus>"))
}

fn titles(store: &Store, sources: &Sources) -> Vec<String> {
    let march = utc("2027-03-01", "00:00")..utc("2027-04-01", "00:00");
    store.events(sources, "Etc/UTC".parse().unwrap(), &[march]).into_iter().map(|event| event.title).collect()
}

#[test]
fn an_account_is_found_and_only_what_changed_is_fetched_again() {
    let secret = secret();
    let server = Server::start(&secret);
    server.put("one", "First");
    server.put("two", "Second");
    server.put("three", "Third");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("plugins/calendar.json");
    let login = Login { url: server.address(), user: USER.into() };
    let sources = Sources { accounts: vec![login.clone()], ..Sources::default() };
    let password = |_: &Login| Some(Zeroizing::new(secret.clone()));
    let mut store = Store::open(file.clone());

    store.refresh(&sources, 0, &Link { online: false, metered: false }.into(), password);
    store.refresh(&sources, 0, &Link { online: true, metered: true }.into(), password);
    store.refresh(&sources, 0, &FREE.into(), |_| None);
    assert!(server.asked().is_empty(), "offline, metered or without a password");

    store.refresh(&sources, 0, &FREE.into(), password);
    let discovery = ["PROPFIND /.well-known/caldav", "PROPFIND /dav/", "PROPFIND /dav/me/", "PROPFIND /dav/home/"];
    let asked = server.asked();
    assert_eq!(asked[..4], discovery);
    assert_eq!(asked[4..], ["REPORT /dav/home/work/", "REPORT /dav/home/work/ 3"], "the list of tasks is not read");
    assert_eq!(titles(&store, &sources), ["First", "Second", "Third"]);

    store.refresh(&sources, PERIOD - 1, &FREE.into(), password);
    assert!(server.asked().is_empty());
    store.refresh(&sources, PERIOD, &FREE.into(), password);
    assert_eq!(server.asked(), discovery, "nothing has changed");

    server.put("two", "Second, moved");
    server.delete("three");
    server.put("four", "New");
    // A new session goes on from what was kept.
    let mut store = Store::open(file.clone());
    assert_eq!(titles(&store, &sources), ["First", "Second", "Third"]);
    store.refresh(&sources, 2 * PERIOD, &FREE.into(), password);
    assert_eq!(server.asked()[4..], ["REPORT /dav/home/work/", "REPORT /dav/home/work/ 2"]);
    assert_eq!(titles(&store, &sources), ["First", "New", "Second, moved"]);

    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(!kept.contains(&secret) && !kept.contains(&STANDARD.encode(format!("{USER}:{secret}"))));
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    store.refresh(&Sources::default(), 2 * PERIOD, &FREE.into(), password);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("Second"), "an account that is removed leaves nothing");
}

#[test]
fn a_wrong_password_is_tried_once() {
    let right = secret();
    let server = Server::start(&right);
    let mut calendars = Calendars::new();
    assert_eq!(sync(&server.address(), (USER, &secret()), &mut calendars, &FREE.into()), Err(WebError::Refused));
    assert_eq!(server.asked().len(), 1);
    assert_eq!(
        sync("http://example.org/", (USER, &right), &mut calendars, &FREE.into()),
        Err(WebError::Address),
        "not encrypted"
    );
}

#[test]
fn a_password_goes_to_the_scheme_host_and_port_of_the_account_only() {
    let secret = secret();
    for part in ["well-known", "principal", "home", "calendar", "tags", "items"] {
        // The other one has the same calendars and takes the same password, so it is no fault of its own that it gets none.
        let (server, other) = (Server::start(&secret), Server::start(&secret));
        server.put("one", "First");
        other.put("one", "First");
        let start = |to: String| {
            server.0.lock().unwrap().away = Some((part, to));
            sync(&server.address(), (USER, &secret), &mut Calendars::new(), &FREE.into())
        };
        for to in ["http://127.0.0.1", "http://localhost", "https://127.0.0.1", "https://localhost"] {
            let to = format!("{to}:{}", other.1);
            let said = to.strip_prefix("https://").unwrap_or(&to).to_owned();
            assert_eq!(start(to.clone()), Err(WebError::Elsewhere(said)), "{part} at {to}");
            assert_eq!(other.0.lock().unwrap().met, 0, "{part} at {to}");
            assert!(!server.asked().is_empty());
        }
        for to in ["http://localhost", "https://127.0.0.1"] {
            let sent = start(format!("{to}:{}", server.1));
            assert!(matches!(sent, Err(WebError::Elsewhere(_))), "{part} at {to} and the same port: {sent:?}");
        }
        // Its whole address is still its own.
        assert_eq!(
            start(if part == "tags" || part == "items" { String::new() } else { server.address() }),
            Ok(()),
            "{part}"
        );
    }
}

#[test]
fn the_same_host_in_another_spelling_is_the_same_and_a_name_in_the_address_is_refused() {
    let secret = secret();
    let server = Server::start(&secret);
    server.put("one", "First");
    let sync = |from: &str, to: &str| {
        let address = |host: &str| format!("http://{host}:{}", server.1);
        server.0.lock().unwrap().away = Some(("well-known", address(to)));
        sync(&address(from), (USER, &secret), &mut Calendars::new(), &FREE.into())
    };
    for (from, to) in [("localhost", "localhost."), ("localhost.", "localhost"), ("127.0.0.1", "127.0.0.1")] {
        assert_eq!(sync(from, to), Ok(()), "{from} to {to}");
    }
    server.asked();
    // The root is asked after it, and has nothing there.
    assert!(sync("127.0.0.1", "somebody:word@127.0.0.1").is_err());
    assert_eq!(server.asked(), ["PROPFIND /.well-known/caldav", "PROPFIND /"], "no request with another login");
}

#[test]
fn where_the_calendars_are_is_said_also_when_the_first_address_refuses() {
    let secret = secret();
    let server = Server::start(&secret);
    for status in [401, 403, 404, 503] {
        let mut shelf = server.0.lock().unwrap();
        shelf.away = Some(("well-known", "https://p12.example.org".into()));
        shelf.fails = Some(("/", status));
        drop(shelf);
        let said = sync(&server.address(), (USER, &secret), &mut Calendars::new(), &FREE.into());
        assert_eq!(said, Err(WebError::Elsewhere("p12.example.org".into())), "{status}");
    }
}

#[test]
fn events_stay_until_the_calendar_can_be_read_at_its_new_address() {
    let secret = secret();
    let server = Server::start(&secret);
    server.put("one", "First");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("calendar.json");
    let login = Login { url: server.address(), user: USER.into() };
    let sources = Sources { accounts: vec![login.clone()], ..Sources::default() };
    let password = |_: &Login| Some(Zeroizing::new(secret.clone()));
    let to = |address: &str| server.0.lock().unwrap().away = Some(("calendar", address.into()));
    let mut store = Store::open(file.clone());
    store.refresh(&sources, 0, &FREE.into(), password);
    assert_eq!(titles(&store, &sources), ["First"]);

    to("https://p12.example.org");
    store.refresh(&sources, PERIOD, &FREE.into(), password);
    assert_eq!(titles(&store, &sources), ["First"]);
    let mut store = Store::open(file.clone());
    assert_eq!(titles(&store, &sources), ["First"], "in the file as well");
    assert_eq!(elsewhere(&file), BTreeMap::from([(login, "p12.example.org".to_owned())]));

    // It is at another address of the same server, which cannot answer there at first.
    to("/new");
    server.0.lock().unwrap().fails = Some(("/new/dav/home/work/", 503));
    store.refresh(&sources, 2 * PERIOD, &FREE.into(), password);
    assert_eq!(titles(&store, &sources), ["First"]);
    server.0.lock().unwrap().fails = None;
    store.refresh(&sources, 3 * PERIOD, &FREE.into(), password);
    assert_eq!(titles(&store, &sources), ["First"], "once, and not at both addresses");
    assert!(elsewhere(&file).is_empty());
}

#[test]
fn a_way_that_begins_to_cost_ends_a_sync_between_two_requests() {
    let secret = secret();
    let server = Server::start(&secret);
    server.put("one", "First");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("calendar.json");
    let link = format!("{}/a.ics", server.address());
    let login = Login { url: server.address(), user: USER.into() };
    let sources = Sources { links: vec![link], accounts: vec![login], ..Sources::default() };
    let password = |_: &Login| Some(Zeroizing::new(secret.clone()));
    let all = [
        "GET /a.ics",
        "PROPFIND /.well-known/caldav",
        "PROPFIND /dav/",
        "PROPFIND /dav/me/",
        "PROPFIND /dav/home/",
        "REPORT /dav/home/work/",
        "REPORT /dav/home/work/ 1",
    ];
    for after in 1..all.len() {
        std::fs::remove_file(&file).ok();
        let way = Way::from(FREE);
        let mut shelf = server.0.lock().unwrap();
        (shelf.met, shelf.costs) = (0, Some((after, way.clone())));
        drop(shelf);
        let mut store = Store::open(file.clone());
        store.refresh(&sources, 0, &way, password);
        assert_eq!(server.asked(), all[..after]);
        store.refresh(&sources, 0, &way, password);
        assert!(server.asked().is_empty(), "it costs");

        // The subscription has failed and the account was not asked to its end. Each is asked once when the way is back.
        way.hear(FREE);
        assert!(way.is_back());
        store.retry();
        let mut store = Store::open(file.clone());
        store.refresh(&sources, 60, &way, password);
        assert_eq!(server.asked(), all, "after {after}");
        assert_eq!(titles(&store, &sources), ["First"]);
        store.refresh(&sources, 120, &way, password);
        assert!(server.asked().is_empty());
    }
}

#[test]
fn a_retry_waits_for_the_keyring_also_in_the_file() {
    let secret = secret();
    let server = Server::start(&secret);
    server.put("one", "First");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("calendar.json");
    let login = Login { url: server.address(), user: USER.into() };
    let sources = Sources { accounts: vec![login], ..Sources::default() };
    let password = |_: &Login| Some(Zeroizing::new(secret.clone()));
    server.0.lock().unwrap().fails = Some(("/.well-known/caldav", 503));
    Store::open(file.clone()).refresh(&sources, 0, &FREE.into(), password);
    server.0.lock().unwrap().fails = None;
    server.asked();

    let mut store = Store::open(file.clone());
    store.retry();
    store.refresh(&sources, 60, &FREE.into(), |_| None);
    assert!(server.asked().is_empty(), "the keyring is locked");
    let mut store = Store::open(file.clone());
    assert_eq!(store.due(&sources, 120).count(), 1);
    store.refresh(&sources, 120, &FREE.into(), password);
    assert_eq!(titles(&store, &sources), ["First"]);
}

#[test]
fn where_the_calendars_are_is_kept_until_the_account_works() {
    let secret = secret();
    let server = Server::start(&secret);
    server.put("one", "First");
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("calendar.json");
    let login = Login { url: server.address(), user: USER.into() };
    let sources = Sources { accounts: vec![login.clone()], ..Sources::default() };
    let password = |_: &Login| Some(Zeroizing::new(secret.clone()));
    let mut store = Store::open(file.clone());
    assert!(elsewhere(&file).is_empty());
    server.0.lock().unwrap().away = Some(("home", "https://p12.example.org".into()));
    store.refresh(&sources, 0, &FREE.into(), password);
    let told = BTreeMap::from([(login, "p12.example.org".to_owned())]);
    assert_eq!(elsewhere(&file), told);
    let mut shelf = server.0.lock().unwrap();
    (shelf.away, shelf.fails) = (None, Some(("/.well-known/caldav", 503)));
    drop(shelf);
    store.refresh(&sources, PERIOD, &FREE.into(), password);
    assert_eq!(elsewhere(&file), told, "an answer that fails says nothing new");
    server.0.lock().unwrap().fails = None;
    store.refresh(&sources, 2 * PERIOD, &FREE.into(), password);
    assert!(elsewhere(&file).is_empty());
    assert_eq!(titles(&store, &sources), ["First"]);
}

#[test]
fn a_server_on_this_machine_is_not_asked_through_a_proxy() {
    const CHILD: &str = "CALENDARS_WITH_A_PROXY";
    let secret = secret();
    let server = Server::start(&secret);
    if std::env::var_os(CHILD).is_some() {
        let sync = |address: &str| sync(address, (USER, &secret), &mut Calendars::new(), &FREE.into());
        assert_eq!(sync(&server.address()), Ok(()));
        // This one hangs up on everybody. That it was met is enough.
        let encrypted = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = format!("https://{}", encrypted.local_addr().unwrap());
        let (tells, met) = channel();
        thread::spawn(move || encrypted.incoming().for_each(|_| tells.send(()).unwrap()));
        assert_eq!(sync(&address), Err(WebError::Unreachable));
        return met.try_recv().expect("somebody else was asked");
    }
    let proxy = Server::start(&secret);
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "a_server_on_this_machine_is_not_asked_through_a_proxy"]).env(CHILD, "1");
    for name in ["ALL_PROXY", "HTTP_PROXY", "HTTPS_PROXY"] {
        child.env(name, proxy.address()).env(name.to_lowercase(), proxy.address());
    }
    let ended = child.env_remove("NO_PROXY").env_remove("no_proxy").output().unwrap();
    assert_eq!(proxy.0.lock().unwrap().met, 0, "the proxy was asked");
    assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stdout));
}

#[test]
fn the_password_of_an_account_is_in_the_keyring() {
    let machine = Fake::start();
    block_on(async {
        let safe = Arc::new(Mutex::new(Safe::default()));
        let _keyring = keyring::keyring(&machine.address, &safe).await;
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let login = Login { url: "https://dav.example.org".into(), user: USER.into() };
        let secret = secret();
        assert_eq!(login.password(&bus).await.unwrap(), (None, false));
        login.save(&bus, &secret).await.unwrap();
        let (kept, _) = login.password(&bus).await.unwrap();
        assert_eq!(*kept.unwrap(), secret);
        let (attributes, _) = safe.lock().unwrap().kept.clone().unwrap();
        assert_eq!(attributes["url"], login.url);
        assert!(!attributes.values().any(|value| value.contains(&secret)));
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
            until(Link { online: false, metered: true }).await;
            set(70, 4);
            until(FREE).await;
            set(70, 0);
            until(Link { online: true, metered: true }).await;
            set(70, 2);
            until(FREE).await;
            set(70, 1);
            until(Link { online: true, metered: true }).await;
            set(70, 4);
            until(FREE).await;
        };
        or(test, follows).await;
    });
}

#[test]
fn a_way_that_cannot_be_read_is_not_free_until_it_can() {
    const PATH: &str = "/org/freedesktop/NetworkManager";
    const NAME: &str = "org.freedesktop.NetworkManager";
    let machine = Fake::start();
    let value = |value: u32| OwnedValue::try_from(Value::from(value)).unwrap();
    let free = || HashMap::from([("State".to_owned(), value(70)), ("Metered".to_owned(), value(4))]);
    machine.put(PATH, NAME, free());
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let (hears, heard) = async_channel::unbounded();
        let follows = async {
            online::follow(&bus, |link| hears.try_send(link).unwrap()).await;
            panic!("the bus has gone");
        };
        let test = async {
            let next = async || soon("the link", heard.recv()).await.unwrap();
            assert_eq!(next().await, FREE);
            // It tells of a change and has no answer to what that is.
            machine.forget(PATH, NAME);
            machine.put(PATH, "org.example.Other", HashMap::new());
            assert_eq!(next().await, Link::UNKNOWN);
            machine.put(PATH, NAME, free());
            assert_eq!(next().await, FREE, "the same as before the failure");
        };
        or(test, follows).await;
    });
}

#[test]
fn a_way_that_nobody_tells_of_any_more_is_not_free() {
    let machine = Fake::start();
    let value = |value: u32| OwnedValue::try_from(Value::from(value)).unwrap();
    let new = HashMap::from([("State".to_owned(), value(70)), ("Metered".to_owned(), value(4))]);
    machine.put("/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", new);
    let mut heard = Vec::new();
    block_on(async {
        let bus = Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let mut machine = Some(machine);
        let follows = online::follow(&bus, |link| {
            heard.push(link);
            // The bus ends with it.
            machine.take();
        });
        soon("the end of the bus", follows).await;
    });
    assert_eq!((heard.first(), heard.last()), (Some(&FREE), Some(&Link::UNKNOWN)));
    assert!(!Link::UNKNOWN.is_free());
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
