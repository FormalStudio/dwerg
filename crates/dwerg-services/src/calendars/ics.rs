//! The events of an iCalendar text, each at the times that it takes place.

use std::ops::Range;

use calcard::{
    common::timezone::Tz,
    icalendar::{
        ICalendar, ICalendarAction, ICalendarComponent, ICalendarComponentType, ICalendarParameterName,
        ICalendarParameterValue, ICalendarProperty, ICalendarRelated, ICalendarStatus, ICalendarValue,
        dates::TimeOrDelta,
    },
};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Offset, TimeDelta, TimeZone};

/// A rule may have no end, and may begin in another century.
const MOST_TIMES: usize = 20_000;
/// Outlook's zones begin in 1601.
const MOST_CHANGES: usize = 700;

/// Something in a calendar, at one of its times.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    /// The same for all times of one that recurs.
    pub uid: String,
    /// What it is.
    pub title: String,
    /// Where it is, or nothing.
    pub place: String,
    /// Seconds of the Unix time.
    pub starts: i64,
    /// The first second after it.
    pub ends: i64,
    /// Its first and last day, if it takes whole days.
    pub days: Option<(NaiveDate, NaiveDate)>,
    /// When it wants the user reminded.
    pub alarms: Vec<i64>,
}

impl Event {
    /// Its first and last day where the clock is that of `zone`.
    pub fn span<Z: TimeZone>(&self, zone: &Z) -> Option<(NaiveDate, NaiveDate)> {
        self.days.or_else(|| {
            let day = |at| zone.timestamp_opt(at, 0).earliest().map(|at| at.date_naive());
            Some((day(self.starts)?, day((self.ends - 1).max(self.starts))?))
        })
    }
}

/// The local time zone, for events that have none.
pub fn zone() -> Tz {
    let link = std::fs::read_link(crate::location::ZONE).ok();
    let name = link.as_deref().and_then(|link| link.to_str()?.split_once("zoneinfo/")).map(|(_, name)| name.to_owned());
    std::env::var("TZ").ok().or(name).and_then(|name| name.trim_start_matches(':').parse().ok()).unwrap_or(Tz::UTC)
}

/// All events that are in one of the spans of time, by their start. What cannot be read is left out.
pub fn read(text: &str, zone: Tz, spans: &[Range<i64>]) -> Vec<Event> {
    let mut events: Vec<_> = split(text, spans).iter().flat_map(|one| expand(one, zone, spans)).collect();
    events.sort_by(|a, b| (a.starts, &a.title).cmp(&(b.starts, &b.title)));
    events
}

/// One text for each UID. The crate counts the times of all events together, so an endless one would take them all.
fn split(text: &str, spans: &[Range<i64>]) -> Vec<String> {
    let near = spans.iter().map(|span| span.end).max().unwrap_or_default();
    let mut shared = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
    let mut events: Vec<(String, String)> = Vec::new();
    let mut part = String::new();
    let mut uid = String::new();
    let mut open: Vec<String> = Vec::new();
    // A long line goes on in the next one, after a space.
    let mut lines: Vec<String> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        match (line.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(line.to_owned()),
        }
    }
    for line in &lines {
        let upper = line.get(..line.len().min(12)).unwrap_or_default().to_ascii_uppercase();
        if upper.starts_with("BEGIN:") {
            let name = line[6..].trim().to_ascii_uppercase();
            if name == "VCALENDAR" {
                continue;
            }
            open.push(name);
        }
        if open.is_empty() {
            continue;
        }
        if open.len() == 1 && upper.starts_with("UID") {
            uid = line.split_once(':').map(|(_, uid)| uid.trim().to_owned()).unwrap_or_default();
        }
        // An exception is matched by this number too, and its own is a later one than that of the rule.
        if !(open.len() == 1 && upper.starts_with("SEQUENCE")) {
            part.push_str(line);
            part.push_str("\r\n");
        }
        if upper.starts_with("END:") {
            let closed = open.pop();
            if open.is_empty() {
                let (part, uid) = (std::mem::take(&mut part), std::mem::take(&mut uid));
                match closed.as_deref() {
                    Some("VTIMEZONE") => shared.push_str(&with_known_name(part, near)),
                    Some("VEVENT") => match events.iter_mut().rev().find(|(of, _)| !uid.is_empty() && *of == uid) {
                        Some((_, all)) => all.push_str(&part),
                        None => events.push((uid, part)),
                    },
                    _ => {}
                }
            }
        }
    }
    events.into_iter().map(|(_, part)| format!("{shared}{part}END:VCALENDAR\r\n")).collect()
}

/// The crate goes by the names of zones only. One that a file has made up gets that of a zone whose clocks are changed at
/// the same times around `near`.
fn with_known_name(mut part: String, near: i64) -> String {
    let calendar = |inside: &str| ICalendar::parse(format!("BEGIN:VCALENDAR\r\n{inside}END:VCALENDAR\r\n"));
    if calendar(&part).is_ok_and(|own| own.timezones().any(|zone| zone.timezone().is_some())) {
        return part;
    }
    let mut changes = Vec::new();
    for change in part.split("BEGIN:").skip(2) {
        // As an event, the crate says when it takes place.
        let lines = change.lines().skip(1).take_while(|line| !line.starts_with("END:"));
        let event: String = lines.map(|line| format!("{line}\r\n")).collect();
        let Ok(event) = calendar(&format!("BEGIN:VEVENT\r\n{event}END:VEVENT\r\n")) else { continue };
        let offset = |what| {
            let of = event.components.iter().find_map(|one| one.property(&what))?;
            let Some(ICalendarValue::PartialDateTime(of)) = of.values.first() else { return None };
            let seconds = 3600 * i64::from(of.tz_hour?) + 60 * i64::from(of.tz_minute.unwrap_or_default());
            Some(if of.tz_minus { -seconds } else { seconds })
        };
        let from = offset(ICalendarProperty::Tzoffsetfrom);
        let Some((from, to)) = from.zip(offset(ICalendarProperty::Tzoffsetto)) else { continue };
        let times = event.expand_dates(Tz::UTC, MOST_CHANGES).events;
        changes.extend(times.iter().map(|time| (time.start.timestamp() - from, to)));
    }
    changes.sort_unstable();
    let day = 86_400;
    let near = near - 400 * day..near + 400 * day;
    let grid = near.clone().step_by(20 * 86_400);
    let turns = changes.iter().map(|(at, _)| *at).filter(|at| near.contains(at)).flat_map(|at| [at - 1, at]);
    let wanted: Vec<_> = grid
        .chain(turns)
        .filter_map(|at| {
            let last = changes.partition_point(|(from, _)| *from <= at).checked_sub(1)?;
            Some((at, changes[last].1))
        })
        .collect();
    let alike = |zone: &Tz| {
        let is = |(at, offset): &&(i64, i64)| {
            let there = zone.timestamp_opt(*at, 0).earliest();
            there.is_some_and(|there| i64::from(there.offset().fix().local_minus_utc()) == *offset)
        };
        wanted.iter().filter(is).count()
    };
    let zones = (0..1000).filter_map(Tz::from_id);
    let best = zones.max_by_key(alike).filter(|_| !wanted.is_empty());
    if let (Some(name), Some(end)) = (best.and_then(|zone| zone.name()), part.trim_end().rfind('\n')) {
        part.insert_str(end + 1, &format!("X-LIC-LOCATION:{name}\r\n"));
    }
    part
}

fn text(of: &ICalendarComponent, what: &ICalendarProperty) -> String {
    let value = of.property(what).and_then(|entry| entry.values.first()).and_then(|value| value.as_text());
    let line: String = value.unwrap_or_default().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

/// The instant of a time on the wall. One that a change of the clock leaves out is as much later as the clock jumps.
fn at(wall: NaiveDateTime, zone: Tz) -> Option<i64> {
    let there = |wall: NaiveDateTime| zone.from_local_datetime(&wall).earliest().map(|at| at.timestamp());
    there(wall).or_else(|| Some(there(wall - TimeDelta::hours(3))? + 3 * 3600))
}

fn expand(one: &str, zone: Tz, spans: &[Range<i64>]) -> Vec<Event> {
    let Ok(calendar) = ICalendar::parse(one) else { return Vec::new() };
    let zones = calendar.build_tz_resolver().with_default(zone);
    let last = spans.iter().map(|span| span.end).max().unwrap_or_default();
    let mut events = Vec::new();
    for time in calendar.expand_dates(zone, MOST_TIMES).events {
        let Some(of) = calendar.components.get(time.comp_id as usize) else { continue };
        if of.component_type != ICalendarComponentType::VEvent
            || of.property(&ICalendarProperty::Status).is_some_and(|status| {
                matches!(status.values.first(), Some(ICalendarValue::Status(ICalendarStatus::Cancelled)))
            })
        {
            continue;
        }
        let Some(start) = of.property(&ICalendarProperty::Dtstart) else { continue };
        let is_day = matches!(start.values.first(), Some(ICalendarValue::PartialDateTime(date)) if !date.has_time());
        let own = zones.resolve_or_default(start.tz_id());
        let instant = |time: &DateTime<Tz>| match time.timezone() {
            Tz::Floating => at(time.naive_local(), own),
            _ => Some(time.timestamp()),
        };
        let Some(starts) = instant(&time.start) else { continue };
        if starts >= last {
            continue;
        }
        let has_end = of.has_property(&ICalendarProperty::Dtend) || of.has_property(&ICalendarProperty::Duration);
        let mut days = None;
        let ends = if is_day {
            let first = time.start.naive_local().date();
            let after = match &time.end {
                TimeOrDelta::Time(end) => end.naive_local().date(),
                TimeOrDelta::Delta(length) => first + *length,
            };
            let last = after.pred_opt().unwrap_or(first).max(first);
            days = Some((first, last));
            last.succ_opt().and_then(|day| at(day.and_hms_opt(0, 0, 0)?, zone))
        } else if has_end {
            match &time.end {
                TimeOrDelta::Time(end) => instant(end),
                TimeOrDelta::Delta(length) => Some(starts + length.num_seconds()),
            }
        } else {
            Some(starts)
        };
        let ends = ends.unwrap_or(starts).max(starts);
        if !spans.iter().any(|span| starts < span.end && ends.max(starts + 1) > span.start) {
            continue;
        }
        let title = Some(text(of, &ICalendarProperty::Summary)).filter(|title| !title.is_empty());
        events.push(Event {
            uid: of.uid().unwrap_or_default().to_owned(),
            title: title.unwrap_or_else(|| "Untitled Event".into()),
            place: text(of, &ICalendarProperty::Location),
            starts,
            ends,
            days,
            alarms: alarms(&calendar, of, starts, ends),
        });
    }
    events
}

fn alarms(calendar: &ICalendar, of: &ICalendarComponent, starts: i64, ends: i64) -> Vec<i64> {
    let inside = of.component_ids.iter().filter_map(|id| calendar.components.get(*id as usize));
    let alarms = inside.filter(|part| part.component_type == ICalendarComponentType::VAlarm);
    let when = |alarm: &ICalendarComponent| {
        // Some clients write the action NONE to say that there is no reminder, and a mail is the server's to send.
        let action = alarm.property(&ICalendarProperty::Action).and_then(|action| action.values.first());
        let is_shown =
            matches!(action, None | Some(ICalendarValue::Action(ICalendarAction::Display | ICalendarAction::Audio)));
        let trigger = alarm.property(&ICalendarProperty::Trigger).filter(|_| is_shown)?;
        match trigger.values.first()? {
            ICalendarValue::Duration(length) => {
                let is_end = trigger.params.iter().any(|param| {
                    param.name == ICalendarParameterName::Related
                        && param.value == ICalendarParameterValue::Related(ICalendarRelated::End)
                });
                Some(if is_end { ends } else { starts } + length.to_time_delta()?.num_seconds())
            }
            ICalendarValue::PartialDateTime(date) => Some(date.to_date_time_with_tz(Tz::UTC)?.timestamp()),
            _ => None,
        }
    };
    let mut all: Vec<_> = alarms.filter_map(when).collect();
    all.sort_unstable();
    all.dedup();
    all
}
