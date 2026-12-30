//! The user's calendars: files, subscriptions and CalDAV accounts. What came from a server is kept in a file for when there is
//! no network. A password is in the user's keyring and nowhere else.

mod dav;
mod ics;

use std::{
    collections::BTreeMap,
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use calcard::common::timezone::Tz;
use futures_lite::StreamExt;
use serde::{Deserialize, Serialize};
use url::Url;
use zbus::Connection;
use zeroize::Zeroizing;

pub use dav::{Calendars, sync};
pub use ics::{Event, read, zone};

use crate::{
    feeds::{is_due, read_kept, set_back, write_kept},
    keyring::{self, Entry},
    online::Way,
    web::{Answer, Ask, WebError, ask, follow},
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
    /// The server that has the calendars, when it is not the one of the account. Known until the account works.
    elsewhere: Option<String>,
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

    /// Fetches what is due while the way is free. `password` gives that of an account, or nothing while there is none. It
    /// blocks.
    pub fn refresh(
        &mut self,
        sources: &Sources,
        now: i64,
        way: &Way,
        password: impl Fn(&Login) -> Option<Zeroizing<String>>,
    ) {
        let before = (self.kept.links.len(), self.kept.accounts.len());
        self.kept.links.retain(|address, _| sources.links.contains(address));
        self.kept.accounts.retain(|key, _| sources.accounts.iter().any(|account| account.key() == *key));
        let mut is_new = before != (self.kept.links.len(), self.kept.accounts.len());
        let links = self.kept.links.values_mut().map(|kept| &mut kept.tried);
        for tried in links.chain(self.kept.accounts.values_mut().map(|kept| &mut kept.tried)).flatten() {
            is_new |= set_back(tried, now);
        }
        for address in &sources.links {
            let kept = self.kept.links.entry(address.clone()).or_default();
            if is_due(kept.tried, now) && way.is_free() {
                let result = subscribe(address, kept, way, |url, asked| ask(url, asked, MOST_BYTES));
                if result == Err(WebError::Waits) {
                    continue;
                }
                (kept.tried, kept.failed, is_new) = (Some(now), result.is_err(), true);
                if let Err(error) = result {
                    tracing::info!("a subscribed calendar stays as it was: {error}");
                }
            }
        }
        for login in &sources.accounts {
            let kept = self.kept.accounts.entry(login.key()).or_default();
            if !is_due(kept.tried, now) || !way.is_free() {
                continue;
            }
            let Some(password) = password(login) else { continue };
            is_new = true;
            let result = sync(&login.url, (&login.user, &password), &mut kept.calendars, way);
            if result == Err(WebError::Waits) {
                // It is still due, and goes on from here.
                continue;
            }
            (kept.tried, kept.failed) = (Some(now), result.is_err());
            match &result {
                Ok(()) => kept.elsewhere = None,
                Err(WebError::Elsewhere(server)) => kept.elsewhere = Some(server.clone()),
                Err(_) => {}
            }
            if let Err(error) = result {
                tracing::info!("the calendars of an account stay as they were: {error}");
            }
        }
        if is_new {
            self.keep();
        }
    }

    fn keep(&self) {
        if let Err(error) = write_kept(&self.file, &self.kept) {
            tracing::warn!("the calendars are not kept: {error}");
        }
    }

    /// The accounts that are due, whose passwords are needed.
    pub fn due<'a>(&self, sources: &'a Sources, now: i64) -> impl Iterator<Item = &'a Login> {
        let is_due =
            move |login: &&Login| is_due(self.kept.accounts.get(&login.key()).and_then(|kept| kept.tried), now);
        sources.accounts.iter().filter(is_due)
    }

    /// Has those that failed asked for again, now or when that is possible. For when the machine is online again.
    pub fn retry(&mut self) {
        let links = self.kept.links.values_mut().map(|kept| (&mut kept.tried, kept.failed));
        let accounts = self.kept.accounts.values_mut().map(|kept| (&mut kept.tried, kept.failed));
        let mut failed = links.chain(accounts).filter(|(_, failed)| *failed).peekable();
        if failed.peek().is_some() {
            failed.for_each(|(tried, _)| *tried = None);
            self.keep();
        }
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

/// The accounts whose calendars are on another server, with that server, as the last time that each was asked. `file` is
/// that of a [`Store`].
pub fn elsewhere(file: &Path) -> BTreeMap<Login, String> {
    #[derive(Default, Deserialize)]
    struct Told {
        elsewhere: Option<String>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct All {
        accounts: BTreeMap<String, Told>,
    }
    let told = |(key, told): (String, Told)| {
        let (user, url) = key.split_once('\n')?;
        Some((Login { url: url.into(), user: user.into() }, told.elsewhere?))
    };
    read_kept::<All>(file).accounts.into_iter().filter_map(told).collect()
}

/// Fetches a calendar unless the server says that it is the one we have.
fn subscribe(
    address: &str,
    kept: &mut Subscription,
    way: &Way,
    mut get: impl FnMut(&Url, Ask<'_>) -> Result<Answer, WebError>,
) -> Result<(), WebError> {
    let address = match address.get(..9) {
        Some(start) if start.eq_ignore_ascii_case("webcal://") => format!("https://{}", &address[9..]),
        _ => address.to_owned(),
    };
    let mut url = Url::parse(&address).map_err(|_| WebError::Address)?;
    for _ in 0..6 {
        if !way.is_free() {
            return Err(WebError::Waits);
        }
        let known = kept.etag.as_deref().map(|etag| ("If-None-Match", etag));
        let answer = get(&url, Ask { headers: known.as_slice(), ..Ask::default() })?;
        match (answer.status, answer.location) {
            (304, _) => return Ok(()),
            (200, _) if answer.body.contains("BEGIN:VCALENDAR") => {
                (kept.etag, kept.text) = (answer.etag, answer.body);
                return Ok(());
            }
            (300..=399, Some(to)) => url = follow(&url, &to)?,
            _ => return Err(WebError::Answer),
        }
    }
    Err(WebError::Answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::Link;

    #[test]
    fn a_subscription_keeps_its_encryption_over_every_hop_and_tells_nobody_a_login() {
        let way = Way::from(Link { online: true, metered: false });
        let follow = |hops: &[&str]| {
            let mut asked = Vec::new();
            let mut kept = Subscription::default();
            let result = subscribe(hops[0], &mut kept, &way, |url, ask| {
                let is_login = |(name, _): &(&str, &str)| name.eq_ignore_ascii_case("authorization");
                assert!(ask.login.is_none() && !ask.headers.iter().any(is_login), "{url}");
                asked.push(url.to_string());
                let location = hops.get(asked.len()).map(|to| (*to).to_owned());
                let status = if location.is_some() { 302 } else { 200 };
                Ok(Answer { status, etag: None, location, body: "BEGIN:VCALENDAR".into() })
            });
            (result, asked)
        };
        let (here, there) = ("http://127.0.0.1:8080/a.ics", "https://example.org/a.ics");
        // The last one is as safe as the first. It is the one between them that is not to be left for it.
        assert_eq!(follow(&[here, there, here]), (Err(WebError::Address), vec![here.into(), there.into()]));
        let all = [here, there, "https://example.com/a.ics"];
        assert_eq!(follow(&all), (Ok(()), all.map(str::to_owned).to_vec()));
    }
}
