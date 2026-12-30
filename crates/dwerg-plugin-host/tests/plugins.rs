//! The plugins of this repository in the real sandbox, with what a shell gives them.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    io::Write,
    process::{Command, Stdio},
};

const WEATHER: &str = include_str!("../../../plugins/weather/main.js");
const CALENDAR: &str = include_str!("../../../plugins/calendar/main.js");
/// What Open-Meteo said on 30 December 2026 of New York and Kathmandu.
const FORECAST: &str = include_str!("open-meteo.json");
const PLACES: &str = r#"[{"name":"New York","latitude":40.71,"longitude":-74.01},{"name":"Kathmandu","latitude":27.72,"longitude":85.32}]"#;
const NOW: i64 = 1_798_613_100;

fn call(name: &str, script: &str, input: &str) -> Option<String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dwerg-plugin-host"))
        .args(["--call", name])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // One that refuses the call does not read all of it.
    let _ = child.stdin.take().unwrap().write_all(format!("{script}\0{input}").as_bytes());
    let output = child.wait_with_output().unwrap();
    output.status.success().then(|| String::from_utf8(output.stdout).unwrap())
}

fn weather(places: &str, answers: &str, now: i64, units: &str, measurement: &str) -> String {
    format!(
        r#"{{"now":{now},"locale":{{"measurement":"{measurement}"}},"settings":{{"cities":true,"here":false,"units":"{units}","bar":true}},"places":{places},"location":null,"answers":{answers}}}"#
    )
}

#[test]
fn the_weather_asks_once_for_all_places_and_reads_the_recorded_answer() {
    let asked = call("requests", WEATHER, &weather(PLACES, "[]", NOW, "auto", "es_ES.UTF-8")).unwrap();
    assert_eq!(
        asked.matches("https://api.open-meteo.com/v1/forecast?latitude=40.7,27.7&longitude=-74.0,85.3&").count(),
        1
    );
    assert_eq!(call("requests", WEATHER, &weather("[]", "[]", NOW, "auto", "C")).unwrap(), "[]");

    let answers = format!(r#"[{{"at":{NOW},"body":{FORECAST}}}]"#);
    let view = |units, measurement| call("view", WEATHER, &weather(PLACES, &answers, NOW, units, measurement)).unwrap();
    let metric = view("auto", "es_ES.UTF-8");
    let row = |icon, title, detail, value| {
        format!(r#"{{"icon":"{icon}","title":"{title}","detail":"{detail}","value":"{value}""#)
    };
    for wanted in [
        row("weather-overcast-symbolic", "New York", "Overcast", "4°"),
        row("weather-overcast-symbolic", "Thursday", "Overcast", "7° / 0°"),
        row("weather-snow-symbolic", "Saturday", "Snow", "5° / 1°"),
        row("weather-clear-symbolic", "Kathmandu", "Clear", "19°"),
        r#""bar":{"icon":"weather-overcast-symbolic","text":"4°","label":"New York, Overcast, 4°"}"#.to_owned(),
    ] {
        assert!(metric.contains(&wanted), "{wanted} is not in {metric}");
    }
    assert!(!metric.contains("Wednesday"), "today is the first row");
    assert!(view("auto", "en_US.UTF-8").contains(r#""text":"38°""#));
    assert!(view("celsius", "en_US.UTF-8").contains(r#""text":"4°""#));
    assert!(view("fahrenheit", "es_ES.UTF-8").contains(r#""text":"38°""#));
}

#[test]
fn the_weather_says_nothing_without_an_answer_or_with_an_old_one() {
    let view = |answers: &str, now| call("view", WEATHER, &weather(PLACES, answers, now, "auto", "C")).unwrap();
    assert_eq!(view("[null]", NOW), "{}");
    assert_eq!(view("[]", NOW), "{}");
    let answers = format!(r#"[{{"at":{NOW},"body":{FORECAST}}}]"#);
    assert_ne!(view(&answers, NOW + 6 * 3600), "{}");
    assert_eq!(view(&answers, NOW + 6 * 3600 + 1), "{}");
}

#[test]
fn the_calendar_reminds_by_the_events_alarms_or_the_lead_time() {
    let events = r#"[{"starts":10000,"allDay":false,"alarms":[9100,4000]},{"starts":20000,"allDay":false,"alarms":[]},{"starts":30000,"allDay":true,"alarms":[]}]"#;
    let reminders = |on: bool, lead: &str| {
        let input = format!(r#"{{"now":0,"settings":{{"reminders":{on},"lead":"{lead}"}},"events":{events}}}"#);
        call("reminders", CALENDAR, &input).unwrap()
    };
    let own = r#"{"event":0,"at":4000},{"event":0,"at":9100}"#;
    assert_eq!(reminders(true, "10"), format!(r#"[{own},{{"event":1,"at":19400}}]"#));
    assert_eq!(reminders(true, "0"), format!(r#"[{own},{{"event":1,"at":20000}}]"#));
    assert_eq!(reminders(true, "never"), format!("[{own}]"));
    assert_eq!(reminders(false, "10"), "[]");
    // A year with more than fits in an answer has the next ones.
    let many: Vec<_> =
        (0..2000).rev().map(|at| format!(r#"{{"starts":{},"allDay":false,"alarms":[]}}"#, at * 3600)).collect();
    let settings = r#"{"reminders":true,"lead":"0"}"#;
    let input = format!(r#"{{"now":3600000,"settings":{settings},"events":[{}]}}"#, many.join(","));
    let next = call("reminders", CALENDAR, &input).unwrap();
    assert_eq!(next.matches("event").count(), 200);
    assert!(next.starts_with(r#"[{"event":1022,"at":3517200},{"event":1021,"at":3520800}"#), "{next}");
    assert_eq!(call("view", CALENDAR, "{}").unwrap(), r#"{"agenda":true}"#);
}

#[test]
fn a_call_is_one_of_three_and_has_a_bounded_input_and_answer() {
    let echo = "function view(input) { return input }";
    assert_eq!(call("view", echo, r#"{"a":"é"}"#).unwrap(), r#"{"a":"é"}"#);
    assert!(call("panel", echo, "{}").is_none());
    assert!(call("eval", echo, "{}").is_none());
    assert!(call("view", echo, "not JSON").is_none());
    assert!(call("view", echo, "{}\0{}").is_none());
    assert!(call("view", echo, &format!("\"{}\"", "a".repeat(256 * 1024))).is_none());
    assert!(call("view", "function view() { return 'a'.repeat(32 * 1024) }", "{}").is_none());
    assert!(call("view", "function view() { for (;;) {} }", "{}").is_none());
    assert!(call("view", "function view() {}", "{}").is_none(), "nothing is no answer");
}
