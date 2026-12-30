//! What plays: the players on the bus, which of them counts, and what it can be told.
//!
//! [`follow`] tells what happens on the bus, [`Players`] is what is known from it, and [`carry_out`] does what
//! [`Players::press`] asks for. Behaviour, limits and times are those of the Now Playing extension for
//! GNOME (`docs/design/now-playing/spec.md`).

pub mod apple;
pub mod battery;
pub mod capture;
mod cider;
pub mod cover;
pub mod film;
mod kopuz;
mod mpris;
pub mod spectrum;
pub(crate) mod unit;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use zbus::{
    Connection,
    zvariant::{ObjectPath, OwnedObjectPath, Value},
};

pub use cider::{is_named as is_cider, keep_cider_key};
pub use mpris::follow;
pub use zbus::Connection as Bus;

use crate::text::one_line;

/// Where the channels of the apps are that have one of their own.
#[derive(Clone, Debug)]
pub struct Channels {
    /// The folder in which Kopuz has its socket, `XDG_RUNTIME_DIR`.
    pub runtime: Option<PathBuf>,
    /// The port that Cider listens at.
    pub cider: u16,
}

impl Channels {
    /// Those of the session that this process is in.
    pub fn of_session() -> Self {
        Self { runtime: std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from), cider: cider::PORT }
    }
}

/// The part of a player's bus name that all have.
const PREFIX: &str = "org.mpris.MediaPlayer2.";

const LONGEST: usize = 512;

/// What a player says of itself, as it is shown. A web page can put anything of any length in a title.
fn label(text: &str) -> String {
    one_line(text).chars().take(LONGEST).collect()
}

/// What comes after the last track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    /// Nothing.
    Off,
    /// The first one again.
    Playlist,
    /// It never comes, as this track starts again.
    Track,
}

impl Repeat {
    fn next(self) -> Self {
        match self {
            Self::Off => Self::Playlist,
            Self::Playlist => Self::Track,
            Self::Track => Self::Off,
        }
    }
}

/// An album at Apple Music.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleAlbum {
    /// Its number there.
    pub id: String,
    /// The country whose shop has it under that number.
    pub storefront: String,
}

/// What a player says it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Identity {
    name: String,
    desktop_entry: Option<String>,
    can_raise: bool,
}

/// What a player says it is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Report {
    playing: bool,
    title: String,
    artist: String,
    album: String,
    art_url: String,
    length: Option<Duration>,
    track: Option<OwnedObjectPath>,
    can_control: bool,
    can_play: bool,
    can_pause: bool,
    can_go_next: bool,
    can_go_previous: bool,
    can_seek: bool,
    shuffle: Option<bool>,
    repeat: Option<Repeat>,
}

/// Something that happened to the players.
#[derive(Debug)]
pub struct Event {
    player: String,
    news: News,
}

#[derive(Debug)]
enum News {
    Came,
    Left,
    Process(u32),
    App(String),
    Identity(Identity),
    Report(Report),
    Position(Duration),
    Kopuz(kopuz::News),
    Cider(cider::News),
}

/// One player.
#[derive(Clone, Debug)]
pub struct Player {
    bus_name: String,
    process: Option<u32>,
    app: Option<String>,
    identity: Identity,
    report: Report,
    began: Option<Instant>,
    /// Where it was in the track, and when.
    position: (Duration, Instant),
    kopuz: Option<kopuz::Link>,
    cider: Option<cider::Link>,
}

impl Player {
    fn new(bus_name: String, now: Instant) -> Self {
        Self {
            bus_name,
            process: None,
            app: None,
            identity: Identity::default(),
            report: Report::default(),
            began: None,
            position: (Duration::ZERO, now),
            kopuz: None,
            cider: None,
        }
    }

    /// Its name on the bus, which tells it from the others.
    pub fn bus_name(&self) -> &str {
        &self.bus_name
    }

    /// The process it runs in.
    pub fn process(&self) -> Option<u32> {
        self.process
    }

    /// The id of the app that this process was started as.
    pub fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// What it calls itself, which can be nothing.
    pub fn name(&self) -> &str {
        &self.identity.name
    }

    /// The name of its desktop file. Some give the class of their window there.
    pub fn desktop_entry(&self) -> Option<&str> {
        self.identity.desktop_entry.as_deref()
    }

    /// Whether something is heard of it.
    pub fn is_playing(&self) -> bool {
        self.report.playing
    }

    /// The track's title.
    pub fn title(&self) -> &str {
        &self.report.title
    }

    /// Who plays it, or nothing.
    pub fn artist(&self) -> &str {
        &self.report.artist
    }

    /// The album it is on, or nothing.
    pub fn album(&self) -> &str {
        &self.report.album
    }

    /// Where its cover is, or nothing. [`cover::load`] takes it.
    pub fn art_url(&self) -> &str {
        &self.report.art_url
    }

    /// How long the track is. A live stream has no length.
    pub fn length(&self) -> Option<Duration> {
        self.report.length
    }

    /// How far into the track it is, counted on from what the player said last.
    pub fn position(&self, now: Instant) -> Duration {
        let (position, at) = self.position;
        let since = if self.report.playing { now.saturating_duration_since(at) } else { Duration::ZERO };
        let position = position.saturating_add(since);
        self.report.length.map_or(position, |length| position.min(length))
    }

    /// Whether there is a next track.
    pub fn can_go_next(&self) -> bool {
        self.report.can_go_next
    }

    /// Whether there is a track before this one.
    pub fn can_go_previous(&self) -> bool {
        self.report.can_go_previous
    }

    /// Whether it can be paused, or played when it is.
    pub fn can_toggle(&self) -> bool {
        if self.report.playing { self.report.can_pause } else { self.report.can_play }
    }

    /// Whether another place in the track can be chosen.
    pub fn can_seek(&self) -> bool {
        self.report.can_seek && self.report.length.is_some() && self.report.track.is_some()
    }

    /// Whether the track is one of the user's favourites, if the player can say.
    pub fn liked(&self) -> Option<bool> {
        let liked = match &self.cider {
            Some(cider) => cider.state.liked?,
            None => self.kopuz.as_ref()?.liked()?,
        };
        Some(liked && self.is_in_step())
    }

    /// Whether the order is random, if the player has that.
    pub fn shuffle(&self) -> Option<bool> {
        match &self.cider {
            Some(cider) => cider.state.shuffle,
            None => self.own().map_or(self.report.shuffle, |state| Some(state.shuffle)),
        }
    }

    /// What comes after the last track, if the player can choose.
    pub fn repeat(&self) -> Option<Repeat> {
        match &self.cider {
            Some(cider) => cider.state.repeat,
            None => self.own().map_or(self.report.repeat, |state| state.repeat),
        }
    }

    /// The album at Apple Music, if the player knows it.
    pub fn apple_album(&self) -> Option<&AppleAlbum> {
        if !self.is_in_step() {
            return None;
        }
        match &self.cider {
            Some(cider) => cider.state.apple_album.as_ref(),
            None => self.own()?.apple_album.as_ref(),
        }
    }

    /// Whether the app says nothing of itself until the user lets the shell ask, and whether it asks the user just now.
    pub fn wants_permission(&self) -> Option<bool> {
        self.cider.as_ref().filter(|cider| cider.refuses).map(|cider| cider.asks)
    }

    fn own(&self) -> Option<&kopuz::State> {
        self.kopuz.as_ref()?.state()
    }

    /// Whether what the app itself says is of the track on show, and not still of the one before.
    fn is_in_step(&self) -> bool {
        let title = match &self.cider {
            Some(cider) => Some(&cider.state.title),
            None => self.own().map(|state| &state.title),
        };
        title == Some(&self.report.title)
    }

    fn hear(&mut self, news: News, now: Instant) {
        match news {
            News::Came | News::Left => {}
            News::Process(process) => self.process = Some(process),
            News::App(app) => self.app = Some(app),
            News::Identity(identity) => self.identity = identity,
            News::Report(report) => {
                if report.playing && !self.report.playing {
                    self.began = Some(now);
                }
                let is_same = report.title == self.report.title;
                self.position = (if is_same { self.position(now) } else { Duration::ZERO }, now);
                self.report = report;
            }
            News::Position(position) => self.position = (position, now),
            News::Kopuz(kopuz::News::Lost) => self.kopuz = None,
            News::Kopuz(kopuz::News::Found(client)) => self.kopuz = Some(kopuz::Link::new(client)),
            News::Kopuz(kopuz::News::State(state)) => {
                if let Some(link) = &mut self.kopuz {
                    link.show(state);
                }
            }
            News::Kopuz(kopuz::News::Favorites(favorites)) => {
                if let Some(link) = &mut self.kopuz {
                    link.favor(favorites);
                }
            }
            News::Cider(cider::News::Found(client)) => self.cider = Some(cider::Link::new(client)),
            News::Cider(cider::News::Answer(answer, asked)) => {
                if let Some(link) = &mut self.cider {
                    link.hear(answer, asked);
                }
            }
            News::Cider(cider::News::Asked { is_too_old }) => {
                if let Some(link) = &mut self.cider {
                    (link.asks, link.is_too_old) = (false, is_too_old);
                }
            }
        }
    }

    fn press(&mut self, press: Press, now: Instant) -> Option<What> {
        let is_in_step = self.is_in_step();
        if let Some(cider) = &mut self.cider {
            let order = match press {
                Press::Like => is_in_step.then(|| cider.like(now)),
                Press::Shuffle => Some(cider.shuffle(now)),
                Press::Repeat => Some(cider.repeat(now)),
                Press::Connect => Some(cider.ask(now)),
                _ => None,
            };
            if let Some(order) = order {
                return order.map(What::Cider);
            }
        }
        let link = self.kopuz.as_mut().filter(|link| link.state().is_some());
        match press {
            Press::PlayPause => self.can_toggle().then_some(What::Call("PlayPause")),
            Press::Pause => self.report.can_pause.then_some(What::Call("Pause")),
            Press::Stop => self.report.can_control.then_some(What::Call("Stop")),
            Press::Next => self.report.can_go_next.then_some(What::Call("Next")),
            Press::Previous => self.report.can_go_previous.then_some(What::Call("Previous")),
            Press::Seek(to) => {
                let track = self.report.track.clone().filter(|_| self.can_seek())?;
                self.position = (to, now);
                Some(What::SetPosition(track, i64::try_from(to.as_micros()).ok()?))
            }
            Press::Raise => self.identity.can_raise.then_some(What::Raise),
            Press::Connect => None,
            Press::Like => link.filter(|_| is_in_step)?.like().map(What::Kopuz),
            Press::Shuffle => match link {
                Some(link) => link.shuffle().map(What::Kopuz),
                None => self.report.shuffle.map(|on| What::Set("Shuffle", Value::from(!on))),
            },
            Press::Repeat => match link {
                Some(link) => link.repeat().map(What::Kopuz),
                None => self.report.repeat.map(|now| What::Set("LoopStatus", Value::from(mpris::word(now.next())))),
            },
        }
    }
}

/// What the user wants of the player on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// To play, or to pause.
    PlayPause,
    /// To pause without resuming an already paused player.
    Pause,
    /// To stop playback.
    Stop,
    /// The next track.
    Next,
    /// The track before.
    Previous,
    /// Another place in the track.
    Seek(Duration),
    /// The track among the favourites, or not any more.
    Like,
    /// A random order, or not any more.
    Shuffle,
    /// The next way to repeat.
    Repeat,
    /// Its window.
    Raise,
    /// Permission to ask the app for what MPRIS does not say, which the app asks the user for.
    Connect,
}

/// What a player has to be told. [`carry_out`] tells it.
#[derive(Debug)]
pub struct Command {
    player: String,
    what: What,
}

impl Command {
    /// Whom it is for, by the name on the bus.
    pub fn player(&self) -> &str {
        &self.player
    }
}

#[derive(Debug)]
enum What {
    Call(&'static str),
    SetPosition(OwnedObjectPath, i64),
    Set(&'static str, Value<'static>),
    Raise,
    SayPosition,
    Kopuz(kopuz::Order),
    Cider(cider::Order),
}

/// Tells a player. What comes back, if anything, is for [`Players::hear`].
pub async fn carry_out(bus: &Connection, Command { player, what }: Command, mut hear: impl FnMut(Event)) {
    let mut tell = |news| hear(Event { player: player.clone(), news });
    let told = match what {
        What::Kopuz(order) => {
            return order.carry_out().await.into_iter().for_each(|news| tell(News::Kopuz(news)));
        }
        What::Cider(order) => return order.carry_out(|news| tell(News::Cider(news))).await,
        What::Call(method) => mpris::call(bus, &player, mpris::PLAYER, method, &()).await,
        What::Raise => mpris::call(bus, &player, mpris::ROOT, "Raise", &()).await,
        What::SetPosition(track, to) => {
            mpris::call(bus, &player, mpris::PLAYER, "SetPosition", &(ObjectPath::from(track), to)).await
        }
        What::SayPosition => {
            return mpris::position(bus, &player).await.map(News::Position).into_iter().for_each(tell);
        }
        What::Set(property, value) => mpris::set(bus, &player, property, value).await,
    };
    if let Err(error) = told {
        tracing::warn!("{player} does not do what it is told: {error}");
    }
}

/// All players, and which of them is on show.
#[derive(Clone, Debug, Default)]
pub struct Players {
    all: Vec<Player>,
    current: Option<String>,
    selected: Option<String>,
}

impl Players {
    /// Takes in what [`follow`] tells.
    pub fn hear(&mut self, Event { player, news }: Event, now: Instant) {
        match news {
            News::Came => self.all.push(Player::new(player, now)),
            News::Left => self.all.retain(|known| known.bus_name != player),
            news => {
                if let Some(known) = self.all.iter_mut().find(|known| known.bus_name == player) {
                    known.hear(news, now);
                }
            }
        }
        self.pick();
    }

    /// The player on show.
    pub fn current(&self) -> Option<&Player> {
        let current = self.current.as_ref()?;
        self.all.iter().find(|player| player.bus_name == *current)
    }

    /// Whether a player refuses and is too old to ask the user, who has to make a key in it then.
    pub fn wants_key(&self, bus_name: &str) -> bool {
        let player = self.all.iter().find(|player| player.bus_name == bus_name);
        player.and_then(|player| player.cider.as_ref()).is_some_and(|cider| cider.refuses && cider.is_too_old)
    }

    /// Those that can be on show, in the order in which they came. A browser keeps a player without a track after the
    /// tab that played is gone.
    pub fn sources(&self) -> impl Iterator<Item = &Player> {
        self.all.iter().filter(|player| !player.report.title.is_empty())
    }

    /// The bus name of the one the user has chosen.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Shows this player for as long as it has a track, or the one that counts with `None`.
    pub fn select(&mut self, bus_name: Option<String>) {
        self.selected = bus_name;
        self.pick();
    }

    /// What has to be told to the player on show, unless it can not do that.
    pub fn press(&mut self, press: Press, now: Instant) -> Option<Command> {
        let current = self.current.clone()?;
        let player = self.all.iter_mut().find(|player| player.bus_name == current)?;
        Some(Command { what: player.press(press, now)?, player: current })
    }

    /// What asks the player on show where it is. It is known already, but a player can move without a word.
    pub fn ask_position(&self) -> Option<Command> {
        Some(Command { player: self.current.clone()?, what: What::SayPosition })
    }

    /// The one the user has chosen, else the last that began among those that play, else the one before, else the first.
    fn pick(&mut self) {
        let named = |name: &Option<String>| self.sources().find(|player| Some(&player.bus_name) == name.as_ref());
        let playing = || self.sources().filter(|player| player.report.playing).max_by_key(|player| player.began);
        let next = named(&self.selected)
            .or_else(playing)
            .or_else(|| named(&self.current))
            .or_else(|| self.sources().next())
            .map(|player| player.bus_name.clone());
        self.current = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn song(title: &str, playing: bool) -> Report {
        let track = ObjectPath::from_static_str_unchecked("/track/1").into();
        Report {
            playing,
            title: title.into(),
            length: Some(100 * SECOND),
            track: Some(track),
            can_seek: true,
            ..Report::default()
        }
    }

    struct Heard(Players, Instant);

    impl Heard {
        fn new(players: &[&str]) -> Self {
            let mut heard = Self(Players::default(), Instant::now());
            players.iter().for_each(|player| heard.hear(player, News::Came));
            heard
        }

        /// Each thing is heard a second after the one before.
        fn hear(&mut self, player: &str, news: News) {
            self.1 += SECOND;
            self.0.hear(Event { player: player.into(), news }, self.1);
        }

        fn shown(&self) -> Option<&str> {
            self.0.current().map(Player::bus_name)
        }

        fn position(&self, later: Duration) -> Duration {
            self.0.current().unwrap().position(self.1 + later)
        }
    }

    #[test]
    fn the_last_that_began_to_play_counts() {
        let mut heard = Heard::new(&["a", "b", "c"]);
        assert_eq!(heard.shown(), None, "none has a track");
        heard.hear("b", News::Report(song("B", false)));
        heard.hear("a", News::Report(song("A", false)));
        assert_eq!(heard.shown(), Some("b"), "it was there and none plays");
        heard.hear("c", News::Report(song("C", true)));
        heard.hear("a", News::Report(song("A", true)));
        assert_eq!(heard.shown(), Some("a"));
        // The next track is no new beginning.
        heard.hear("c", News::Report(song("C 2", true)));
        assert_eq!(heard.shown(), Some("a"));
        heard.hear("a", News::Report(song("A", false)));
        assert_eq!(heard.shown(), Some("c"));
        heard.hear("c", News::Report(song("C 2", false)));
        assert_eq!(heard.shown(), Some("c"), "it stays when all are paused");
        heard.hear("c", News::Report(song("", true)));
        assert_eq!(heard.shown(), Some("a"), "one without a track is not shown");
        assert_eq!(heard.0.sources().map(Player::bus_name).collect::<Vec<_>>(), ["a", "b"]);
        heard.hear("a", News::Left);
        heard.hear("b", News::Left);
        assert_eq!(heard.shown(), None);
    }

    #[test]
    fn what_the_user_chose_is_shown_while_it_has_a_track() {
        let mut heard = Heard::new(&["a", "b"]);
        heard.hear("a", News::Report(song("A", true)));
        heard.hear("b", News::Report(song("B", false)));
        heard.0.select(Some("b".into()));
        assert_eq!(heard.shown(), Some("b"), "though it is paused");
        heard.hear("b", News::Report(song("", false)));
        assert_eq!((heard.shown(), heard.0.selected()), (Some("a"), Some("b")));
        heard.hear("b", News::Report(song("B 2", false)));
        assert_eq!(heard.shown(), Some("b"));
        heard.0.select(None);
        assert_eq!(heard.shown(), Some("a"));
    }

    #[test]
    fn the_position_goes_on_from_what_the_player_said() {
        let mut heard = Heard::new(&["a"]);
        heard.hear("a", News::Report(song("A", true)));
        heard.hear("a", News::Position(10 * SECOND));
        assert_eq!(heard.position(5 * SECOND), 15 * SECOND);
        assert_eq!(heard.position(500 * SECOND), 100 * SECOND, "never past the end");
        heard.hear("a", News::Report(song("A", false)));
        assert_eq!(heard.position(5 * SECOND), 11 * SECOND, "it stands where it was paused");
        heard.hear("a", News::Report(song("A 2", true)));
        assert_eq!(heard.position(2 * SECOND), 2 * SECOND, "another track is at its start until the player says");
        let live = Report { length: None, ..song("Live", true) };
        heard.hear("a", News::Report(live));
        assert_eq!(heard.position(500 * SECOND), 500 * SECOND);
    }

    #[test]
    fn a_place_is_chosen_at_once_and_only_where_that_can_be() {
        let mut heard = Heard::new(&["a"]);
        heard.hear("a", News::Report(song("A", true)));
        let now = heard.1;
        let command = heard.0.press(Press::Seek(50 * SECOND), now).unwrap();
        assert!(matches!(command.what, What::SetPosition(_, 50_000_000)));
        assert_eq!(heard.position(SECOND), 51 * SECOND);
        let can_not = [
            Report { can_seek: false, ..song("A", true) },
            Report { length: None, ..song("A", true) },
            Report { track: None, ..song("A", true) },
        ];
        for report in can_not {
            heard.hear("a", News::Report(report));
            assert!(!heard.0.current().unwrap().can_seek());
            assert!(heard.0.press(Press::Seek(SECOND), now).is_none());
        }
    }

    #[test]
    fn a_player_is_only_told_what_it_can_do() {
        let all = [
            Press::PlayPause,
            Press::Pause,
            Press::Stop,
            Press::Next,
            Press::Previous,
            Press::Like,
            Press::Shuffle,
            Press::Repeat,
        ];
        let told = |report: Report| {
            let mut heard = Heard::new(&["a"]);
            heard.hear("a", News::Report(report));
            all.into_iter().filter(|press| heard.0.press(*press, heard.1).is_some()).collect::<Vec<_>>()
        };
        assert_eq!(told(song("A", true)), []);
        assert_eq!(told(Report { can_play: true, ..song("A", true) }), []);
        assert_eq!(told(Report { can_pause: true, ..song("A", true) }), [Press::PlayPause, Press::Pause]);
        assert_eq!(told(Report { can_control: true, ..song("A", false) }), [Press::Stop]);
        assert_eq!(told(Report { can_play: true, ..song("A", false) }), [Press::PlayPause]);
        let modes = Report { shuffle: Some(false), repeat: Some(Repeat::Off), can_go_next: true, ..song("A", true) };
        assert_eq!(told(modes), [Press::Next, Press::Shuffle, Press::Repeat]);
    }
}
