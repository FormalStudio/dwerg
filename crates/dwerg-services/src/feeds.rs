//! What a plugin has the desktop fetch: kept in a file, asked again after half an hour at the earliest, and only while that
//! costs nothing.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use url::Url;

pub use crate::web::WebError;
use crate::{online::Way, web};

/// How long an answer is not asked for again, in seconds.
pub const PERIOD: i64 = 30 * 60;

const MOST_BYTES: u64 = 128 * 1024;
const MOST_ADDRESSES: usize = 4;

/// Where the desktop keeps what it fetched for plugins.
pub fn cache_root() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let folder = set("XDG_CACHE_HOME").or_else(|| Some(set("HOME")?.join(".cache")))?;
    Some(folder.join("dwerg/plugins"))
}

/// Where the desktop keeps what it did for plugins and is not to do again.
pub fn state_root() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let folder = set("XDG_STATE_HOME").or_else(|| Some(set("HOME")?.join(".local/state")))?;
    Some(folder.join("dwerg/plugins"))
}

/// Whether it is time to ask again.
pub(crate) fn is_due(tried: Option<i64>, now: i64) -> bool {
    tried.is_none_or(|at| now - at >= PERIOD)
}

/// Starts the wait again when the clock was set back, so that it is neither cut short nor as long as the clock went back.
/// Whether it was.
pub(crate) fn set_back(tried: &mut i64, now: i64) -> bool {
    let is_later = *tried > now;
    *tried = now.min(*tried);
    is_later
}

/// Reads a file of ours. One that is missing or broken is an empty one.
pub(crate) fn read_kept<T: DeserializeOwned + Default>(file: &Path) -> T {
    let text = fs::read(file).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

/// Writes one, for the user's eyes only.
pub(crate) fn write_kept(file: &Path, what: &impl Serialize) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("new");
    let mut to = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    to.write_all(&serde_json::to_vec(what)?)?;
    drop(to);
    fs::rename(new, file)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Kept {
    tried: i64,
    #[serde(default)]
    failed: bool,
    /// When the body came, or nothing if none ever did.
    at: Option<i64>,
    #[serde(default)]
    body: Value,
}

/// An answer, new or kept.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reply {
    /// When it came.
    pub at: i64,
    /// What it says.
    pub body: Value,
}

/// The answers of one plugin.
pub struct Feed {
    file: PathBuf,
    hosts: Vec<String>,
    kept: BTreeMap<String, Kept>,
}

impl Feed {
    /// With what was kept the last time. `hosts` are those of the plugin's permission.
    pub fn open(file: PathBuf, hosts: Vec<String>) -> Self {
        let kept = read_kept(&file);
        Self { file, hosts, kept }
    }

    fn may(&self, address: &str) -> Option<Url> {
        let url = Url::parse(address).ok()?;
        let host = url.host_str()?;
        let is_plain = url.scheme() == "https" && url.port().is_none() && web::is_safe(&url);
        (is_plain && self.hosts.iter().any(|allowed| allowed == host)).then_some(url)
    }

    /// Asks for what is due while the way is free, and gives what there is for each address, in their order.
    pub fn refresh(
        &mut self,
        addresses: &[String],
        now: i64,
        way: &Way,
        mut get: impl FnMut(&Url) -> Result<Value, WebError>,
    ) -> Vec<Option<Reply>> {
        let addresses = &addresses[..addresses.len().min(MOST_ADDRESSES)];
        let before = self.kept.len();
        self.kept.retain(|address, _| addresses.contains(address));
        let mut is_new = self.kept.len() != before;
        for kept in self.kept.values_mut() {
            is_new |= set_back(&mut kept.tried, now);
            kept.at = kept.at.map(|at| at.min(now));
        }
        for address in addresses {
            let tried = self.kept.get(address).map(|kept| kept.tried);
            // An answer can take long enough for the way to change.
            if !is_due(tried, now) || !way.is_free() {
                continue;
            }
            let Some(url) = self.may(address) else {
                tracing::warn!("a plugin asks for an address that it has no permission for");
                continue;
            };
            let kept = self.kept.entry(address.clone()).or_default();
            kept.tried = now;
            is_new = true;
            let result = get(&url);
            kept.failed = result.is_err();
            match result {
                Ok(body) => (kept.at, kept.body) = (Some(now), body),
                Err(error) => tracing::info!("a plugin has no new answer: {error}"),
            }
        }
        if is_new {
            self.keep();
        }
        let reply = |address: &String| {
            let kept = self.kept.get(address)?;
            Some(Reply { at: kept.at?, body: kept.body.clone() })
        };
        addresses.iter().map(reply).collect()
    }

    fn keep(&self) {
        if let Err(error) = write_kept(&self.file, &self.kept) {
            tracing::warn!("what a plugin fetched is not kept: {error}");
        }
    }

    /// Has those that failed asked for again, now or when that is possible. For when the machine is online again.
    pub fn retry(&mut self) {
        let mut failed = self.kept.values_mut().filter(|kept| kept.failed).peekable();
        if failed.peek().is_some() {
            failed.for_each(|kept| kept.tried = i64::MIN / 2);
            self.keep();
        }
    }

    /// When the next one is due.
    pub fn next(&self) -> Option<i64> {
        self.kept.values().map(|kept| kept.tried + PERIOD).min()
    }
}

/// Asks a server for JSON. It blocks.
pub fn fetch(url: &Url) -> Result<Value, WebError> {
    let answer = web::ask(url, web::Ask::default(), MOST_BYTES)?;
    if answer.status != 200 {
        return Err(WebError::Status(answer.status));
    }
    serde_json::from_str(&answer.body).map_err(|_| WebError::Answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::Link;

    const FREE: Link = Link { online: true, metered: false };
    const ADDRESS: &str = "https://api.example.org/v1?place=1";

    #[test]
    fn it_asks_every_half_hour_only_when_online_and_free_and_keeps_the_answer() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("plugins/weather.json");
        let open = || Feed::open(file.clone(), vec!["api.example.org".into()]);
        let mut feed = open();
        let mut asked = 0;
        let mut look = |feed: &mut Feed, now, link: Link| {
            let before = asked;
            let replies = feed.refresh(&[ADDRESS.into()], now, &link.into(), |_| {
                asked += 1;
                Ok(Value::from(asked))
            });
            (asked - before, replies[0].as_ref().map(|reply| (reply.at, reply.body.as_i64().unwrap())))
        };
        assert_eq!(look(&mut feed, 1000, Link { online: false, metered: false }), (0, None), "offline");
        assert_eq!(look(&mut feed, 1000, Link { online: true, metered: true }), (0, None), "metered");
        assert_eq!(look(&mut feed, 1000, FREE), (1, Some((1000, 1))));
        assert_eq!(feed.next(), Some(1000 + PERIOD));
        assert_eq!(look(&mut feed, 1000 + PERIOD - 1, FREE), (0, Some((1000, 1))), "a second too early");
        // A new session has the same answer, and the same time to wait.
        let mut feed = open();
        assert_eq!(look(&mut feed, 1000 + PERIOD - 1, FREE), (0, Some((1000, 1))));
        assert_eq!(look(&mut feed, 1000 + PERIOD, Link { online: true, metered: true }), (0, Some((1000, 1))));
        assert_eq!(look(&mut feed, 1000 + PERIOD, FREE), (1, Some((1000 + PERIOD, 2))));
        // The clock was set back: that is no reason to ask, and the wait ends by the new time.
        assert_eq!(look(&mut feed, 10, FREE), (0, Some((10, 2))));
        feed.retry();
        assert_eq!(look(&mut open(), 10 + PERIOD - 1, FREE), (0, Some((10, 2))));
        assert_eq!(look(&mut feed, 10 + PERIOD, FREE), (1, Some((10 + PERIOD, 3))));
        assert_eq!(
            look(&mut feed, 10 + 3 * PERIOD, Link::UNKNOWN),
            (0, Some((10 + PERIOD, 3))),
            "nobody says it is free"
        );
    }

    #[test]
    fn a_failure_waits_as_long_unless_the_network_comes_back() {
        let folder = tempfile::tempdir().unwrap();
        let mut feed = Feed::open(folder.path().join("a.json"), vec!["api.example.org".into()]);
        let mut asked = 0;
        let mut fail = |feed: &mut Feed, now| {
            let before = asked;
            let replies = feed.refresh(&[ADDRESS.into()], now, &FREE.into(), |_| {
                asked += 1;
                Err(WebError::Unreachable)
            });
            assert!(replies[0].is_none());
            asked - before
        };
        assert_eq!(fail(&mut feed, 0), 1);
        assert_eq!(fail(&mut feed, 60), 0);
        feed.retry();
        assert_eq!(fail(&mut feed, 60), 1);
    }

    #[test]
    fn a_way_that_begins_to_cost_ends_the_requests_until_it_is_free_again() {
        let folder = tempfile::tempdir().unwrap();
        let mut feed = Feed::open(folder.path().join("a.json"), vec!["api.example.org".into()]);
        let addresses = [1, 2].map(|place| format!("https://api.example.org/v1?place={place}"));
        let way = Way::from(FREE);
        let mut asked = Vec::new();
        feed.refresh(&addresses, 0, &way, |url| {
            asked.push(url.to_string());
            way.hear(Link { online: true, metered: true });
            Err(WebError::Unreachable)
        });
        assert_eq!(asked, addresses[..1], "the second waits");
        assert!(!way.is_back());
        way.hear(FREE);
        assert!(way.is_back() && !way.is_back());
        feed.retry();
        // The retry is not lost with those who asked for it.
        let mut feed = Feed::open(folder.path().join("a.json"), vec!["api.example.org".into()]);
        for wanted in [&addresses[..], &[]] {
            let mut asked = Vec::new();
            feed.refresh(&addresses, 60, &way, |url| {
                asked.push(url.to_string());
                Ok(Value::Null)
            });
            assert_eq!(asked, wanted, "each once");
        }
    }

    #[test]
    fn only_the_hosts_of_the_permission_are_asked() {
        let folder = tempfile::tempdir().unwrap();
        let mut feed = Feed::open(folder.path().join("a.json"), vec!["api.example.org".into()]);
        for address in [
            "http://api.example.org/",
            "https://example.org/",
            "https://api.example.org.evil.test/",
            "https://api.example.org@evil.test/",
            "https://api.example.org:8443/",
            "https://127.0.0.1/",
            "file:///etc/passwd",
            "nothing",
        ] {
            let replies = feed.refresh(&[address.into()], 0, &FREE.into(), |_| panic!("{address} was asked"));
            assert_eq!(replies, [None]);
        }
    }
}
