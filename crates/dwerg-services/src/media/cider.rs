//! Cider's own channel, <https://cider.gitbook.io/welcome-to-gitbook/docs/1.client/rpc>. It knows favourites, for which MPRIS
//! has no word, and the order: Cider does nothing with what MPRIS says of that
//! (<https://github.com/ciderapp/Cider-2/issues/2007>).

use std::{
    fmt, fs, io,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_io::Timer;
use serde::Deserialize;
use serde_json::json;
use ureq::http::StatusCode;
use url::Url;
use zbus::Connection;

use super::{AppleAlbum, Repeat, label};
use crate::keyring::{self, Entry};

/// Where Cider listens, on this computer only.
pub(super) const PORT: u16 = 10767;

/// The key that Cider gave, where the Now Playing extension for GNOME keeps it as well.
const KEY: Entry<'static> =
    Entry { schema: "dev.formalsnake.NowPlaying", attributes: &[("app", "cider")], label: "Now Playing: Cider" };

const PLAYBACK: &str = "/api/v1/playback";

const PATIENCE: Duration = Duration::from_secs(10);
/// Its question to the user stays open for two minutes.
const ANSWERS: Duration = Duration::from_secs(130);

/// Cider answers a command before it has carried it out.
const SETTLES: Duration = Duration::from_millis(600);
/// MPRIS can name a track before Cider's own channel does. So often it is asked again.
const MOST_BEHIND: usize = 5;

/// Whether one of a player's names has Cider's in it as a word.
pub fn is_named<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    let mut words = names.into_iter().flat_map(|name| name.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')));
    words.any(|word| word.eq_ignore_ascii_case("cider"))
}

/// What Cider tells.
#[derive(Debug)]
pub(super) enum News {
    Found(Client),
    /// What it said, and when it was asked.
    Answer(Answer, Instant),
    /// The user has answered its question, or did not. One that is too old has none.
    Asked {
        is_too_old: bool,
    },
}

#[derive(Debug)]
pub(super) enum Answer {
    /// Nothing is in it when the channel is off.
    State(State),
    /// It gives nothing without a key.
    Refused,
}

/// The track that Cider is on, and how it plays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    pub title: String,
    pub liked: Option<bool>,
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
    pub apple_album: Option<AppleAlbum>,
}

/// What is known from Cider.
#[derive(Clone, Debug)]
pub(super) struct Link {
    client: Client,
    pub state: State,
    pub refuses: bool,
    /// Whether it asks the user just now.
    pub asks: bool,
    /// Whether it cannot ask, and only takes a key that the user has made.
    pub is_too_old: bool,
    /// When it was told something last.
    told: Option<Instant>,
}

/// Something that Cider has to be told.
#[derive(Debug)]
pub(super) struct Order {
    client: Client,
    what: What,
}

#[derive(Debug)]
enum What {
    Like(bool),
    Shuffle,
    Repeat,
    /// To ask the user whether the shell may.
    Ask,
}

impl Link {
    pub fn new(client: Client) -> Self {
        Self { client, state: State::default(), refuses: false, asks: false, is_too_old: false, told: None }
    }

    pub fn hear(&mut self, answer: Answer, asked: Instant) {
        // One from before the last command would undo that on the screen.
        if self.told.is_some_and(|told| asked < told) {
            return;
        }
        self.refuses = matches!(answer, Answer::Refused);
        self.state = match answer {
            Answer::State(state) => state,
            Answer::Refused => State::default(),
        };
    }

    pub fn like(&mut self, now: Instant) -> Option<Order> {
        let liked = !self.state.liked?;
        self.state.liked = Some(liked);
        Some(self.order(What::Like(liked), now))
    }

    pub fn shuffle(&mut self, now: Instant) -> Option<Order> {
        self.state.shuffle = Some(!self.state.shuffle?);
        Some(self.order(What::Shuffle, now))
    }

    pub fn repeat(&mut self, now: Instant) -> Option<Order> {
        // Its own order, which it goes on in by itself.
        self.state.repeat = Some(match self.state.repeat? {
            Repeat::Off => Repeat::Track,
            Repeat::Track => Repeat::Playlist,
            Repeat::Playlist => Repeat::Off,
        });
        Some(self.order(What::Repeat, now))
    }

    pub fn ask(&mut self, now: Instant) -> Option<Order> {
        if !self.refuses || std::mem::replace(&mut self.asks, true) {
            return None;
        }
        Some(self.order(What::Ask, now))
    }

    fn order(&mut self, what: What, now: Instant) -> Order {
        self.told = Some(now);
        Order { client: self.client.clone(), what }
    }
}

impl Order {
    /// Tells Cider, and then what has come of it.
    pub async fn carry_out(self, mut tell: impl FnMut(News)) {
        let Self { client, what } = self;
        let told = match what {
            What::Like(liked) => client.tell("/set-rating", json!({ "rating": u8::from(liked) })).await,
            What::Shuffle => client.tell("/toggle-shuffle", json!({})).await,
            What::Repeat => client.tell("/toggle-repeat", json!({})).await,
            What::Ask => {
                let opened = keyring::open(&client.bus, &KEY).await;
                // The key of another time may be in it.
                let (answer, asked) = client.read().await;
                if !matches!(answer, Answer::Refused) {
                    tell(News::Asked { is_too_old: false });
                    tell(News::Answer(answer, asked));
                    return;
                }
                let key = client.ask_for_key().await;
                let is_too_old = matches!(key, Err(Error::Status(StatusCode::NOT_FOUND)));
                tell(News::Asked { is_too_old });
                let key = key.inspect_err(|error| tracing::warn!("Cider gives no key: {error}"));
                let (answer, asked) = client.read().await;
                tell(News::Answer(answer, asked));
                // Last, as a keyring that is locked asks for its password first. Who has refused that is not asked twice.
                if let Ok(key) = key
                    && !matches!(opened, Ok(false))
                    && let Err(error) = keyring::save(&client.bus, &KEY, &key).await
                {
                    tracing::warn!("the keyring does not take Cider's key: {error}");
                }
                return;
            }
        };
        if let Err(error) = told {
            tracing::warn!("Cider does not do what it is told: {error}");
        }
        Timer::after(SETTLES).await;
        let (answer, asked) = client.read().await;
        tell(News::Answer(answer, asked));
    }
}

/// Keeps a key that the user has made in Cider. It is looked for when Cider refuses the one before.
pub async fn keep_cider_key(bus: &Connection, key: &str) -> zbus::Result<()> {
    keyring::save(bus, &KEY, key).await
}

/// Asks Cider what is so, and again while it is on another track than the one of this title.
pub(super) async fn follow(client: &Client, title: &str, mut tell: impl FnMut(News)) {
    for behind in 0..=MOST_BEHIND {
        if behind > 0 {
            Timer::after(SETTLES).await;
        }
        let (answer, asked) = client.read().await;
        let is_behind = matches!(&answer, Answer::State(state) if !state.title.is_empty() && state.title != title);
        tell(News::Answer(answer, asked));
        if !is_behind {
            return;
        }
    }
}

/// The way to Cider.
#[derive(Clone)]
pub(super) struct Client {
    port: u16,
    bus: Connection,
    key: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for Client {
    /// Without the key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").field("port", &self.port).finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("no program of this user listens there")]
    Away,
    #[error("it answers {0}")]
    Status(StatusCode),
    #[error("{0}")]
    Web(#[from] ureq::Error),
    #[error("{0}")]
    Read(#[from] io::Error),
    #[error("{0}")]
    Meaning(#[from] serde_json::Error),
}

#[derive(Deserialize)]
struct Playing {
    info: Info,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Info {
    name: Option<String>,
    url: Option<String>,
    in_favorites: Option<bool>,
    shuffle_mode: Option<u8>,
    repeat_mode: Option<u8>,
}

#[derive(Deserialize)]
struct Given {
    token: String,
}

impl Client {
    pub fn new(port: u16, bus: &Connection) -> Self {
        Self { port, bus: bus.clone(), key: Arc::default() }
    }

    async fn read(&self) -> (Answer, Instant) {
        let asked = Instant::now();
        let read = async { Ok::<_, Error>(serde_json::from_str::<Playing>(&self.call("/now-playing", None).await?)?) };
        let answer = match read.await {
            Ok(playing) => Answer::State(State::of(playing.info)),
            Err(Error::Status(StatusCode::FORBIDDEN)) => Answer::Refused,
            // Its channel is off, or it is still starting.
            Err(error) => {
                tracing::debug!("Cider says nothing: {error}");
                Answer::State(State::default())
            }
        };
        (answer, asked)
    }

    async fn tell(&self, what: &str, body: serde_json::Value) -> Result<(), Error> {
        self.call(what, Some(body.to_string())).await.map(drop)
    }

    async fn ask_for_key(&self) -> Result<String, Error> {
        *self.known_key() = None;
        let body = json!({ "app_name": "Dwerg", "scopes": ["playback", "library"] }).to_string();
        let answer = self.send("/api/v2/auth/request".into(), Some(body), ANSWERS).await?;
        let Given { token } = serde_json::from_str(&answer)?;
        *self.known_key() = Some(token.clone());
        Ok(token)
    }

    fn known_key(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.key.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks with the key there is, and when Cider does not take that, with the one in the keyring.
    async fn call(&self, what: &str, body: Option<String>) -> Result<String, Error> {
        let path = format!("{PLAYBACK}{what}");
        let refused = match self.send(path.clone(), body.clone(), PATIENCE).await {
            Err(error @ Error::Status(StatusCode::FORBIDDEN)) => error,
            answer => return answer,
        };
        let saved = keyring::load(&self.bus, &KEY).await.unwrap_or_else(|error| {
            tracing::info!("the keyring does not say Cider's key: {error}");
            None
        });
        if saved.is_none() || *self.known_key() == saved {
            return Err(refused);
        }
        *self.known_key() = saved;
        self.send(path, body, PATIENCE).await
    }

    async fn send(&self, path: String, body: Option<String>, patience: Duration) -> Result<String, Error> {
        let (port, key) = (self.port, self.known_key().clone());
        blocking::unblock(move || send(port, &path, key.as_deref(), body, patience)).await
    }
}

/// The key is for the Cider that listens now, on this computer. So nothing is sent through a proxy or on to elsewhere, and
/// no connection is used twice, at the other end of which somebody may still be who had the port before.
fn send(port: u16, path: &str, key: Option<&str>, body: Option<String>, patience: Duration) -> Result<String, Error> {
    if !is_ours(port)? {
        return Err(Error::Away);
    }
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(patience))
        .build();
    let agent = config.new_agent();
    let address = format!("http://127.0.0.1:{port}{path}");
    let mut answer = match body {
        None => {
            let ask = agent.get(address);
            key.into_iter().fold(ask, |ask, key| ask.header("apptoken", key)).call()?
        }
        Some(body) => {
            let ask = agent.post(address).header("content-type", "application/json");
            key.into_iter().fold(ask, |ask, key| ask.header("apptoken", key)).send(body)?
        }
    };
    match answer.status() {
        StatusCode::OK => Ok(answer.body_mut().read_to_string()?),
        status => Err(Error::Status(status)),
    }
}

/// Whether it is a program of this user that listens at a port, which anybody on the computer can take while it is free.
fn is_ours(port: u16) -> io::Result<bool> {
    let mut tables = String::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match fs::read_to_string(table) {
            Ok(table) => tables += &table,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(is_only(&tables, port, rustix::process::getuid().as_raw()))
}

/// Whether somebody listens at the port in the kernel's tables of sockets, and nobody but this user.
fn is_only(tables: &str, port: u16, user: u32) -> bool {
    /// `TCP_LISTEN` of `net/tcp_states.h`.
    const LISTENS: &str = "0A";
    let (port, user) = (format!(":{port:04X}"), user.to_string());
    let mut owners = tables.lines().filter_map(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        let (at, state, owner) = (fields.get(1)?, fields.get(3)?, fields.get(7)?);
        (at.ends_with(&port) && *state == LISTENS).then_some(*owner)
    });
    owners.next().is_some_and(|first| first == user && owners.all(|owner| owner == user))
}

impl State {
    fn of(info: Info) -> Self {
        Self {
            title: label(&info.name.unwrap_or_default()),
            liked: info.in_favorites,
            shuffle: info.shuffle_mode.map(|mode| mode == 1),
            repeat: info.repeat_mode.and_then(|mode| match mode {
                0 => Some(Repeat::Off),
                1 => Some(Repeat::Track),
                2 => Some(Repeat::Playlist),
                _ => None,
            }),
            apple_album: info.url.and_then(|url| album(&url)),
        }
    }
}

/// The album in an address like `https://music.apple.com/es/album/harbour-lights/1440833449?i=1440833458`.
fn album(address: &str) -> Option<AppleAlbum> {
    let address = Url::parse(address).ok().filter(|address| address.host_str() == Some("music.apple.com"))?;
    let mut parts = address.path_segments()?;
    let storefront = parts.next().filter(|country| country.len() == 2)?.to_owned();
    parts.next().filter(|kind| *kind == "album")?;
    let id = parts.next_back().filter(|id| !id.is_empty() && id.bytes().all(|digit| digit.is_ascii_digit()))?;
    Some(AppleAlbum { id: id.to_owned(), storefront })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cider_is_a_word_of_its_name() {
        assert!(is_named(["org.mpris.MediaPlayer2.cider.instance7"]));
        assert!(is_named(["org.mpris.MediaPlayer2.chromium", "sh.cider.Cider"]));
        assert!(!is_named(["org.mpris.MediaPlayer2.cidery", "Decider"]));
    }

    #[test]
    fn a_port_is_only_taken_where_this_user_alone_listens() {
        let line = |at: &str, state: &str, user: u32| {
            format!("   0: {at} 00000000:0000 {state} 00000000:00000000 00:00000000 00000000  {user}        0 4242 1\n")
        };
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let is_ours = |lines: &[String]| is_only(&(head.to_owned() + &lines.concat()), PORT, 1000);
        let ours = line("0100007F:2A0F", "0A", 1000);
        assert!(!is_ours(&[]));
        assert!(is_ours(std::slice::from_ref(&ours)));
        assert!(!is_ours(&[line("0100007F:2A0F", "0A", 1001)]));
        assert!(!is_ours(&[ours.clone(), line("00000000000000000000000000000000:2A0F", "0A", 1001)]));
        assert!(!is_ours(&[line("0100007F:2A0F", "01", 1000)]), "somebody who is connected does not listen");
        assert!(is_ours(&[ours, line("0100007F:0050", "0A", 0)]));
    }

    #[test]
    fn the_album_is_read_from_its_address() {
        let of = |address| album(address).map(|album| (album.storefront, album.id));
        let there = Some(("es".into(), "1440833449".into()));
        assert_eq!(of("https://music.apple.com/es/album/harbour-lights/1440833449?i=1440833458"), there);
        assert_eq!(of("https://music.apple.com/es/album/1440833449"), there);
        assert_eq!(of("https://music.apple.com/es/playlist/harbour/pl.1"), None);
        assert_eq!(of("https://example.org/es/album/1440833449"), None);
        assert_eq!(of(""), None);
    }
}
