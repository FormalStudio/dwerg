//! Kopuz' own channel, which knows what MPRIS has no word for: favourites, and which album it is at Apple Music. The
//! numbers are the fields of its `kopuz.proto`.

use std::{collections::HashSet, os::unix::net::UnixStream, path::Path, time::Duration};

use async_io::{Async, Timer};
use fs_kopuz::{
    Client, Error,
    http2::Call,
    pb::{DecodeError, Reader, Writer},
};
use futures_lite::future;

use super::{AppleAlbum, Repeat, label};

/// The app and its nightly, and then the same two as a Flatpak.
const SOCKETS: [&str; 4] = [
    "kopuz/kopuzd.sock",
    "kopuz-nightly/kopuzd.sock",
    "app/moe.kopuz.kopuz/kopuzd.sock",
    "app/moe.kopuz.kopuz.nightly/kopuzd-nightly.sock",
];

/// Until a link that was lost is looked for again.
pub(super) const RETRY: Duration = Duration::from_secs(3);

/// How long an answer may take.
const PATIENCE: Duration = Duration::from_secs(20);

/// The kind of a track that can be a favourite, unlike a station or a file.
const ORDINARY: i32 = 1;

/// The table that is told of when a favourite comes or goes.
const FAVORITES: i32 = 4;

/// How long to wait before it is looked for.
pub(super) struct Wait(pub Duration);

/// What Kopuz tells.
#[derive(Debug)]
pub(super) enum News {
    Found(Client),
    State(State),
    Favorites(HashSet<String>),
    Lost,
}

/// The track that Kopuz is on, and how it plays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    pub title: String,
    pub shuffle: bool,
    pub repeat: Option<Repeat>,
    pub apple_album: Option<AppleAlbum>,
    /// What a favourite is known by.
    key: Option<String>,
}

/// What is known from a Kopuz that answers.
#[derive(Clone, Debug)]
pub(super) struct Link {
    client: Client,
    favorites: HashSet<String>,
    state: Option<State>,
}

/// Something that Kopuz has to be told.
#[derive(Debug)]
pub(super) struct Order {
    client: Client,
    what: What,
}

#[derive(Debug)]
enum What {
    Favorite(String, bool),
    Shuffle(bool),
    Repeat(Repeat),
}

impl Link {
    pub fn new(client: Client) -> Self {
        Self { client, favorites: HashSet::new(), state: None }
    }

    pub fn state(&self) -> Option<&State> {
        self.state.as_ref()
    }

    pub fn show(&mut self, state: State) {
        self.state = Some(state);
    }

    pub fn favor(&mut self, favorites: HashSet<String>) {
        self.favorites = favorites;
    }

    pub fn liked(&self) -> Option<bool> {
        let key = self.state.as_ref()?.key.as_ref()?;
        Some(self.favorites.contains(key))
    }

    pub fn like(&mut self) -> Option<Order> {
        let key = self.state.as_ref()?.key.clone()?;
        let liked = !self.favorites.remove(&key);
        if liked {
            self.favorites.insert(key.clone());
        }
        Some(self.order(What::Favorite(key, liked)))
    }

    pub fn shuffle(&mut self) -> Option<Order> {
        let state = self.state.as_mut()?;
        state.shuffle = !state.shuffle;
        let what = What::Shuffle(state.shuffle);
        Some(self.order(what))
    }

    pub fn repeat(&mut self) -> Option<Order> {
        let state = self.state.as_mut()?;
        let next = state.repeat?.next();
        state.repeat = Some(next);
        Some(self.order(What::Repeat(next)))
    }

    fn order(&self, what: What) -> Order {
        Order { client: self.client.clone(), what }
    }
}

impl Order {
    /// Tells Kopuz. When it does not do it, what is so instead comes back.
    pub async fn carry_out(self) -> Vec<News> {
        let Self { client, what } = self;
        let told = match what {
            What::Favorite(key, liked) => in_time(client.set_favorite(&key, liked)).await,
            What::Shuffle(on) => set_mode(&client, 1, u64::from(on)).await,
            What::Repeat(repeat) => set_mode(&client, 2, number(repeat)).await,
        };
        let Err(error) = told else { return Vec::new() };
        tracing::warn!("Kopuz does not do what it is told: {error}");
        everything(&client).await.map(Vec::from).unwrap_or_default()
    }
}

/// Finds the Kopuz that is on the track of this title, as a nightly may run beside it, and tells what happens to it
/// until it is lost.
pub(super) async fn follow(runtime: &Path, title: &str, Wait(wait): Wait, mut tell: impl FnMut(News)) {
    if !wait.is_zero() {
        Timer::after(wait).await;
    }
    // Every Kopuz that does nothing is on no track.
    if title.is_empty() {
        return;
    }
    let Some(client) = find(runtime, title).await else { return };
    tell(News::Found(client.clone()));
    if let Err(error) = listen(&client, &mut tell).await {
        tracing::info!("Kopuz is gone: {error}");
    }
    tell(News::Lost);
}

async fn find(runtime: &Path, title: &str) -> Option<Client> {
    for socket in SOCKETS.map(|name| runtime.join(name)) {
        if !socket.exists() {
            continue;
        }
        let client = Client::new(socket);
        // A crash leaves a socket behind that nobody listens at.
        if state(&client).await.is_ok_and(|state| state.title == title) {
            return Some(client);
        }
    }
    None
}

async fn listen(client: &Client, tell: &mut impl FnMut(News)) -> Result<(), Error> {
    let subscribe = async { Call::start(connect(client).await?, "Subscribe", &[]).await };
    let mut events = in_time(subscribe).await?;
    // The first one is a resync, which is where everything is read.
    while let Some(message) = events.message().await? {
        match Told::read(&message)? {
            Told::State(state) => tell(News::State(state)),
            Told::Resync => everything(client).await?.into_iter().for_each(&mut *tell),
            Told::Favorites => tell(favorites(client).await?),
            Told::Other => {}
        }
    }
    Ok(())
}

async fn everything(client: &Client) -> Result<[News; 2], Error> {
    Ok([favorites(client).await?, News::State(state(client).await?)])
}

async fn favorites(client: &Client) -> Result<News, Error> {
    Ok(News::Favorites(in_time(client.favorites()).await?.refs.into_iter().collect()))
}

async fn state(client: &Client) -> Result<State, Error> {
    let ask = async { Call::unary(connect(client).await?, "GetPlayerState", &[]).await };
    Ok(State::read(&in_time(ask).await?)?)
}

async fn set_mode(client: &Client, field: u32, value: u64) -> Result<(), Error> {
    let mut mode = Writer::default();
    // What is left out stays as it is, so to turn something off has to be written.
    mode.optional_uint64(field, Some(value));
    in_time(async { Call::unary(connect(client).await?, "SetMode", &mode.into_bytes()).await }).await.map(drop)
}

async fn connect(client: &Client) -> Result<Async<UnixStream>, Error> {
    Ok(Async::<UnixStream>::connect(client.socket()).await?)
}

async fn in_time<T>(call: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    let late = async {
        Timer::after(PATIENCE).await;
        Err(Error::Io(std::io::ErrorKind::TimedOut.into()))
    };
    future::or(call, late).await
}

fn number(repeat: Repeat) -> u64 {
    match repeat {
        Repeat::Off => 1,
        Repeat::Playlist => 2,
        Repeat::Track => 3,
    }
}

impl State {
    fn read(message: &[u8]) -> Result<Self, DecodeError> {
        let mut state = Self::default();
        let (mut fades_out, mut row) = (None, None);
        let mut fields = Reader::new(message);
        while let Some((field, value)) = fields.field()? {
            match field {
                7 => {
                    let mut queue = Reader::new(value.bytes()?);
                    while let Some((field, value)) = queue.field()? {
                        match field {
                            4 => state.shuffle = value.bool()?,
                            5 => {
                                let repeat = value.uint64()?;
                                let all = [Repeat::Off, Repeat::Playlist, Repeat::Track];
                                state.repeat = all.into_iter().find(|one| number(*one) == repeat);
                            }
                            _ => {}
                        }
                    }
                }
                10 => {
                    let mut fade = Reader::new(value.bytes()?);
                    while let Some((field, value)) = fade.field()? {
                        if field == 4 {
                            fades_out = Some(value.bytes()?);
                        }
                    }
                }
                14 => row = Some(value.bytes()?),
                _ => {}
            }
        }
        // While one track fades into the next, the one on show is still the first.
        if let Some(track) = fades_out.or(row) {
            state.read_track(track)?;
        }
        Ok(state)
    }

    fn read_track(&mut self, message: &[u8]) -> Result<(), DecodeError> {
        let (mut key, mut kind) = (String::new(), 0);
        let mut fields = Reader::new(message);
        while let Some((field, value)) = fields.field()? {
            match field {
                1 => key = value.string()?,
                3 => self.title = label(&value.string()?),
                6 => {
                    let album = value.string()?;
                    let id = album.strip_prefix("applemusic:").filter(|id| !id.is_empty());
                    let id = id.filter(|id| id.bytes().all(|digit| digit.is_ascii_digit()));
                    self.apple_album = id.map(|id| AppleAlbum { id: id.into(), storefront: "us".into() });
                }
                12 => kind = value.int32()?,
                _ => {}
            }
        }
        self.key = Some(key).filter(|key| kind == ORDINARY && !key.is_empty());
        Ok(())
    }
}

/// An event of `Subscribe`.
#[derive(Debug, PartialEq)]
enum Told {
    State(State),
    /// Something was missed, so all of it has to be read.
    Resync,
    Favorites,
    Other,
}

impl Told {
    fn read(envelope: &[u8]) -> Result<Self, DecodeError> {
        let mut told = Self::Other;
        let mut fields = Reader::new(envelope);
        while let Some((field, value)) = fields.field()? {
            if field != 2 {
                continue;
            }
            let mut event = Reader::new(value.bytes()?);
            while let Some((field, value)) = event.field()? {
                match field {
                    1 => told = Self::State(State::read(value.bytes()?)?),
                    6 => {
                        let mut change = Reader::new(value.bytes()?);
                        while let Some((field, value)) = change.field()? {
                            if field == 1 && value.int32()? == FAVORITES {
                                told = Self::Favorites;
                            }
                        }
                    }
                    12 => told = Self::Resync,
                    _ => {}
                }
            }
        }
        Ok(told)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(write: impl FnOnce(&mut Writer)) -> Vec<u8> {
        let mut writer = Writer::default();
        write(&mut writer);
        writer.into_bytes()
    }

    fn track(title: &str, album: &str, kind: i32) -> Vec<u8> {
        message(|track| {
            track.string(1, &format!("key of {title}"));
            track.string(3, title);
            track.string(6, album);
            track.enumeration(12, kind);
        })
    }

    #[test]
    fn the_track_that_fades_out_is_on_show_until_it_has() {
        let next = track("Next", "", ORDINARY);
        let fade = message(|fade| fade.bytes(4, &track("Before", "", ORDINARY)));
        let title = |state: &[u8]| State::read(state).unwrap().title;
        assert_eq!(title(&message(|state| state.bytes(14, &next))), "Next");
        let fades = message(|state| {
            state.bytes(10, &fade);
            state.bytes(14, &next);
        });
        assert_eq!(title(&fades), "Before");
        let has_faded = message(|state| {
            state.bytes(10, &[]);
            state.bytes(14, &next);
        });
        assert_eq!(title(&has_faded), "Next");
    }

    #[test]
    fn only_an_ordinary_track_can_be_a_favourite_and_only_a_number_is_an_album() {
        let read = |album, kind| State::read(&message(|state| state.bytes(14, &track("A", album, kind)))).unwrap();
        assert_eq!(read("", ORDINARY).key.as_deref(), Some("key of A"));
        assert_eq!(read("", 2).key, None);
        assert_eq!(read("applemusic:1440833449", 1).apple_album.unwrap().id, "1440833449");
        assert_eq!(
            ["applemusic:", "applemusic:12a", "local:12"].map(|album| read(album, 1).apple_album),
            [const { None }; 3]
        );
    }

    #[test]
    fn what_a_later_kopuz_tells_is_passed_over() {
        let event = |write: &dyn Fn(&mut Writer)| Told::read(&message(|all| all.bytes(2, &message(write)))).unwrap();
        assert_eq!(event(&|event| event.bytes(12, &[])), Told::Resync);
        assert_eq!(event(&|event| event.bytes(6, &message(|change| change.enumeration(1, 4)))), Told::Favorites);
        assert_eq!(event(&|event| event.bytes(6, &message(|change| change.enumeration(1, 6)))), Told::Other);
        assert_eq!(event(&|event| event.bytes(40, b"new")), Told::Other);
        assert!(Told::read(&[0x12, 0x7f]).is_err(), "it was cut off");
    }
}
