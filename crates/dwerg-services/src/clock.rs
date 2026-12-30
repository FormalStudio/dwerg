//! The time as the bar and the calendar write it, and when it is another one.

use std::io;

use async_io::Async;
use chrono::{DateTime, Local, TimeZone};
pub use chrono::{Locale, NaiveDate};
use rustix::{
    fd::OwnedFd,
    io::Errno,
    time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime},
};

/// How the time is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockFormat {
    /// 24 hours or twice 12.
    pub hours_24: bool,
    /// The day and the month before it.
    pub date: bool,
    /// The day of the week before that.
    pub weekday: bool,
    /// The seconds after it.
    pub seconds: bool,
    /// Whose names and whose order.
    pub locale: Locale,
}

impl ClockFormat {
    /// The date and the time as the region writes them.
    pub fn of_region(locale: Locale) -> Self {
        // 13:00 has a 13 only where the day has 24 hours.
        let afternoon = NaiveDate::from_ymd_opt(2026, 12, 24).and_then(|day| day.and_hms_opt(13, 5, 7));
        let hours_24 = afternoon.is_none_or(|time| {
            Local
                .from_local_datetime(&time)
                .earliest()
                .is_none_or(|t| t.format_localized("%X", locale).to_string().contains("13"))
        });
        Self { hours_24, date: true, weekday: false, seconds: false, locale }
    }

    /// What the bar shows at a time.
    pub fn text<Z: TimeZone>(&self, at: &DateTime<Z>) -> String
    where
        Z::Offset: std::fmt::Display,
    {
        let write = |format: &str| at.format_localized(format, self.locale).to_string();
        let mut parts = Vec::new();
        if self.weekday {
            parts.push(write("%a"));
        }
        if self.date {
            parts.push(write(day_and_month(self.locale)));
        }
        let time = match (self.hours_24, self.seconds) {
            (true, false) => "%H:%M",
            (true, true) => "%H:%M:%S",
            (false, false) => "%-I:%M %p",
            (false, true) => "%-I:%M:%S %p",
        };
        let date = parts.join(" ");
        // Some locales have no word for the half of the day.
        let time = write(time).trim_end().to_owned();
        if date.is_empty() { time } else { format!("{date}\u{2002}{time}") }
    }

    /// The same in full, for a screen reader.
    pub fn spoken<Z: TimeZone>(&self, at: &DateTime<Z>) -> String
    where
        Z::Offset: std::fmt::Display,
    {
        let time = if self.hours_24 { "%H:%M" } else { "%-I:%M %p" };
        format!("{}, {}", self.day(at), at.format_localized(time, self.locale))
    }

    /// The day of the month and the month.
    pub fn date(&self, day: NaiveDate) -> String {
        day.format_localized(day_and_month(self.locale), self.locale).to_string()
    }

    /// The day in full.
    pub fn day<Z: TimeZone>(&self, at: &DateTime<Z>) -> String
    where
        Z::Offset: std::fmt::Display,
    {
        let day = if has_month_first(self.locale) { "%A, %B %-d" } else { "%A %-d %B" };
        at.format_localized(day, self.locale).to_string()
    }
}

/// Whether a date has the month before the day in a locale.
pub(crate) fn has_month_first(locale: Locale) -> bool {
    day_and_month(locale).starts_with("%b")
}

/// The day and the month in the locale's order, which its short date shows.
fn day_and_month(locale: Locale) -> &'static str {
    match locale.to_string().get(..2) {
        Some("ja" | "zh") => return "%-m月%-d日",
        Some("ko") => return "%-m월 %-d일",
        _ => {}
    }
    let Some(day) = NaiveDate::from_ymd_opt(2026, 11, 24) else { return "%-d %b" };
    let short = day.format_localized("%x", locale).to_string();
    match (short.find("24"), short.find("11")) {
        (Some(day), Some(month)) if month < day => "%b %-d",
        _ => "%-d %b",
    }
}

/// The locale of the session for dates, from its variables. GNOME's own names of what it does not know.
pub fn locale(variable: impl Fn(&str) -> Option<String>) -> Locale {
    region("LC_TIME", variable)
}

/// The separator between the whole and fractional parts of a number in the session.
pub fn decimal_point(variable: impl Fn(&str) -> Option<String>) -> &'static str {
    let locale = region("LC_NUMERIC", variable);
    pure_rust_locales::locale_match!(locale => LC_NUMERIC::DECIMAL_POINT)
}

/// The name of the session's locale for measurements.
pub fn measurement(variable: impl Fn(&str) -> Option<String>) -> String {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    set("LC_ALL").or_else(|| set("LC_MEASUREMENT")).or_else(|| set("LANG")).unwrap_or_default()
}

fn region(category: &str, variable: impl Fn(&str) -> Option<String>) -> Locale {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    let named = set("LC_ALL").or_else(|| set(category)).or_else(|| set("LANG")).unwrap_or_default();
    let (name, modifier) = named.split_once('@').map_or((&*named, None), |(name, modifier)| (name, Some(modifier)));
    let name = name.split('.').next().unwrap_or_default();
    let exact = modifier.and_then(|modifier| Locale::try_from(&*format!("{name}@{modifier}")).ok());
    exact.or_else(|| Locale::try_from(name).ok()).unwrap_or(Locale::en_US)
}

/// A time where the user is.
pub type Moment = DateTime<Local>;

/// The time where the user is.
pub fn now() -> Moment {
    Local::now()
}

/// Waits for the start of each minute or second. It is never early and does not drift, and somebody who sets the clock,
/// or a computer that wakes from sleep, ends a wait too.
pub struct Ticks(Async<OwnedFd>);

impl Ticks {
    /// A timer that has not been asked yet.
    pub fn new() -> io::Result<Self> {
        let flags = TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC;
        Ok(Self(Async::new(timerfd_create(TimerfdClockId::Realtime, flags)?)?))
    }

    /// Returns when the next minute begins, or the next second.
    pub async fn next(&self, seconds: bool) -> io::Result<()> {
        self.next_with(seconds, |timer, flags, once| timerfd_settime(timer, flags, once).map(drop)).await
    }

    async fn next_with(
        &self,
        seconds: bool,
        set: impl FnOnce(&OwnedFd, TimerfdTimerFlags, &Itimerspec) -> rustix::io::Result<()>,
    ) -> io::Result<()> {
        let now = Local::now().timestamp();
        let step = if seconds { 1 } else { 60 };
        let next = Timespec { tv_sec: (now.div_euclid(step) + 1) * step, tv_nsec: 0 };
        let once = Itimerspec { it_interval: Timespec { tv_sec: 0, tv_nsec: 0 }, it_value: next };
        let flags = TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET;
        match set(self.0.get_ref(), flags, &once) {
            // Somebody set the clock just now. The timer runs all the same.
            Ok(()) | Err(Errno::CANCELED) => {}
            Err(error) => return Err(error.into()),
        }
        let read = |timer: &OwnedFd| match rustix::io::read(timer, &mut [0; 8]) {
            Ok(_) | Err(Errno::CANCELED) => Ok(()),
            Err(error) => Err(error.into()),
        };
        self.0.read_with(read).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 24, 13, 5, 7).unwrap()
    }

    #[test]
    fn each_region_has_its_order_its_names_and_its_hours() {
        let text = |locale| ClockFormat { weekday: true, ..ClockFormat::of_region(locale) }.text(&at());
        assert_eq!(text(Locale::en_US), "Thu Dec 24\u{2002}1:05 PM");
        assert_eq!(text(Locale::en_GB), "Thu 24 Dec\u{2002}13:05");
        assert_eq!(text(Locale::es_ES), "jue 24 dic\u{2002}13:05");
        assert_eq!(text(Locale::ja_JP), "木 12月24日\u{2002}13:05");
    }

    #[test]
    fn parts_that_are_off_leave_no_gap() {
        let bare = ClockFormat { date: false, ..ClockFormat::of_region(Locale::en_GB) };
        assert_eq!(bare.text(&at()), "13:05");
        assert_eq!(ClockFormat { seconds: true, ..bare }.text(&at()), "13:05:07");
    }

    #[test]
    fn a_reader_hears_the_whole_day() {
        let spoken = |locale| ClockFormat::of_region(locale).spoken(&at());
        assert_eq!(spoken(Locale::en_US), "Thursday, December 24, 1:05 PM");
        assert_eq!(spoken(Locale::nl_NL), "donderdag 24 december, 13:05");
    }

    #[test]
    fn the_session_says_the_locale() {
        let of = |set: &[(&str, &str)]| {
            locale(|name| set.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()))
        };
        assert_eq!(of(&[("LANG", "nl_NL.UTF-8"), ("LC_TIME", "es_ES.UTF-8")]), Locale::es_ES);
        assert_eq!(of(&[("LANG", "nl_NL.UTF-8"), ("LC_ALL", "")]), Locale::nl_NL);
        assert_eq!(of(&[("LANG", "C.UTF-8")]), Locale::en_US);
        assert_eq!(of(&[]), Locale::en_US);
    }

    #[test]
    fn numbers_have_their_own_region() {
        let of = |variables: &[(&str, &str)]| {
            decimal_point(|name| variables.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()))
        };
        assert_eq!(of(&[("LANG", "es_ES.UTF-8")]), ",");
        assert_eq!(of(&[("LC_TIME", "es_ES.UTF-8"), ("LANG", "en_US.UTF-8")]), ".");
        assert_eq!(of(&[("LC_NUMERIC", "es_ES.UTF-8"), ("LANG", "en_US.UTF-8")]), ",");
        assert_eq!(of(&[("LC_ALL", "C"), ("LC_NUMERIC", "es_ES.UTF-8")]), ".");
        assert_eq!(of(&[("LC_NUMERIC", "unknown"), ("LANG", "es_ES.UTF-8")]), ".");
        assert_eq!(of(&[]), ".");
    }

    #[test]
    fn a_second_begins_on_time() {
        let ticks = Ticks::new().unwrap();
        async_io::block_on(ticks.next(true)).unwrap();
        assert!(Local::now().timestamp_subsec_millis() < 500);
    }

    #[test]
    fn a_clock_that_is_set_while_the_timer_is_does_not_end_it() {
        let ticks = Ticks::new().unwrap();
        // As the kernel does it: the timer is set, and the answer is that the clock was too.
        let set = |timer: &OwnedFd, flags, once: &Itimerspec| {
            timerfd_settime(timer, flags, once)?;
            Err(Errno::CANCELED)
        };
        async_io::block_on(ticks.next_with(true, set)).unwrap();
        assert!(Local::now().timestamp_subsec_millis() < 500);
        let broken = async_io::block_on(ticks.next_with(true, |_, _, _| Err(Errno::INVAL)));
        assert!(broken.is_err(), "another mistake is one");
    }
}
