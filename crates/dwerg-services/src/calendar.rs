//! The months of the calendar as the user's region has them, and how long ago something was.

pub use chrono::Weekday;
use chrono::{DateTime, Datelike, Days, Local, Locale, Months, NaiveDate};

use crate::clock::has_month_first;

/// The month that a calendar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month(NaiveDate);

/// A row of a month.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Week {
    /// Which of the year it is, by ISO 8601.
    pub number: u32,
    /// Its days, from the one that a week begins with in the region.
    pub days: [Day; 7],
}

/// A day of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    /// The day.
    pub date: NaiveDate,
    /// Whether it is one of the month that is shown.
    pub is_of_month: bool,
    /// Whether most people of the region are free on it.
    pub is_free: bool,
}

impl Month {
    /// How many rows every month has, so that the calendar stays as high as it is.
    pub const ROWS: usize = 6;

    /// The month of a day.
    pub fn of(day: NaiveDate) -> Self {
        Self(day.with_day(1).unwrap_or(day))
    }

    /// Its first day.
    pub fn first(self) -> NaiveDate {
        self.0
    }

    /// The one so many months later, or before.
    pub fn step(self, months: i32) -> Self {
        let by = Months::new(months.unsigned_abs());
        let to = if months < 0 { self.0.checked_sub_months(by) } else { self.0.checked_add_months(by) };
        Self(to.unwrap_or(self.0))
    }

    /// Its name, and the year when that is not today's.
    pub fn title(self, today: NaiveDate, locale: Locale) -> String {
        let format = if self.0.year() == today.year() { "%B" } else { "%B %Y" };
        self.0.format_localized(format, locale).to_string()
    }

    /// Its rows. The first has at least one day of the month.
    pub fn weeks(self, locale: Locale) -> [Week; Self::ROWS] {
        self.weeks_from(locale, None)
    }

    /// The same rows with a user-selected first column.
    pub fn weeks_from(self, locale: Locale, start: Option<Weekday>) -> [Week; Self::ROWS] {
        let start = start.unwrap_or_else(|| first_day(locale));
        let first = self.0 - Days::new(self.0.weekday().days_since(start).into());
        let free = free_days(locale);
        std::array::from_fn(|row| {
            let days = std::array::from_fn(|column| {
                let date = first + Days::new((7 * row + column) as u64);
                let is_of_month = (date.year(), date.month()) == (self.0.year(), self.0.month());
                Day { date, is_of_month, is_free: free.contains(&date.weekday()) }
            });
            // The year that has a week's Thursday has the week.
            let number = days.iter().find(|day| day.date.weekday() == Weekday::Thu);
            Week { number: number.map_or(0, |day| day.date.iso_week().week()), days }
        })
    }

    /// What stands over its columns: a letter, and the whole word for a screen reader.
    pub fn headings(self, locale: Locale) -> [(String, String); 7] {
        self.headings_from(locale, None)
    }

    /// The headings for [Self::weeks_from].
    pub fn headings_from(self, locale: Locale, start: Option<Weekday>) -> [(String, String); 7] {
        self.weeks_from(locale, start)[0].days.each_ref().map(|day| {
            let write = |format| day.date.format_localized(format, locale).to_string();
            (
                write("%a").chars().next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default(),
                write("%A"),
            )
        })
    }
}

impl Day {
    /// Its number, in two digits.
    pub fn number(&self) -> String {
        format!("{:02}", self.date.day())
    }

    /// The day in full, for a screen reader.
    pub fn spoken(&self, locale: Locale) -> String {
        self.date.format_localized("%A %x", locale).to_string()
    }
}

/// The day of the week, and the date with its year under it.
pub fn in_full(date: NaiveDate, locale: Locale) -> [String; 2] {
    let day = if has_month_first(locale) { "%B %-d %Y" } else { "%-d %B %Y" };
    ["%A", day].map(|format| date.format_localized(format, locale).to_string())
}

/// The region of a locale, like `ES`.
fn region(locale: Locale) -> String {
    let name = locale.to_string();
    name.split(['_', '@']).nth(1).unwrap_or_default().to_owned()
}

/// The day that a week begins with, by CLDR's `weekData`.
fn first_day(locale: Locale) -> Weekday {
    match &*region(locale) {
        "MV" => Weekday::Fri,
        "AF" | "BH" | "DJ" | "DZ" | "EG" | "IQ" | "IR" | "JO" | "KW" | "LY" | "OM" | "QA" | "SD" | "SY" => Weekday::Sat,
        "AG" | "AS" | "BD" | "BR" | "BS" | "BT" | "BW" | "BZ" | "CA" | "CO" | "DM" | "DO" | "ET" | "GT" | "GU"
        | "HK" | "HN" | "ID" | "IL" | "IN" | "JM" | "JP" | "KE" | "KH" | "KR" | "LA" | "MH" | "MM" | "MO" | "MT"
        | "MX" | "MZ" | "NI" | "NP" | "PA" | "PE" | "PH" | "PK" | "PR" | "PT" | "PY" | "SA" | "SG" | "SV" | "TH"
        | "TT" | "TW" | "UM" | "US" | "VE" | "VI" | "WS" | "YE" | "ZA" | "ZW" => Weekday::Sun,
        _ => Weekday::Mon,
    }
}

/// The weekend, by the same table.
fn free_days(locale: Locale) -> &'static [Weekday] {
    match &*region(locale) {
        "AF" => &[Weekday::Thu, Weekday::Fri],
        "IR" => &[Weekday::Fri],
        "BH" | "DZ" | "EG" | "IL" | "IQ" | "JO" | "KW" | "LY" | "OM" | "QA" | "SA" | "SD" | "SY" | "YE" => {
            &[Weekday::Fri, Weekday::Sat]
        }
        "IN" | "UG" => &[Weekday::Sun],
        _ => &[Weekday::Sat, Weekday::Sun],
    }
}

/// How long ago something was, as roughly as somebody says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ago {
    /// Less than five minutes, or it is still to come by a clock that was set back.
    Now,
    /// So many minutes.
    Minutes(u32),
    /// So many hours.
    Hours(u32),
    /// More than a day and less than two.
    Yesterday,
    /// So many days.
    Days(u32),
    /// So many weeks.
    Weeks(u32),
    /// So many months.
    Months(u32),
    /// So many years.
    Years(u32),
}

impl Ago {
    /// How long before `now` it was.
    pub fn of(at: DateTime<Local>, now: DateTime<Local>) -> Self {
        let minutes = u32::try_from((now - at).num_minutes()).unwrap_or(0);
        let (hours, days) = (minutes / 60, minutes / (24 * 60));
        match days {
            _ if minutes < 5 => Self::Now,
            _ if hours < 1 => Self::Minutes(minutes),
            0 => Self::Hours(hours),
            1 => Self::Yesterday,
            2..15 => Self::Days(days),
            15..56 => Self::Weeks(days / 7),
            56..365 => Self::Months(days / 30),
            _ => Self::Years(days / 365),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    /// The month of `docs/research/gnome/shots/calendar-groups-dark-1.png`.
    #[test]
    fn december_of_2026_is_as_gnome_shows_it() {
        let month = Month::of(day(2026, 12, 25));
        let weeks = month.weeks(Locale::en_US);
        let row = |row: usize| weeks[row].days.each_ref().map(|day| day.number()).join(" ");
        assert_eq!(row(0), "29 30 01 02 03 04 05");
        assert_eq!(row(5), "03 04 05 06 07 08 09");
        assert_eq!(weeks[0].days.map(|day| day.is_of_month), [false, false, true, true, true, true, true]);
        assert_eq!(weeks[1].days.map(|day| day.is_free), [true, false, false, false, false, false, true]);
        assert_eq!(month.headings(Locale::en_US).map(|(letter, _)| letter).concat(), "SMTWTFS");
        assert_eq!(month.headings(Locale::es_ES)[0].1, "lunes");
    }

    #[test]
    fn a_chosen_first_day_changes_both_the_dates_and_the_headings() {
        let month = Month::of(day(2026, 12, 25));
        let first = Some(Weekday::Mon);
        let week = &month.weeks_from(Locale::en_US, first)[0];
        assert_eq!(week.days[0].date, day(2026, 11, 30));
        assert_eq!(month.headings_from(Locale::en_US, first)[0].1, "Monday");
        assert!(week.days[5].is_free && week.days[6].is_free);
    }

    #[test]
    fn a_week_begins_and_ends_as_the_region_has_it() {
        let month = Month::of(day(2026, 12, 25));
        let first = |locale| month.weeks(locale)[0].days[0].date.weekday();
        assert_eq!(
            [Locale::en_US, Locale::es_ES, Locale::ar_EG].map(first),
            [Weekday::Sun, Weekday::Mon, Weekday::Sat]
        );
        let free = |locale| month.weeks(locale)[0].days.into_iter().filter(|day| day.is_free).count();
        assert_eq!([Locale::es_ES, Locale::he_IL, Locale::hi_IN].map(free), [2, 2, 1]);
        for locale in [Locale::en_US, Locale::es_ES, Locale::ar_EG] {
            for months in -40..40 {
                let shown = month.step(months);
                let weeks = shown.weeks(locale);
                assert!(weeks[0].days.iter().any(|day| day.date == shown.0), "{shown:?} in {locale:?}");
                let all = weeks.iter().flat_map(|week| week.days).filter(|day| day.is_of_month).count();
                assert!((28..=31).contains(&all), "{shown:?} has {all} days");
            }
        }
    }

    #[test]
    fn a_week_has_the_number_of_its_thursday() {
        let numbers = |locale| Month::of(day(2027, 1, 1)).weeks(locale).map(|week| week.number);
        assert_eq!(numbers(Locale::es_ES), [53, 1, 2, 3, 4, 5]);
        assert_eq!(numbers(Locale::en_US), [53, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_month_of_another_year_says_which() {
        let today = day(2026, 12, 25);
        let month = Month::of(today);
        assert_eq!(month.title(today, Locale::en_US), "December");
        assert_eq!(month.step(1).title(today, Locale::en_US), "January 2027");
        assert_eq!(month.step(-13).title(today, Locale::es_ES), "noviembre 2025");
        assert_eq!(month.step(5).step(-5), month);
    }

    #[test]
    fn something_was_so_long_ago_as_one_says() {
        let now = crate::clock::now();
        let ago = |minutes: i64| Ago::of(now - chrono::TimeDelta::minutes(minutes), now);
        let (hour, day) = (60, 24 * 60);
        assert_eq!([ago(-10), ago(0), ago(4)], [Ago::Now; 3]);
        assert_eq!([ago(5), ago(59)], [Ago::Minutes(5), Ago::Minutes(59)]);
        assert_eq!([ago(hour), ago(day - 1)], [Ago::Hours(1), Ago::Hours(23)]);
        assert_eq!([ago(day), ago(2 * day - 1)], [Ago::Yesterday; 2]);
        assert_eq!([ago(2 * day), ago(14 * day)], [Ago::Days(2), Ago::Days(14)]);
        assert_eq!([ago(15 * day), ago(55 * day)], [Ago::Weeks(2), Ago::Weeks(7)]);
        assert_eq!([ago(56 * day), ago(364 * day)], [Ago::Months(1), Ago::Months(12)]);
        assert_eq!(ago(800 * day), Ago::Years(2));
    }
}
