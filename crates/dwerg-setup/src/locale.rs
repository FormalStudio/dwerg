//! The language and the formats of the system, by `org.freedesktop.locale1`, and the locales that the machine has.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use chrono::{Locale, Weekday};
use zbus::{Connection, fdo::PropertiesChangedStream};

use crate::{Error, Service, folded};

/// What the formats are to the C library, besides the language.
const FORMATS: [&str; 5] = ["LC_TIME", "LC_NUMERIC", "LC_MONETARY", "LC_MEASUREMENT", "LC_PAPER"];

/// The language and the formats of the system, by the names of their locales, like `es_ES.UTF-8`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocaleSettings {
    /// The language. Empty where nobody has set one.
    pub language: String,
    /// The formats, by those of dates, which are those of the language where nobody has set them. Numbers, money and paper
    /// can each have others.
    pub formats: String,
}

/// The service that sets the language.
#[derive(Clone, Debug)]
pub struct LocaleService(Service);

impl LocaleService {
    /// That of a bus, which is the system's.
    pub fn new(bus: &Connection) -> Self {
        Self(Service { bus: bus.clone(), name: "org.freedesktop.locale1", path: "/org/freedesktop/locale1" })
    }

    async fn variables(&self) -> Result<BTreeMap<String, String>, Error> {
        let values = self.0.read().await?;
        let all = values.0.get("Locale").and_then(|value| Vec::<String>::try_from(value.try_clone().ok()?).ok());
        let pairs = all.iter().flatten().filter_map(|line| line.split_once('='));
        Ok(pairs.map(|(name, value)| (name.to_owned(), value.to_owned())).collect())
    }

    /// How it is now.
    pub async fn read(&self) -> Result<LocaleSettings, Error> {
        let variables = self.variables().await?;
        let language = variables.get("LANG").map(|name| full_name(name)).unwrap_or_default();
        let formats = variables.get("LC_TIME").map_or_else(|| language.clone(), |name| full_name(name));
        Ok(LocaleSettings { language, formats })
    }

    /// Something for each time that the language or the keyboard of the system changes.
    pub async fn changes(&self) -> Result<PropertiesChangedStream, Error> {
        self.0.changes().await
    }

    /// Sets the language. The formats that somebody has set stay, each of them, and the others follow the language. Sessions
    /// have it from their next start.
    pub async fn set_language(&self, language: &str) -> Result<(), Error> {
        let mut variables = self.variables().await?;
        if variables.get("LANG").is_none_or(|name| full_name(name) != language) {
            // Both come before `LANG` for what programs say.
            variables.remove("LANGUAGE");
            variables.remove("LC_MESSAGES");
        }
        variables.insert("LANG".into(), language.to_owned());
        self.write(&variables).await
    }

    /// Sets all the formats to those of one locale, also those that had another one. With that of the language they follow
    /// it from then on. Sessions have them from their next start.
    pub async fn set_formats(&self, formats: &str) -> Result<(), Error> {
        let mut variables = self.variables().await?;
        let is_of_language = variables.get("LANG").is_some_and(|name| full_name(name) == formats);
        for name in FORMATS {
            variables.remove(name);
            if !is_of_language {
                variables.insert(name.into(), formats.to_owned());
            }
        }
        self.write(&variables).await
    }

    /// The service forgets each variable that it is not given.
    async fn write(&self, variables: &BTreeMap<String, String>) -> Result<(), Error> {
        let lines: Vec<_> = variables.iter().map(|(name, value)| format!("{name}={value}")).collect();
        self.0.call("SetLocale", &(lines, true)).await
    }
}

/// A locale that can be set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocaleName {
    /// Its name, like `es_ES.UTF-8`.
    pub name: String,
    /// What those who speak it call it, like `Español (España)`.
    pub label: String,
}

impl LocaleName {
    /// Of a locale by its name. One that nothing is known of is called by that.
    pub fn of(name: &str) -> Self {
        let name = full_name(name);
        let label = label(&name).unwrap_or_else(|| name.clone());
        Self { name, label }
    }
}

/// The locales that this machine has, by their labels. Only those in UTF-8, and not `C`, which is no language.
pub fn installed_locales() -> Vec<LocaleName> {
    installed_locales_in(Path::new("/usr/lib/locale"))
}

/// Those in another folder than the one of this machine, like that of a system which is being installed.
pub fn installed_locales_in(folder: &Path) -> Vec<LocaleName> {
    let archive = folder.join("locale-archive");
    let mut names = in_archive(&archive).unwrap_or_else(|error| {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::warn!("{} is not read: {error}", archive.display());
        }
        Vec::new()
    });
    let folders = std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir());
    names.extend(folders.filter_map(|entry| entry.file_name().into_string().ok()));
    let names: BTreeSet<_> = names.iter().map(|name| full_name(name)).collect();
    let names = names.iter().filter(|name| name.contains(".UTF-8") && name.contains('_'));
    let mut all: Vec<_> = names.map(|name| LocaleName::of(name)).collect();
    all.sort_by_cached_key(|one| folded(&one.label));
    all
}

/// The names in the archive of the C library: a head of numbers, a table of hashes, and the names that it points at.
fn in_archive(file: &Path) -> io::Result<Vec<String>> {
    const MAGIC: u32 = 0xde02_0109;
    /// More than all the locales that there are need.
    const MOST: u32 = 1 << 24;
    let mut file = File::open(file)?;
    let mut part = |at: u32, len: u32| {
        if len > MOST {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let mut bytes = vec![0; len as usize];
        file.seek(SeekFrom::Start(at.into()))?;
        file.read_exact(&mut bytes).map(|()| bytes)
    };
    let numbers = |bytes: Vec<u8>| -> Vec<u32> {
        bytes.as_chunks::<4>().0.iter().map(|number| u32::from_ne_bytes(*number)).collect()
    };
    let head = numbers(part(0, 32)?);
    let [MAGIC, _, table, _, places, strings, used, _] = head[..] else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let table = numbers(part(table, places.saturating_mul(12))?);
    let strings_of = part(strings, used)?;
    let name = |entry: &[u32; 3]| {
        let [_, name, locale] = *entry;
        let from = strings_of.get(name.checked_sub(strings)? as usize..)?;
        let text = from.split(|byte| *byte == 0).next()?;
        (locale != 0).then(|| String::from_utf8_lossy(text).into_owned())
    };
    Ok(table.as_chunks::<3>().0.iter().filter_map(name).collect())
}

/// A name with the encoding as `locale.gen` writes it, where the C library has `utf8`.
fn full_name(name: &str) -> String {
    name.replace(".utf8", ".UTF-8")
}

/// The language and region, the encoding and what follows an `@`.
fn parts(name: &str) -> (&str, Option<&str>) {
    let (name, modifier) = name.split_once('@').map_or((name, None), |(name, modifier)| (name, Some(modifier)));
    (name.split('.').next().unwrap_or_default(), modifier)
}

fn language_of(name: &str) -> Option<Locale> {
    let (plain, modifier) = parts(name);
    let exact = modifier.and_then(|modifier| Locale::try_from(&*format!("{plain}@{modifier}")).ok());
    exact.or_else(|| Locale::try_from(plain).ok())
}

impl LocaleName {
    /// An example of a date, time, number and amount of money in these formats.
    pub fn examples(&self, now: std::time::SystemTime) -> [String; 4] {
        use pure_rust_locales::locale_match;
        let locale = language_of(&self.name).unwrap_or(Locale::POSIX);
        let now = chrono::DateTime::<chrono::Local>::from(now);
        let date = now.format_localized("%x", locale).to_string();
        let time = now.format_localized("%X", locale).to_string();
        let group = locale_match!(locale => LC_NUMERIC::THOUSANDS_SEP);
        let decimal = locale_match!(locale => LC_NUMERIC::DECIMAL_POINT);
        let number = format!("12{group}345{decimal}67");
        let unit = locale_match!(locale => LC_MONETARY::CURRENCY_SYMBOL);
        let gap = if locale_match!(locale => LC_MONETARY::P_SEP_BY_SPACE) == 1 { " " } else { "" };
        let digits = locale_match!(locale => LC_MONETARY::FRAC_DIGITS).clamp(0, 4) as usize;
        let mut amount = "123".to_owned();
        if digits > 0 {
            amount.push_str(locale_match!(locale => LC_MONETARY::MON_DECIMAL_POINT));
            amount.push_str(&"4500"[..digits]);
        }
        let money = if locale_match!(locale => LC_MONETARY::P_CS_PRECEDES) == 1 {
            format!("{unit}{gap}{amount}")
        } else {
            format!("{amount}{gap}{unit}")
        };
        [date, time, number, money]
    }

    /// Whether a search matches the local name or the locale code.
    pub fn matches(&self, query: &str) -> bool {
        let text = folded(&format!("{} {}", self.label, self.name));
        folded(query).split_whitespace().all(|word| text.contains(word))
    }
}

fn label(name: &str) -> Option<String> {
    let (plain, modifier) = parts(name);
    let locale = language_of(name)?;
    let language = pure_rust_locales::locale_match!(locale => LC_ADDRESS::LANG_NAME)?;
    let country = pure_rust_locales::locale_match!(locale => LC_ADDRESS::COUNTRY_NAME);
    let country = country.or_else(|| plain.split('_').nth(1));
    let more: Vec<_> = country.into_iter().chain(modifier).collect();
    // A list has them with a capital, also where the language itself has none.
    let mut letters = language.chars();
    let language: String = letters.next()?.to_uppercase().chain(letters).collect();
    Some(if more.is_empty() { language } else { format!("{language} ({})", more.join(", ")) })
}

/// The day that a week begins with where the formats of a locale are used, by CLDR's `weekData`.
pub fn first_weekday(name: &str) -> Weekday {
    match parts(name).0.split('_').nth(1).unwrap_or_default() {
        "MV" => Weekday::Fri,
        "AF" | "BH" | "DJ" | "DZ" | "EG" | "IQ" | "IR" | "JO" | "KW" | "LY" | "OM" | "QA" | "SD" | "SY" => Weekday::Sat,
        "AG" | "AS" | "BD" | "BR" | "BS" | "BT" | "BW" | "BZ" | "CA" | "CO" | "DM" | "DO" | "ET" | "GT" | "GU"
        | "HK" | "HN" | "ID" | "IL" | "IN" | "JM" | "JP" | "KE" | "KH" | "KR" | "LA" | "MH" | "MM" | "MO" | "MT"
        | "MX" | "MZ" | "NI" | "NP" | "PA" | "PE" | "PH" | "PK" | "PR" | "PT" | "PY" | "SA" | "SG" | "SV" | "TH"
        | "TT" | "TW" | "UM" | "US" | "VE" | "VI" | "WS" | "YE" | "ZA" | "ZW" => Weekday::Sun,
        _ => Weekday::Mon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive with these names, and a place in its table that nothing uses.
    fn archive(names: &[&str]) -> Vec<u8> {
        let places = names.len() as u32 + 1;
        let strings = 32 + places * 12;
        let (mut table, mut text) = (vec![0; 3], Vec::new());
        for name in names {
            table.extend([1, strings + text.len() as u32, 9]);
            text.extend(name.bytes().chain([0]));
        }
        let used = text.len() as u32;
        let head = [0xde02_0109, 1, 32, places - 1, places, strings, used, used];
        let numbers = head.into_iter().chain(table).flat_map(u32::to_ne_bytes);
        numbers.chain(text).collect()
    }

    #[test]
    fn the_locales_of_a_machine_have_names_in_their_own_language() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(installed_locales_in(folder.path()), []);
        let names = ["nl_NL.utf8", "es_ES.utf8", "es_ES", "en_US.utf8", "ca_ES.utf8@valencia"];
        std::fs::write(folder.path().join("locale-archive"), archive(&names)).unwrap();
        for name in ["C.utf8", "ja_JP.utf8", "es_ES.utf8", "xx_XX.utf8"] {
            std::fs::create_dir(folder.path().join(name)).unwrap();
        }
        let all = installed_locales_in(folder.path());
        let all: Vec<_> = all.iter().map(|one| (&*one.name, &*one.label)).collect();
        let expected = [
            ("ca_ES.UTF-8@valencia", "Català (Espanya, valencia)"),
            ("en_US.UTF-8", "English (United States)"),
            ("es_ES.UTF-8", "Español (España)"),
            ("nl_NL.UTF-8", "Nederlands (Nederland)"),
            ("xx_XX.UTF-8", "xx_XX.UTF-8"),
            ("ja_JP.UTF-8", "日本語 (日本)"),
        ];
        assert_eq!(all, expected);
    }

    #[test]
    fn an_archive_that_is_broken_has_no_locales() {
        let folder = tempfile::tempdir().unwrap();
        let mut whole = archive(&["nl_NL.utf8"]);
        for broken in [&whole[..40], &[], &[7; 64]] {
            std::fs::write(folder.path().join("locale-archive"), broken).unwrap();
            assert_eq!(installed_locales_in(folder.path()), []);
        }
        // As many places as nothing has.
        whole[16..20].fill(0xff);
        std::fs::write(folder.path().join("locale-archive"), &whole).unwrap();
        assert_eq!(installed_locales_in(folder.path()), []);
    }

    #[test]
    fn a_week_begins_as_the_region_has_it() {
        assert_eq!(first_weekday("es_ES.UTF-8"), Weekday::Mon);
        assert_eq!(first_weekday("en_US.UTF-8"), Weekday::Sun);
        assert_eq!(first_weekday("ar_EG.UTF-8"), Weekday::Sat);
        assert_eq!(first_weekday("ca_ES@valencia"), Weekday::Mon);
        assert_eq!(first_weekday(""), Weekday::Mon);
    }
}
