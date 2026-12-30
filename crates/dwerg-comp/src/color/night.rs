//! When the displays are warmer, and how far they are on their way to it.

use chrono::{DateTime, Days, FixedOffset, NaiveDate, TimeDelta, Utc};
use dwerg_settings::{Either, Night, NightLight, Times};

use super::sun::{self, Day, Place};

/// How long the light takes to become warm and to come back. It is as it was before when the night ends.
const TURNS: TimeDelta = TimeDelta::minutes(30);

/// How often it is looked at while it turns. In that time it changes by less than anybody sees.
const STEP: TimeDelta = TimeDelta::seconds(20);

/// How long it is never looked at, at most. The clock can be set, and the machine can come into another time zone.
const LOOK: TimeDelta = TimeDelta::minutes(10);

type Local = DateTime<FixedOffset>;

/// How warm it is at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    /// From 0 for the day to 1.
    pub share: f64,
    /// How long that is right.
    pub again: TimeDelta,
}

/// The nights around a moment, one after the other and none touching the next.
fn nights(when: Either<Night, Times>, place: Option<Place>, now: Local) -> Vec<(Local, Local)> {
    let (zone, today) = (*now.offset(), now.date_naive());
    let near = |back: u64, on: u64| {
        let first = today.checked_sub_days(Days::new(back)).unwrap_or(today);
        first.iter_days().take((back + on + 1) as usize)
    };
    let all: Vec<_> = match (when, place) {
        (Either::This(Night::Off), _) | (Either::This(Night::Sun), None) => return Vec::new(),
        (Either::That(times), _) => {
            let at = |date: NaiveDate, minute: u32| {
                let midnight = date.and_time(chrono::NaiveTime::MIN) - zone;
                (midnight.and_utc() + TimeDelta::minutes(minute.into())).with_timezone(&zone)
            };
            let night = |date: NaiveDate| {
                let ends = if times.to > times.from { Some(date) } else { date.succ_opt() };
                Some((at(date, times.from), at(ends?, times.to)))
            };
            near(1, 1).filter_map(night).collect()
        }
        (Either::This(Night::Sun), Some(place)) => {
            // The date of a noon by the sun can be another one than that of the clock.
            let days: Vec<_> = near(2, 2).map(|date| (date, sun::day(place, date))).collect();
            let noon = |date: NaiveDate| {
                let hours = 12. - place.longitude / 15.;
                date.and_time(chrono::NaiveTime::MIN).and_utc() + TimeDelta::seconds((hours * 3600.) as i64)
            };
            let begins = |(date, day): &(NaiveDate, Day)| match day {
                Day::Both(_, sets) => Some(*sets),
                Day::Dark => Some(noon(*date)),
                Day::Light => None,
            };
            let ends = |(date, day): &(NaiveDate, Day)| match day {
                Day::Both(rises, _) => Some(*rises),
                Day::Dark => Some(noon(*date)),
                Day::Light => None,
            };
            let middle = |date: NaiveDate| noon(date) + TimeDelta::hours(12);
            let night = |pair: &[(NaiveDate, Day)]| {
                let (first, next) = (&pair[0], &pair[1]);
                let (from, to): (DateTime<Utc>, DateTime<Utc>) = match (begins(first), ends(next)) {
                    (Some(from), Some(to)) => (from, to),
                    // The first or the last night of a time without any.
                    (Some(from), None) => (from, middle(first.0)),
                    (None, Some(to)) => (middle(first.0), to),
                    (None, None) => return None,
                };
                (from < to).then(|| (from.with_timezone(&zone), to.with_timezone(&zone)))
            };
            days.windows(2).filter_map(night).collect()
        }
    };
    let mut joined: Vec<(Local, Local)> = Vec::new();
    for (from, to) in all {
        match joined.last_mut() {
            Some(last) if last.1 >= from => last.1 = to,
            _ => joined.push((from, to)),
        }
    }
    joined
}

/// The end of the night that is on, or of the next one.
pub fn tomorrow(night: &NightLight, place: Option<Place>, now: Local) -> Option<Local> {
    nights(night.when, place, now).into_iter().map(|(_, to)| to).find(|to| *to > now)
}

/// How warm it is now. `off_until` is what the user has said for this night.
pub fn at(night: &NightLight, place: Option<Place>, off_until: Option<Local>, now: Local) -> Now {
    let bounded = |share, until: Option<TimeDelta>| Now { share, again: until.map_or(LOOK, |until| until.min(LOOK)) };
    if let Some(until) = off_until.filter(|until| *until > now) {
        return bounded(0., Some(until - now));
    }
    let nights = nights(night.when, place, now);
    let Some((from, to)) = nights.into_iter().find(|(_, to)| *to > now) else { return bounded(0., None) };
    if from > now {
        return bounded(0., Some(from - now));
    }
    let turns = TURNS.min((to - from) / 4);
    let (since, left) = (now - from, to - now);
    if since >= turns && left > turns {
        return bounded(1., Some(left - turns));
    }
    let share = since.min(left).num_milliseconds() as f64 / turns.num_milliseconds().max(1) as f64;
    bounded(share.clamp(0., 1.), Some(STEP.min(left)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::time::Duration;

    use dwerg_anim::{Clock, VirtualClock};

    use super::*;

    const MADRID: Place = Place { latitude: 40.4168, longitude: -3.7038 };

    fn light(when: Either<Night, Times>) -> NightLight {
        NightLight { when, ..NightLight::default() }
    }

    fn times(text: &str) -> Either<Night, Times> {
        Either::That(Times::try_from(text.to_owned()).unwrap())
    }

    fn local(text: &str) -> Local {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    /// Lets a virtual clock run for a day from there, only ever looking when it was told to. Gives each change.
    fn a_day(night: &NightLight, place: Option<Place>, from: &str) -> Vec<(String, f64)> {
        let (clock, start) = (VirtualClock::default(), local(from));
        let (mut told, mut looks) = (Vec::<(String, f64)>::new(), 0);
        while clock.now().since_start() < Duration::from_secs(86_400) {
            let now = start + TimeDelta::from_std(clock.now().since_start()).unwrap();
            let Now { share, again } = at(night, place, None, now);
            if told.last().is_none_or(|(_, last)| *last != share) {
                told.push((now.format("%H:%M:%S").to_string(), share));
            }
            assert!(again > TimeDelta::zero() && again <= LOOK, "{now}: {again}");
            clock.advance_to(clock.now() + again.to_std().unwrap());
            looks += 1;
        }
        assert!(looks < 400, "it was looked at {looks} times");
        told
    }

    fn turning_points(told: &[(String, f64)]) -> Vec<(&str, f64)> {
        let whole = |(_, share): &&(String, f64)| *share == 0. || *share == 1.;
        told.iter().filter(whole).map(|(at, share)| (&**at, *share)).collect()
    }

    fn is_smooth(told: &[(String, f64)]) -> bool {
        told.windows(2).all(|pair| (pair[1].1 - pair[0].1).abs() < 0.012)
    }

    #[test]
    fn with_times_of_the_users_own_it_is_warm_between_them() {
        let told = a_day(&light(times("20:00-06:00")), None, "2026-12-29T12:00:00+00:00");
        assert_eq!(turning_points(&told), [("12:00:00", 0.), ("20:30:00", 1.), ("06:00:00", 0.)]);
        assert!(is_smooth(&told), "{told:?}");
        let told = a_day(&light(times("09:00-17:00")), None, "2026-12-29T00:00:00+01:00");
        assert_eq!(turning_points(&told), [("00:00:00", 0.), ("09:30:00", 1.), ("17:00:00", 0.)]);
    }

    #[test]
    fn with_the_sun_it_is_warm_from_sunset_to_sunrise() {
        let night = light(Either::This(Night::Sun));
        let told = a_day(&night, Some(MADRID), "2026-12-29T12:00:00+01:00");
        assert!(is_smooth(&told), "{told:?}");
        let all = turning_points(&told);
        let shares: Vec<_> = all.iter().map(|(_, share)| *share).collect();
        assert_eq!(shares, [0., 1., 0.]);
        let near = |at: &str, from: &str, to: &str| assert!((from..=to).contains(&at), "{at}");
        // By the Naval Observatory it sets at 17:56 there, and rises at 08:38 on the next day.
        near(all[1].0, "18:23:00", "18:29:00");
        near(all[2].0, "08:35:00", "08:41:00");
        assert_eq!(
            at(&night, None, None, local("2026-12-29T23:00:00+00:00")).share,
            0.,
            "it does not guess where it is"
        );
    }

    #[test]
    fn it_is_right_at_once_in_the_middle_of_a_night_and_in_every_zone() {
        let sun = light(Either::This(Night::Sun));
        let sydney = Place { latitude: -33.8688, longitude: 151.2093 };
        assert_eq!(at(&sun, Some(sydney), None, local("2026-12-29T23:00:00+11:00")).share, 1.);
        assert_eq!(at(&sun, Some(sydney), None, local("2026-12-29T02:00:00+11:00")).share, 1.);
        assert_eq!(at(&sun, Some(sydney), None, local("2026-12-29T12:00:00+11:00")).share, 0.);
        assert_eq!(at(&light(times("20:00-06:00")), None, None, local("2026-12-29T01:00:00+11:00")).share, 1.);
    }

    #[test]
    fn where_the_sun_does_not_rise_the_night_has_no_seam() {
        let tromso = Place { latitude: 69.65, longitude: 18.96 };
        let sun = light(Either::This(Night::Sun));
        let told = a_day(&sun, Some(tromso), "2026-12-21T00:00:00+01:00");
        assert_eq!(told, [("00:00:00".to_owned(), 1.)]);
        let told = a_day(&sun, Some(tromso), "2026-06-21T00:00:00+02:00");
        assert_eq!(told, [("00:00:00".to_owned(), 0.)]);
    }

    #[test]
    fn off_until_tomorrow_is_until_the_night_is_over() {
        let night = light(times("20:00-06:00"));
        for said in ["2026-12-29T18:00:00+00:00", "2026-12-29T23:00:00+00:00", "2026-12-30T05:00:00+00:00"] {
            let until = tomorrow(&night, None, local(said));
            assert_eq!(until, Some(local("2026-12-30T06:00:00+00:00")), "said at {said}");
            let share = |at_: &str| at(&night, None, until, local(at_)).share;
            assert_eq!([share("2026-12-30T05:00:00+00:00"), share("2026-12-30T21:00:00+00:00")], [0., 1.]);
        }
        assert_eq!(tomorrow(&light(Either::This(Night::Off)), None, local("2026-12-29T18:00:00+00:00")), None);
    }

    #[test]
    fn a_night_of_minutes_still_becomes_warm_and_ends_in_time() {
        let night = light(times("20:00-20:08"));
        let share = |at_: &str| at(&night, None, None, local(at_)).share;
        let all =
            ["19:59", "20:01", "20:04", "20:07", "20:08"].map(|time| share(&format!("2026-12-29T{time}:00+00:00")));
        assert_eq!(all, [0., 0.5, 1., 0.5, 0.]);
    }
}
