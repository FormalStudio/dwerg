//! When the sun rises and sets, by the approximate coordinates of the sun that the United States Naval Observatory gives
//! (<https://aa.usno.navy.mil/faq/sun_approx>). That is within about two minutes below the polar circles.

use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Utc};

/// The middle of the sun is this far from the zenith when its upper edge is on the horizon, with the air's refraction.
const HORIZON: f64 = 90.833;

/// The first day of 2000, whose noon the equations count from.
const J2000: i32 = 730_120;

/// Somewhere on the earth, in degrees to the north and to the east.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// From -90 to 90.
    pub latitude: f64,
    /// From -180 to 180.
    pub longitude: f64,
}

impl Place {
    /// None for what is nowhere on the earth.
    pub fn new(latitude: f64, longitude: f64) -> Option<Self> {
        let is_there =
            latitude.is_finite() && latitude.abs() <= 90. && longitude.is_finite() && longitude.abs() <= 180.;
        is_there.then_some(Self { latitude, longitude })
    }
}

/// What the sun does on a day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Day {
    /// It rises, and sets after that.
    Both(DateTime<Utc>, DateTime<Utc>),
    /// It is night all day long.
    Dark,
    /// The sun stays up.
    Light,
}

/// The day of a place whose noon by the sun is on this date there.
pub fn day(place: Place, date: NaiveDate) -> Day {
    let midnight = date.and_time(chrono::NaiveTime::MIN).and_utc();
    // The equations want the moment itself, and a noon is near enough to both ends of its day.
    let days = f64::from(date.num_days_from_ce() - J2000) - place.longitude / 360.;
    let anomaly = (357.529 + 0.985_600_28 * days).to_radians();
    let mean = 280.459 + 0.985_647_36 * days;
    let longitude = (mean + 1.915 * anomaly.sin() + 0.020 * (2. * anomaly).sin()).to_radians();
    let tilt = (23.439 - 0.000_000_36 * days).to_radians();
    let declination = (tilt.sin() * longitude.sin()).asin();
    let ascension = (tilt.cos() * longitude.sin()).atan2(longitude.cos()).to_degrees();
    // How far the sun is ahead of the clocks, in degrees.
    let ahead = (mean - ascension + 180.).rem_euclid(360.) - 180.;
    let latitude = place.latitude.to_radians();
    let angle = HORIZON.to_radians().cos() / (latitude.cos() * declination.cos()) - latitude.tan() * declination.tan();
    if angle > 1. {
        return Day::Dark;
    }
    if angle < -1. {
        return Day::Light;
    }
    let half = angle.acos().to_degrees();
    let at = |angle: f64| {
        let minutes = 720. - 4. * (place.longitude + angle + ahead);
        midnight + TimeDelta::seconds((minutes * 60.).round() as i64)
    };
    Day::Both(at(half), at(-half))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    fn at(latitude: f64, longitude: f64, date: (i32, u32, u32)) -> Day {
        let date = NaiveDate::from_ymd_opt(date.0, date.1, date.2).unwrap();
        day(Place::new(latitude, longitude).unwrap(), date)
    }

    /// The times are those of the United States Naval Observatory (`aa.usno.navy.mil/api/rstt/oneday`), to the minute.
    #[test]
    fn the_sun_rises_and_sets_when_the_almanac_says() {
        for (place, date, rise, set) in [
            ((51.4769, 0.), (2026, 6, 21), "03:43", "20:21"),
            ((51.4769, 0.), (2026, 12, 21), "08:03", "15:53"),
            ((64.1466, -21.9426), (2026, 3, 20), "07:29", "19:43"),
            ((40.7128, -74.006), (2026, 6, 21), "09:25", "00:31"),
            ((-33.8688, 151.2093), (2026, 12, 21), "18:41", "09:05"),
        ] {
            let Day::Both(rises, sets) = at(place.0, place.1, date) else { panic!("{place:?} has no day") };
            assert!(rises < sets && sets - rises < TimeDelta::hours(24));
            for (got, said) in [(rises, rise), (sets, set)] {
                let said = chrono::NaiveTime::parse_from_str(said, "%H:%M").unwrap();
                let far = (got.time() - said).num_seconds().abs();
                let far = far.min(86_400 - far);
                assert!(far <= 120, "{place:?} on {date:?}: {got} and not {said}");
            }
        }
    }

    #[test]
    fn beyond_the_polar_circle_there_are_days_without_an_end() {
        assert_eq!(at(69.65, 18.96, (2026, 6, 21)), Day::Light);
        assert_eq!(at(69.65, 18.96, (2026, 12, 21)), Day::Dark);
        assert!(matches!(at(69.65, 18.96, (2026, 3, 20)), Day::Both(..)));
    }

    #[test]
    fn a_place_is_on_the_earth() {
        for (latitude, longitude) in [(91., 0.), (0., 181.), (f64::NAN, 0.), (0., f64::INFINITY)] {
            assert_eq!(Place::new(latitude, longitude), None);
        }
    }
}
