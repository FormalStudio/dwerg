//! The user's calendars: files, subscriptions and CalDAV accounts. What came from a server is kept in a file for when there is
//! no network. A password is in the user's keyring and nowhere else.

mod dav;
mod ics;

use std::{collections::BTreeMap, fs, ops::Range, path::PathBuf};

use calcard::common::timezone::Tz;
use futures_lite::StreamExt;
use serde::{Deserialize, Serialize};
use url::Url;
use zbus::Connection;
use zeroize::Zeroizing;

pub use dav::{Calendars, sync};
pub use ics::{Event, read, zone};

use crate::{
    feeds::{is_due, read_kept, write_kept},
    keyring::{self, Entry},
    online::Link,
    web::{Ask, WebError, ask},
};

const MOST_BYTES: u64 = 32 * 1024 * 1024;

/// An account on a server.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Login {
    /// Where the server is.
    pub url: String,
    /// The name that the user has there.
    pub user: String,
}

impl Login {
    fn attributes(&self) -> [(&str, &str); 2] {
        [("url", &self.url), ("user", &self.user)]
    }

    fn entry<'a>(&'a self, attributes: &'a [(&'a str, &'a str)]) -> Entry<'a> {
        Entry { schema: "org.dwerg.Calendar.Account", attributes, label: "Calendar account" }
    }

    /// Its password, and whether it is only the keyring that is locked. This never asks the user to open that.
    pub async fn password(&self, bus: &Connection) -> zbus::Result<(Option<Zeroizing<String>>, bool)> {
        let (password, is_locked) = keyring::lookup(bus, &self.entry(&self.attributes())).await?;
        Ok((password.map(Zeroizing::new), is_locked))
    }

    /// Keeps the password in the keyring.
    pub async fn save(&self, bus: &Connection, password: &str) -> zbus::Result<()> {
        keyring::save(bus, &self.entry(&self.attributes()), password).await
    }

    /// Takes the password out of the keyring.
    pub async fn forget(&self, bus: &Connection) -> zbus::Result<()> {
        keyring::forget(bus, &self.entry(&self.attributes())).await
    }

    fn key(&self) -> String {
        format!("{}\n{}", self.user, self.url)
    }
}

/// Tells each time that the keyring was opened, until the bus has gone.
pub async fn when_unlocked(bus: &Connection, mut hear: impl FnMut()) -> zbus::Result<()> {
    let mut unlocks = keyring::unlocks(bus).await?;
    while unlocks.next().await.is_some() {
        hear();
    }
    Ok(())
}

/// A password, which is wiped once nobody has it.
pub type Password = Zeroizing<String>;

/// Where events come from.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Sources {
    /// Paths of iCalendar files.
    pub files: Vec<PathBuf>,
    /// Addresses of iCalendar files.
    pub links: Vec<String>,
    /// CalDAV accounts.
    pub accounts: Vec<Login>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Subscription {
    tried: Option<i64>,
    failed: bool,
    etag: Option<String>,
    text: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Account {
    tried: Option<i64>,
    failed: bool,
    calendars: Calendars,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct Kept {
    links: BTreeMap<String, Subscription>,
    accounts: BTreeMap<String, Account>,
}

/// What there is of the user's calendars.
pub struct Store {
    file: PathBuf,
    kept: Kept,
}

impl Store {
    /// With what was kept the last time.
    pub fn open(file: PathBuf) -> Self {
        let kept = read_kept(&file);
        Self { file, kept }
    }

    /// Fetches what is due. `password` gives that of an account, or nothing while there is none. It blocks.
    pub fn refresh(
        &mut self,
        sources: &Sources,
        now: i64,
        link: Link,
        password: impl Fn(&Login) -> Option<Zeroizing<String>>,
    ) {
        let before = (self.kept.links.len(), self.kept.accounts.len());
        self.kept.links.retain(|address, _| sources.links.contains(address));
        self.kept.accounts.retain(|key, _| sources.accounts.iter().any(|account| account.key() == *key));
        let mut is_new = before != (self.kept.links.len(), self.kept.accounts.len());
        for address in &sources.links {
            let kept = self.kept.links.entry(address.clone()).or_default();
            if is_due(kept.tried, now, link) {
                (kept.tried, is_new) = (Some(now), true);
                let result = subscribe(address, kept);
                kept.failed = result.is_err();
                if let Err(error) = result {
                    tracing::info!("a subscribed calendar stays as it was: {error}");
                }
            }
        }
        for login in &sources.accounts {
            let kept = self.kept.accounts.entry(login.key()).or_default();
            if !is_due(kept.tried, now, link) {
                continue;
            }
            let Some(password) = password(login) else { continue };
            (kept.tried, is_new) = (Some(now), true);
            let result = sync(&login.url, (&login.user, &password), &mut kept.calendars);
            kept.failed = result.is_err();
            if let Err(error) = result {
                tracing::info!("the calendars of an account stay as they were: {error}");
            }
        }
        if is_new && let Err(error) = write_kept(&self.file, &self.kept) {
            tracing::warn!("the calendars are not kept: {error}");
        }
    }

    /// The accounts that are due, whose passwords are needed.
    pub fn due<'a>(&self, sources: &'a Sources, now: i64, link: Link) -> impl Iterator<Item = &'a Login> {
        let is_due =
            move |login: &&Login| is_due(self.kept.accounts.get(&login.key()).and_then(|kept| kept.tried), now, link);
        sources.accounts.iter().filter(is_due)
    }

    /// Has those that failed asked for again. For when the machine is online again.
    pub fn retry(&mut self) {
        let links = self.kept.links.values_mut().map(|kept| (&mut kept.tried, kept.failed));
        let accounts = self.kept.accounts.values_mut().map(|kept| (&mut kept.tried, kept.failed));
        links.chain(accounts).filter(|(_, failed)| *failed).for_each(|(tried, _)| *tried = None);
    }

    /// When the next one is due. One that was not tried waits for something else than time.
    pub fn next(&self) -> Option<i64> {
        let links = self.kept.links.values().filter_map(|kept| kept.tried);
        let tried = links.chain(self.kept.accounts.values().filter_map(|kept| kept.tried));
        tried.min().map(|at| at + crate::feeds::PERIOD)
    }

    /// All events in one of the spans of time. It reads the files of the user.
    pub fn events(&self, sources: &Sources, zone: Tz, spans: &[Range<i64>]) -> Vec<Event> {
        let file = |file: &PathBuf| {
            let is_small = fs::metadata(file).is_ok_and(|about| about.is_file() && about.len() <= MOST_BYTES);
            let text = is_small.then(|| fs::read_to_string(file).ok()).flatten();
            if text.is_none() {
                tracing::info!("a calendar file cannot be read");
            }
            text.map(|text| read(&text, zone, spans)).unwrap_or_default()
        };
        let mut events: Vec<_> = sources.files.iter().flat_map(file).collect();
        events.extend(self.kept.links.values().flat_map(|kept| read(&kept.text, zone, spans)));
        let calendars = self.kept.accounts.values().flat_map(|account| account.calendars.values());
        events.extend(
            calendars.flat_map(|calendar| calendar.items.values()).flat_map(|item| read(&item.text, zone, spans)),
        );
        events.sort_by(|a, b| (a.starts, &a.title).cmp(&(b.starts, &b.title)));
        events
    }
}

/// Fetches a calendar unless the server says that it is the one we have.
fn subscribe(address: &str, kept: &mut Subscription) -> Result<(), WebError> {
    let address = match address.get(..9) {
        Some(start) if start.eq_ignore_ascii_case("webcal://") => format!("https://{}", &address[9..]),
        _ => address.to_owned(),
    };
    let mut url = Url::parse(&address).map_err(|_| WebError::Address)?;
    let is_encrypted = url.scheme() == "https";
    for _ in 0..6 {
        let known = kept.etag.as_deref().map(|etag| ("If-None-Match", etag));
        let answer = ask(&url, Ask { headers: known.as_slice(), ..Ask::default() }, MOST_BYTES)?;
        match (answer.status, answer.location) {
            (304, _) => return Ok(()),
            (200, _) if answer.body.contains("BEGIN:VCALENDAR") => {
                (kept.etag, kept.text) = (answer.etag, answer.body);
                return Ok(());
            }
            (300..=399, Some(to)) => {
                url = url.join(&to).map_err(|_| WebError::Answer)?;
                if is_encrypted && url.scheme() != "https" {
                    return Err(WebError::Address);
                }
            }
            _ => return Err(WebError::Answer),
        }
    }
    Err(WebError::Answer)
}
