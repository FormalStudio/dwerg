//! The time zones, from the tables and files of the system's tzdata.

use std::{
    collections::HashMap,
    io,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use jiff::{
    Timestamp,
    tz::{Dst, TimeZone},
};

use crate::{folded, map, map::Place};

/// A country, by ISO 3166.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Country {
    /// Its two letters.
    pub code: String,
    /// Its name in English.
    pub name: String,
}

/// A time zone.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    /// Its name, which the system is set to, like `Atlantic/Canary`.
    pub name: String,
    /// The city that it is named after, for people.
    pub city: String,
    /// Where it is used, the country with the most people first.
    pub countries: Vec<Country>,
    /// Which part of the country, like `Canary Islands`. Empty where it is all of it.
    pub note: String,
    /// Where the city is.
    pub place: Place,
}

/// How far the clocks of a zone are from UTC at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offset {
    /// The seconds to add to UTC.
    pub seconds: i32,
    /// The same without daylight saving time, which is the offset that maps have.
    pub standard: i32,
    /// Whether that is on.
    pub is_dst: bool,
    /// What it is called then, like `WEST`, or `+04` where it has no name.
    pub abbreviation: String,
}

impl Offset {
    /// Hours and minutes relative to another clock, including the sign.
    pub fn difference(&self, here: i32) -> String {
        let seconds = self.seconds - here;
        let sign = if seconds < 0 { "−" } else { "+" };
        let minutes = seconds.unsigned_abs() / 60;
        format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }

    /// The time on this clock, to the minute.
    pub fn time(&self, now: SystemTime, hours_24: bool) -> String {
        let now = chrono::DateTime::<chrono::Utc>::from(now) + chrono::Duration::seconds(self.seconds.into());
        now.format(if hours_24 { "%H:%M" } else { "%-I:%M %p" }).to_string()
    }
}

/// All the zones. Those who show them keep one, since it reads files.
#[derive(Clone, Debug)]
pub struct Zones {
    folder: PathBuf,
    all: Vec<Zone>,
    /// Other names, with the one that each stands for.
    links: HashMap<String, String>,
}

impl Zones {
    /// Those of this machine.
    pub fn read() -> io::Result<Self> {
        Self::read_from("/usr/share/zoneinfo")
    }

    /// Those of a folder with tzdata.
    pub fn read_from(folder: impl Into<PathBuf>) -> io::Result<Self> {
        let folder = folder.into();
        let text = |name: &str| std::fs::read_to_string(folder.join(name));
        // The other table has one zone for all countries whose clocks agree, so Amsterdam would be Brussels.
        let table = text("zone.tab").or_else(|_| text("zone1970.tab"))?;
        let countries = text("iso3166.tab")?;
        let countries: HashMap<_, _> = lines(&countries).filter_map(|line| line.split_once('\t')).collect();
        let mut all: Vec<_> = lines(&table).filter_map(|line| zone(line, &countries)).collect();
        all.sort_by(|one, other| (&one.city, &one.name).cmp(&(&other.city, &other.name)));
        // Not every system has it, and without it the old names are only not known.
        let links = text("tzdata.zi").unwrap_or_default();
        let links = links.lines().filter_map(|line| line.strip_prefix("L ")?.split_once(' '));
        let links = links.map(|(name, link)| (link.to_owned(), name.to_owned())).collect();
        Ok(Self { folder, all, links })
    }

    /// All of them, by city.
    pub fn all(&self) -> &[Zone] {
        &self.all
    }

    /// The one that the system is set to, also by an old name like `US/Pacific`. None for one without a place, like `UTC`.
    pub fn named(&self, name: &str) -> Option<&Zone> {
        let of = |name: &str| self.all.iter().find(|zone| zone.name == name);
        of(name).or_else(|| of(self.links.get(name)?))
    }

    /// Those that fit all the words of a search: the city, the country and the part of it, without regard to capitals and
    /// accents. Those whose city begins with it come first, then those with it at the start of a word.
    pub fn search(&self, wanted: &str) -> Vec<&Zone> {
        let wanted = folded(wanted);
        let words: Vec<_> = wanted.split_whitespace().collect();
        let begins = words.join(" ");
        let fit = |zone: &Zone| {
            let city = folded(&zone.city);
            let countries = zone.countries.iter().map(|country| &*country.name);
            let text = folded(&[&*zone.name, &zone.note].into_iter().chain(countries).collect::<Vec<_>>().join(" "));
            let text = format!("{city} {text}");
            if city.starts_with(&begins) {
                return Some(0);
            }
            let starts = |word: &&str| text.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(*word));
            if words.iter().all(starts) {
                return Some(1);
            }
            words.iter().all(|word| text.contains(word)).then_some(2)
        };
        let mut found: Vec<_> = self.all.iter().filter_map(|zone| Some((fit(zone)?, zone))).collect();
        found.sort_by_key(|(fit, _)| *fit);
        found.into_iter().map(|(_, zone)| zone).collect()
    }

    /// The zone of a point: that of the nearest city in the country that the point is in, or at sea the nearest of all. For
    /// a click on the map and for where the machine is. None only where there are no zones.
    pub fn at(&self, place: Place) -> Option<&Zone> {
        let countries = map::countries_at(place);
        let is_there = |zone: &&Zone| zone.countries.iter().any(|country| countries.contains(&&*country.code));
        let there: Vec<_> = self.all.iter().filter(is_there).collect();
        let named = |name: &str| there.iter().copied().find(|zone| zone.name == name);
        let cities = map::cities().iter().filter_map(|(name, city)| Some((*city, named(name)?)));
        let there = there.iter().map(|zone| (zone.place, *zone)).chain(cities);
        let anywhere = self.all.iter().map(|zone| (zone.place, zone));
        nearest(place, there).or_else(|| nearest(place, anywhere))
    }

    /// How far a zone is from UTC at a time, by its name, which can be any that tzdata has a file for.
    pub fn offset(&self, name: &str, at: SystemTime) -> io::Result<Offset> {
        let invalid = |error: jiff::Error| io::Error::new(io::ErrorKind::InvalidData, error);
        if !Path::new(name).components().all(|part| matches!(part, Component::Normal(_))) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let zone = TimeZone::tzif(name, &std::fs::read(self.folder.join(name))?).map_err(invalid)?;
        let at = Timestamp::try_from(at).map_err(invalid)?;
        let now = zone.to_offset_info(at);
        let seconds = now.offset().seconds();
        let standard = if self.links.get(name).map_or(name, String::as_str) == "Europe/Dublin" {
            // Irish law has it the other way round, so for tzdata it is winter that is the exception.
            0
        } else if now.dst() == Dst::Yes {
            let after = zone.following(at).find(|change| change.dst() == Dst::No).map(|change| change.offset());
            let before = || zone.preceding(at).find(|change| change.dst() == Dst::No).map(|change| change.offset());
            after.or_else(before).map_or(seconds, |offset| offset.seconds())
        } else {
            seconds
        };
        // Morocco's exception, the month of Ramadan, is back and not forward.
        let is_dst = seconds > standard;
        Ok(Offset { seconds, standard, is_dst, abbreviation: now.abbreviation().to_owned() })
    }
}

fn nearest<'a>(place: Place, zones: impl Iterator<Item = (Place, &'a Zone)>) -> Option<&'a Zone> {
    zones.max_by(|one, other| place.nearness(one.0).total_cmp(&place.nearness(other.0))).map(|(_, zone)| zone)
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|line| !line.starts_with('#'))
}

/// A line of the table: the countries, the place, the name, and sometimes the part of the country.
fn zone(line: &str, countries: &HashMap<&str, &str>) -> Option<Zone> {
    let mut parts = line.split('\t');
    let (codes, place, name) = (parts.next()?, parts.next()?, parts.next()?);
    let countries = codes.split(',').map(|code| {
        let name = countries.get(code).copied().unwrap_or(code);
        Country { code: code.to_owned(), name: name.to_owned() }
    });
    Some(Zone {
        name: name.to_owned(),
        city: name.rsplit('/').next()?.replace('_', " "),
        countries: countries.collect(),
        note: parts.next().unwrap_or_default().to_owned(),
        place: iso_6709(place)?,
    })
}

/// A place like `+2806-01524`, in degrees and minutes and sometimes seconds.
fn iso_6709(text: &str) -> Option<Place> {
    let (latitude, longitude) = text.split_at_checked(text.rfind(['+', '-'])?)?;
    let angle = |text: &str, degrees: usize| {
        let number = |part: Option<&str>| part?.parse::<f32>().ok();
        let (sign, digits) = text.split_at_checked(1)?;
        let seconds = digits.get(degrees + 2..)?;
        let seconds = if seconds.is_empty() { 0. } else { number(Some(seconds))? };
        let angle = number(digits.get(..degrees))? + number(digits.get(degrees..degrees + 2))? / 60. + seconds / 3600.;
        Some(if sign == "-" { -angle } else { angle })
    };
    Some(Place { latitude: angle(latitude, 2)?, longitude: angle(longitude, 3)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_has_degrees_minutes_and_seconds() {
        let place = iso_6709("+2806-01524").unwrap();
        assert!((place.latitude - 28.1).abs() < 1e-4 && (place.longitude + 15.4).abs() < 1e-4, "{place:?}");
        let place = iso_6709("-690022+0393524").unwrap();
        assert!((place.latitude + 69.0061).abs() < 1e-3 && (place.longitude - 39.59).abs() < 1e-3, "{place:?}");
        for wrong in ["", "+", "28-15", "+28-15", "ñ+", "+280x-01524"] {
            assert_eq!(iso_6709(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_zones_of_this_machine_are_read() {
        let zones = Zones::read().unwrap();
        assert!(zones.all().len() > 300, "{}", zones.all().len());
        for zone in zones.all() {
            let offset = zones.offset(&zone.name, SystemTime::now()).unwrap();
            assert!(offset.seconds.abs() <= 14 * 3600, "{} {offset:?}", zone.name);
            assert!(!map::band(zone.place, offset.standard).is_empty(), "{}", zone.name);
        }
        for (name, _) in map::cities() {
            assert!(zones.named(name).is_some(), "{name}");
        }
    }
}
