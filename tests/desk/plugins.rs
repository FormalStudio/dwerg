//! The weather and the calendar in the real shell: installed while it runs, with an answer of the server that was kept and
//! an ICS file of the test's.

use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use dwerg_comp::control;
use dwerg_test::{Image, Report, Role, budget, golden, probe, program, root};

use crate::{notices::Bus, stage::*};

const NOW: &str = "STAGE_NOW=2026-12-24T10:10:00Z";
const ADDRESS: &str = "https://api.open-meteo.com/v1/forecast?latitude=40.7,27.7&longitude=-74.0,85.3&current=temperature_2m,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=4";
const EVENTS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Office closed\r\nDTSTART;VALUE=DATE:20261224\r\nDTEND;VALUE=DATE:20261226\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:2\r\nSUMMARY:Lunch with Ana at the harbour\\, the one beside the old lighthouse\r\nDTSTART:20261224T123000Z\r\nDTEND:20261224T140000Z\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:3\r\nSUMMARY:Choir\r\nDTSTART:20261203T190000Z\r\nDTEND:20261203T203000Z\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// Turns the plugins on in a shell that is open, with what the user has chosen for each.
fn enable(stage: &Stage, plugins: &[(&str, &str)]) {
    let chosen = stage.folder().join("config/dwerg/plugins");
    fs::create_dir_all(&chosen).unwrap();
    for (id, settings) in plugins {
        fs::write(chosen.join(format!("{id}.toml")), settings).unwrap();
        let source = root().join("plugins").join(id).canonicalize().unwrap();
        for (action, value) in [("install", source.to_str().unwrap()), ("enable", id)] {
            let mut plugin = Command::new(program("dwerg-plugin"));
            assert!(plugin.env("XDG_DATA_HOME", stage.folder()).args([action, value]).status().unwrap().success());
        }
    }
}

/// What Open-Meteo said, as if it had just come. Its days are of 2099, so they are always days to come.
fn keep_forecast(cache: &std::path::Path) {
    let mut forecast = fs::read_to_string(root().join("crates/dwerg-plugin-host/tests/open-meteo.json")).unwrap();
    for (from, to) in [
        ("2026-12-30", "2000-01-01"),
        ("2026-12-31", "2099-12-28"),
        ("2027-01-01", "2099-12-29"),
        ("2027-01-02", "2099-12-30"),
    ] {
        forecast = forecast.replace(&format!("\"{from}\""), &format!("\"{to}\""));
    }
    let folder = cache.join("dwerg/plugins");
    fs::create_dir_all(&folder).unwrap();
    let now = seconds();
    let kept = format!("{{\"{ADDRESS}\":{{\"tried\":{now},\"at\":{now},\"body\":{forecast}}}}}");
    fs::write(folder.join("weather.json"), kept).unwrap();
}

fn calendar(stage: &Stage) -> Image {
    let report = stage.desk.report();
    let popup = report.surfaces.iter().find(|surface| surface.name == "calendar").expect("a calendar");
    let [x, y, width, _] = popup.rect.unwrap().map(|side| side.round() as u32);
    stage.desk.capture(1).part((x - 12, y - 12, width + 24, 960))
}

#[test]
fn the_calendar_menu_has_the_days_events_and_the_weather() {
    let cache = tempfile::tempdir().unwrap();
    keep_forecast(cache.path());
    let ics = cache.path().join("home.ics");
    fs::write(&ics, EVENTS).unwrap();
    let kept = format!("XDG_CACHE_HOME={}", cache.path().display());
    let mut wrong = Vec::new();
    for scheme in ["dark", "light"] {
        let settings = format!(
            "appearance.style = '{scheme}'\nclock.world-clocks = ['America/New_York', 'Asia/Kathmandu']\nclock.first-day = 'monday'\nclock.format = '24h'"
        );
        let environment = ["STAGE_PLUGINS=1", NOW, "TZ=UTC", &kept];
        let stage = Scene { settings: &settings, environment: &environment, ..Scene::default() }.open();
        let bar = || stage.bar(1, 32);
        let empty = bar();
        let files = format!("files = ['{}']\nreminders = false", ics.display());
        enable(&stage, &[("calendar", &files), ("weather", "bar = true\nunits = 'celsius'")]);
        stage.rest(|_| bar() != empty);
        let with_weather = bar();
        stage.desk.control(&control::Command::Toggle { name: "calendar".into() });
        let is_open =
            |report: &Report| report.surfaces.iter().any(|surface| surface.name == "calendar" && surface.open);
        stage.desk.until("the calendar opens", is_open);
        stage.rest(is_open);
        let mut pictures = vec![calendar(&stage)];
        // The day of today, the one after it, and the one a week later, which is in the next month.
        for keys in [&[TAB; 4][..], &[RIGHT], &[DOWN]] {
            keys.iter().for_each(|key| stage.press(*key));
            stage.rest(is_open);
            pictures.push(calendar(&stage));
        }
        wrong.extend(golden::check("4B", &format!("bar-{scheme}"), &with_weather).err());
        wrong.extend(golden::check("4B", &format!("calendar-{scheme}"), &Image::row(&pictures)).err());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_reminder_is_a_banner_when_its_time_has_come() {
    let there = Bus::start();
    let folder = tempfile::tempdir().unwrap();
    let ics = folder.path().join("home.ics");
    let address = &there.address;
    let environment = [
        "STAGE_PLUGINS=1".to_owned(),
        "STAGE_BANNER=60000".into(),
        "TZ=UTC".into(),
        format!("STAGE_SESSION_BUS={address}"),
        format!("DBUS_SESSION_BUS_ADDRESS={address}"),
        format!("XDG_CACHE_HOME={}", folder.path().display()),
    ];
    let environment: Vec<_> = environment.iter().map(String::as_str).collect();
    let stage = Scene { settings: "clock.format = '24h'", environment: &environment, ..Scene::default() }.open();
    let _app = there.app();
    let due = seconds() + 12;
    let time = |at: u64| {
        let date =
            Command::new("date").args(["--utc", "--date", &format!("@{at}"), "+%Y%m%dT%H%M%SZ"]).output().unwrap();
        String::from_utf8(date.stdout).unwrap().trim().to_owned()
    };
    let event = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Ferry to La Graciosa\r\nLOCATION:Órzola\r\nDTSTART:{}\r\nDTEND:{}\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        time(due + 900),
        time(due + 2700)
    );
    fs::write(&ics, event).unwrap();
    enable(&stage, &[("calendar", &format!("files = ['{}']", ics.display()))]);
    let is_open =
        |report: &Report| report.surfaces.iter().any(|surface| surface.role == u32::from(Role::Banner) && surface.open);
    stage.desk.until("the reminder comes", is_open);
    assert!(seconds() >= due, "it came {} seconds too early", due - seconds());
    stage.settle();
    // All of it, with its button.
    stage.point(960., 80.);
    stage.settle();
    // The time of the event is in it, so no two pictures are the same.
    let picture: PathBuf = root().join("artifacts/golden/4B").join(std::env::consts::ARCH).join("reminder.png");
    golden::write(&picture, &stage.desk.capture(1).part((660, 0, 600, 240))).unwrap();
}

/// The processor time of one answer in ms, with that of the process that gives it.
#[allow(clippy::zombie_processes, reason = "wait4 is what waits for it, since it also says what it used")]
fn answer(id: &str, name: &str, input: &str) -> f64 {
    let script = fs::read_to_string(root().join("plugins").join(id).join("main.js")).unwrap();
    let mut host = Command::new(program("dwerg-plugin-host"));
    #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
    let mut host = host.args(["--call", name]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    host.stdin.take().unwrap().write_all(format!("{script}\0{input}").as_bytes()).unwrap();
    let (mut status, mut usage) = (0, std::mem::MaybeUninit::<libc::rusage>::zeroed());
    // SAFETY: both are writable, and nobody else waits for this child.
    let ended = unsafe { libc::wait4(host.id() as i32, &mut status, 0, usage.as_mut_ptr()) };
    assert_eq!((ended, status), (host.id() as i32, 0), "{id} has no answer to {name}");
    // SAFETY: all zeroes is one, and the kernel has written it.
    let usage = unsafe { usage.assume_init() };
    let ms = |time: libc::timeval| time.tv_sec as f64 * 1e3 + time.tv_usec as f64 / 1e3;
    ms(usage.ru_utime) + ms(usage.ru_stime)
}

#[test]
fn an_answer_of_each_plugin_takes_little_of_the_processor() {
    let forecast = fs::read_to_string(root().join("crates/dwerg-plugin-host/tests/open-meteo.json")).unwrap();
    let settings = r#"{"cities":true,"here":false,"units":"auto","bar":true,"reminders":true,"lead":"10"}"#;
    let places = r#"[{"name":"New York","latitude":40.7,"longitude":-74.0},{"name":"Kathmandu","latitude":27.7,"longitude":85.3}]"#;
    let events = vec![r#"{"starts":1798613100,"allDay":false,"alarms":[1798612200]}"#; 2000].join(",");
    let input = format!(
        r#"{{"now":1798613100,"locale":{{"measurement":"C"}},"settings":{settings},"places":{places},"location":null,"answers":[{{"at":1798613100,"body":{forecast}}}],"events":[{events}]}}"#
    );
    for (id, name) in [("weather", "requests"), ("weather", "view"), ("calendar", "view"), ("calendar", "reminders")] {
        let mut times: Vec<_> = (0..9).map(|_| answer(id, name, &input)).collect();
        times.sort_by(f64::total_cmp);
        println!("{id} {name}: {times:?} ms");
        budget!("4B", "plugin-call", times[4]);
    }
}

#[test]
fn both_plugins_rest_when_nothing_is_due() {
    let there = Bus::start();
    let cache = tempfile::tempdir().unwrap();
    keep_forecast(cache.path());
    let ics = cache.path().join("home.ics");
    fs::write(&ics, EVENTS).unwrap();
    let kept = format!("XDG_CACHE_HOME={}", cache.path().display());
    let bus = format!("DBUS_SESSION_BUS_ADDRESS={}", there.address);
    let settings = "clock.world-clocks = ['America/New_York', 'Asia/Kathmandu']";
    let environment = ["STAGE_PLUGINS=1", NOW, "TZ=UTC", &kept, &bus];
    let stage = Scene { settings, environment: &environment, ..Scene::default() }.open();
    let shell = stage.desk.report().shell.unwrap();
    let before = probe::memory(shell);
    let empty = stage.bar(1, 32);
    enable(&stage, &[("calendar", &format!("files = ['{}']", ics.display())), ("weather", "bar = true")]);
    stage.rest(|_| stage.bar(1, 32) != empty);
    let woken = probe::wakeups(&[shell]);
    println!("{woken:?}");
    budget!("4B", "plugins-wakeups", woken.values().sum::<u64>() as f64);
    let more = (probe::memory(shell) - before).max(0.);
    println!("both plugins: {more} MB");
    budget!("4B", "plugins-memory", more);
}
