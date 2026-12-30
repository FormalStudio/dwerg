//! The players' side of D-Bus: MPRIS, <https://specifications.freedesktop.org/mpris-spec/latest/>.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    future::{pending, poll_fn},
    pin::Pin,
    task::Poll,
    time::Duration,
};

use futures_lite::future;
use zbus::{
    Connection, MatchRule, Message,
    fdo::{DBusProxy, PropertiesProxy},
    message::Type,
    names::{BusName, InterfaceName},
    zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Value},
};

use crate::bus::{Inbox, hear as hear_bus, owner};

use super::{Channels, Event, Identity, News, PREFIX, Repeat, Report, cider, kopuz, label, unit};

const PATH: &str = "/org/mpris/MediaPlayer2";
pub(super) const ROOT: &str = "org.mpris.MediaPlayer2";
pub(super) const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

type Props = HashMap<String, OwnedValue>;
type Later<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Tells `hear` everything that happens to the players on this bus, until the bus is gone. It polls nothing, and one player
/// that hangs holds up no other.
pub async fn follow(bus: &Connection, channels: &Channels, hear: impl FnMut(Event)) -> zbus::Result<()> {
    let hear = RefCell::new(hear);
    let tell = |player: &str, news| (hear.borrow_mut())(Event { player: player.to_owned(), news });
    let dbus = DBusProxy::new(bus).await?;
    // Every other name that comes or goes would wake the shell.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg0ns(ROOT)?
        .build();
    let mut names = hear_bus(bus, [rule], Names { is_missed: true, ..Names::default() }).await?;

    let players: RefCell<Vec<(String, Later<'_, ()>)>> = RefCell::default();
    let come = |name: String| {
        tell(&name, News::Came);
        let player = Watched { bus, name: name.clone(), channels, tell: &tell };
        let run = async move {
            if let Err(error) = player.run().await {
                tracing::warn!("{} can not be followed: {error}", player.name);
            }
        };
        players.borrow_mut().push((name, Box::pin(run)));
    };
    let leaves = |name: &str| {
        let known = players.borrow().iter().position(|(known, _)| known == name);
        if let Some(known) = known {
            drop(players.borrow_mut().remove(known));
            tell(name, News::Left);
        }
    };
    let changes = async {
        while let Some(name) = names.next_of(Names::take).await {
            match name {
                Named::One(name, is_there) => {
                    leaves(&name);
                    if is_there {
                        come(name);
                    }
                }
                Named::All => {
                    let there = dbus.list_names().await?;
                    let known: Vec<_> = players.borrow().iter().map(|(name, _)| name.clone()).collect();
                    known.iter().for_each(|name| leaves(name));
                    there.iter().filter(|name| name.starts_with(PREFIX)).for_each(|name| come(name.to_string()));
                }
            }
        }
        Ok(())
    };
    let run = poll_fn(|context| {
        players.borrow_mut().retain_mut(|(_, player)| player.as_mut().poll(context).is_pending());
        Poll::Pending
    });
    future::or(changes, run).await
}

/// Players that come or go and wait. Whoever reads them waits for one answer at the most.
const MAX_NAMES: usize = 1024;

/// Which players have come or gone, each once with what it is now. Of more than there is room for all are looked at again.
#[derive(Default)]
struct Names {
    changed: VecDeque<(String, bool)>,
    is_missed: bool,
}

enum Named {
    One(String, bool),
    All,
}

impl Inbox for Names {
    fn put(&mut self, message: &Message) {
        let Some((name, new)) = owner(message).filter(|(name, _)| name.starts_with(PREFIX)) else { return };
        self.changed.retain(|(other, _)| *other != name);
        if self.changed.len() == MAX_NAMES {
            self.changed.clear();
            self.is_missed = true;
        }
        self.changed.push_back((name, !new.is_empty()));
    }
}

impl Names {
    fn take(&mut self) -> Option<Named> {
        if std::mem::take(&mut self.is_missed) {
            return Some(Named::All);
        }
        self.changed.pop_front().map(|(name, is_there)| Named::One(name, is_there))
    }
}

/// The properties that [`report_of`] reads.
const KEPT: [&str; 10] = [
    "PlaybackStatus",
    "Shuffle",
    "LoopStatus",
    "CanControl",
    "CanPlay",
    "CanPause",
    "CanGoNext",
    "CanGoPrevious",
    "CanSeek",
    "Metadata",
];

/// What a player says of itself. Of each property only the last value matters, and of its place the last.
#[derive(Default)]
struct Says {
    player: String,
    owner: String,
    is_root: bool,
    /// The values, and whether one has to be asked for.
    changed: Option<(Props, bool)>,
    seeked: Option<i64>,
}

impl Inbox for Says {
    fn put(&mut self, message: &Message) {
        let (header, body) = (message.header(), message.body());
        if header.sender().is_none_or(|sender| sender.as_str() != self.owner) {
            return;
        }
        match header.member().map(|member| member.as_str()) {
            Some("PropertiesChanged") => match body.deserialize::<(String, Props, Vec<String>)>() {
                Ok((interface, _, _)) if interface == ROOT => self.is_root = true,
                Ok((_, mut values, invalid)) => {
                    values.retain(|name, _| KEPT.contains(&&**name));
                    let (known, is_asked) = self.changed.get_or_insert_default();
                    known.extend(values);
                    *is_asked |= !invalid.is_empty();
                }
                Err(error) => {
                    tracing::warn!("{} tells something else than what has changed: {error}", self.player);
                }
            },
            Some("Seeked") => self.seeked = body.deserialize().ok().or(self.seeked),
            _ => {}
        }
    }
}

impl Says {
    fn take(&mut self) -> Option<Wake> {
        if std::mem::take(&mut self.is_root) {
            return Some(Wake::Root);
        }
        let changed = self.changed.take().map(|(values, is_asked)| Wake::Changed(values, is_asked));
        changed.or_else(|| self.seeked.take().map(Wake::Seeked))
    }
}

/// What a player's own loop waits for.
enum Wake {
    Root,
    Changed(Props, bool),
    Seeked(i64),
    Identity(Props),
    Report(Props),
    Position(Option<Duration>),
    Unlinked,
    Gone,
}

struct Watched<'a, T> {
    bus: &'a Connection,
    name: String,
    channels: &'a Channels,
    tell: &'a T,
}

impl<T: Fn(&str, News)> Watched<'_, T> {
    fn tell(&self, news: News) {
        (self.tell)(&self.name, news);
    }

    async fn run(&self) -> zbus::Result<()> {
        let dbus = DBusProxy::new(self.bus).await?;
        // With its own address nobody has to look up who has the name.
        let owner = dbus.get_name_owner(BusName::try_from(&*self.name)?).await?;
        if let Ok(process) = dbus.get_connection_unix_process_id(BusName::from(owner.inner().clone())).await {
            self.tell(News::Process(process));
            unit::app_of(process).into_iter().for_each(|app| self.tell(News::App(app)));
        }
        let properties =
            PropertiesProxy::builder(self.bus).destination(owner.inner().clone())?.path(PATH)?.build().await?;
        let from = || MatchRule::builder().msg_type(Type::Signal).sender(owner.inner().clone())?.path(PATH);
        let changes = from()?.interface("org.freedesktop.DBus.Properties")?.member("PropertiesChanged")?.build();
        let seeks = from()?.interface(PLAYER)?.member("Seeked")?.build();
        let says = Says { player: self.name.clone(), owner: owner.to_string(), ..Says::default() };
        let mut says = hear_bus(self.bus, [changes, seeks], says).await?;

        let all = |interface| {
            let read = properties.get_all(InterfaceName::from_static_str_unchecked(interface));
            async move { read.await.unwrap_or_default() }
        };
        let place = || position(self.bus, &self.name);
        let is_linked = Cell::new(false);
        let mut identity: Option<Later<'_, _>> = Some(Box::pin(all(ROOT)));
        let mut report: Option<Later<'_, _>> = Some(Box::pin(all(PLAYER)));
        let mut position: Option<Later<'_, _>> = None;
        let mut link: Option<Later<'_, ()>> = None;
        let has_kopuz = self.name[PREFIX.len()..].starts_with("kopuz");
        let mut cider = None;
        if !has_kopuz && cider::is_named([&*self.name]) {
            cider = Some(self.find_cider());
        }
        let mut known = Props::new();
        let mut playing = false;
        let mut title = String::new();
        loop {
            let said = async { says.next_of(Says::take).await.unwrap_or(Wake::Gone) };
            let answered = future::or(
                async { Wake::Identity(answer(&mut identity).await) },
                future::or(async { Wake::Report(answer(&mut report).await) }, async {
                    Wake::Position(answer(&mut position).await)
                }),
            );
            let unlinked = async {
                answer(&mut link).await;
                Wake::Unlinked
            };
            let wake = future::or(said, future::or(answered, unlinked)).await;
            let is_new = match wake {
                Wake::Gone => return Ok(()),
                Wake::Root => {
                    identity = Some(Box::pin(all(ROOT)));
                    false
                }
                // What is asked for now is newer than what this says, or than what was asked for before it.
                Wake::Changed(_, true) => {
                    report = Some(Box::pin(all(PLAYER)));
                    false
                }
                Wake::Changed(changed, _) => {
                    known.extend(changed);
                    if report.is_some() {
                        report = Some(Box::pin(all(PLAYER)));
                    }
                    report.is_none()
                }
                Wake::Seeked(place) => {
                    position = None;
                    self.tell(News::Position(whole(place)));
                    false
                }
                Wake::Identity(properties) => {
                    let identity = identity_of(&properties);
                    let names = [Some(&*identity.name), identity.desktop_entry.as_deref()];
                    if !has_kopuz && cider.is_none() && cider::is_named(names.into_iter().flatten()) {
                        let client = cider.insert(self.find_cider()).clone();
                        link = Some(Box::pin(self.ask_cider(client, title.clone())));
                    }
                    self.tell(News::Identity(identity));
                    false
                }
                Wake::Report(properties) => {
                    known.extend(properties);
                    true
                }
                Wake::Position(place) => {
                    if let Some(place) = place {
                        self.tell(News::Position(place));
                    }
                    false
                }
                Wake::Unlinked => {
                    is_linked.set(false);
                    // One that is paused is looked for when it says something, so that nothing wakes up for it.
                    let again = kopuz::Wait(kopuz::RETRY);
                    link = (has_kopuz && playing).then(|| Box::pin(self.link(title.clone(), again, &is_linked)) as _);
                    false
                }
            };
            if is_new {
                let now = report_of(&known);
                playing = now.playing;
                title.clone_from(&now.title);
                self.tell(News::Report(now));
                // Players do not say where they are, so each change is a reason to ask.
                position = Some(Box::pin(place()));
                if let Some(client) = cider.clone() {
                    link = Some(Box::pin(self.ask_cider(client, title.clone())));
                } else if has_kopuz && !is_linked.get() {
                    link = Some(Box::pin(self.link(title.clone(), kopuz::Wait(Duration::ZERO), &is_linked)));
                }
            }
        }
    }

    async fn link(&self, title: String, wait: kopuz::Wait, is_linked: &Cell<bool>) {
        let Some(runtime) = &self.channels.runtime else { return pending().await };
        let tell = |news| {
            is_linked.set(true);
            self.tell(News::Kopuz(news));
        };
        kopuz::follow(runtime, &title, wait, tell).await;
    }

    fn find_cider(&self) -> cider::Client {
        let client = cider::Client::new(self.channels.cider, self.bus);
        self.tell(News::Cider(cider::News::Found(client.clone())));
        client
    }

    async fn ask_cider(&self, client: cider::Client, title: String) {
        cider::follow(&client, &title, |news| self.tell(News::Cider(news))).await;
    }
}

/// The answer to something that was asked, and nothing while nothing is.
async fn answer<T>(asked: &mut Option<Later<'_, T>>) -> T {
    let Some(waits) = asked else { return pending().await };
    let answer = waits.await;
    *asked = None;
    answer
}

pub(super) async fn call<B>(bus: &Connection, player: &str, interface: &str, method: &str, body: &B) -> zbus::Result<()>
where
    B: serde::Serialize + DynamicType,
{
    bus.call_method(Some(player), PATH, Some(interface), method, body).await.map(drop)
}

/// Where a player is in its track, which none announces.
pub(super) async fn position(bus: &Connection, player: &str) -> Option<Duration> {
    let interface = Some("org.freedesktop.DBus.Properties");
    let answer = bus.call_method(Some(player), PATH, interface, "Get", &(PLAYER, "Position")).await.ok()?;
    microseconds(&answer.body().deserialize::<Value<'_>>().ok()?)
}

pub(super) async fn set(bus: &Connection, player: &str, property: &str, value: Value<'_>) -> zbus::Result<()> {
    call(bus, player, "org.freedesktop.DBus.Properties", "Set", &(PLAYER, property, value)).await
}

/// How MPRIS writes it.
pub(super) fn word(repeat: Repeat) -> &'static str {
    match repeat {
        Repeat::Off => "None",
        Repeat::Playlist => "Playlist",
        Repeat::Track => "Track",
    }
}

fn identity_of(properties: &Props) -> Identity {
    let text = |name| properties.get(name).and_then(|value| text(value)).unwrap_or_default();
    Identity {
        name: label(text("Identity")),
        desktop_entry: Some(text("DesktopEntry")).filter(|entry| !entry.is_empty()).map(Into::into),
        can_raise: is_set(properties, "CanRaise").unwrap_or_default(),
    }
}

fn report_of(properties: &Props) -> Report {
    let mut report = Report {
        playing: properties.get("PlaybackStatus").and_then(|value| text(value)) == Some("Playing"),
        shuffle: is_set(properties, "Shuffle"),
        repeat: properties.get("LoopStatus").and_then(|value| text(value)).map(|status| match status {
            "Playlist" => Repeat::Playlist,
            "Track" => Repeat::Track,
            _ => Repeat::Off,
        }),
        can_control: is_set(properties, "CanControl").unwrap_or_default(),
        can_play: is_set(properties, "CanPlay").unwrap_or_default(),
        can_pause: is_set(properties, "CanPause").unwrap_or_default(),
        can_go_next: is_set(properties, "CanGoNext").unwrap_or_default(),
        can_go_previous: is_set(properties, "CanGoPrevious").unwrap_or_default(),
        can_seek: is_set(properties, "CanSeek").unwrap_or_default(),
        ..Report::default()
    };
    let Some(Value::Dict(track)) = properties.get("Metadata").map(|value| bare(value)) else { return report };
    for (name, value) in track.iter() {
        let words = || text(value).unwrap_or_default();
        match text(name) {
            Some("xesam:title") => report.title = label(words()),
            Some("xesam:album") => report.album = label(words()),
            // Some give one as it is instead of a list.
            Some("xesam:artist") => {
                report.artist = match bare(value) {
                    Value::Array(artists) => label(&artists.iter().filter_map(text).collect::<Vec<_>>().join(", ")),
                    _ => label(words()),
                }
            }
            Some("mpris:artUrl") => report.art_url = words().to_owned(),
            Some("mpris:length") => report.length = microseconds(value).filter(|length| !length.is_zero()),
            Some("mpris:trackid") => report.track = OwnedObjectPath::try_from(words()).ok(),
            _ => {}
        }
    }
    report
}

/// What is in it, however often it was wrapped.
fn bare<'a, 'b>(mut value: &'a Value<'b>) -> &'a Value<'b> {
    while let Value::Value(inner) = value {
        value = inner;
    }
    value
}

fn text<'a>(value: &'a Value<'_>) -> Option<&'a str> {
    match bare(value) {
        Value::Str(text) => Some(text),
        Value::ObjectPath(path) => Some(path),
        _ => None,
    }
}

fn is_set(properties: &Props, name: &str) -> Option<bool> {
    match bare(properties.get(name)?) {
        Value::Bool(is_set) => Some(*is_set),
        _ => None,
    }
}

/// A time in the type that the player took for it, which is not always the right one.
fn microseconds(value: &Value<'_>) -> Option<Duration> {
    match bare(value) {
        Value::I64(time) => Some(whole(*time)),
        Value::U64(time) => Some(Duration::from_micros(*time)),
        Value::I32(time) => Some(whole((*time).into())),
        Value::U32(time) => Some(Duration::from_micros((*time).into())),
        Value::F64(time) => Some(Duration::from_micros(*time as u64)),
        _ => None,
    }
}

/// Some are before the start.
fn whole(microseconds: i64) -> Duration {
    Duration::from_micros(microseconds.max(0).unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(all: &[(&str, Value<'_>)]) -> Props {
        all.iter().map(|(name, value)| ((*name).to_owned(), value.try_to_owned().unwrap())).collect()
    }

    fn track(all: &[(&str, Value<'static>)]) -> Report {
        let track: HashMap<&str, Value<'_>> = all.iter().cloned().collect();
        report_of(&props(&[("Metadata", track.into())]))
    }

    #[test]
    fn a_track_is_read_in_every_type_that_players_take() {
        let artists = |value| track(&[("xesam:artist", value)]).artist;
        assert_eq!(artists(vec!["Marisol Vega", "Coastal Radio"].into()), "Marisol Vega, Coastal Radio");
        assert_eq!(artists("Marisol Vega".into()), "Marisol Vega");
        assert_eq!(artists(7_u32.into()), "");
        let length = |value| track(&[("mpris:length", value)]).length.map(|length| length.as_secs());
        let all = [227_000_000_i64.into(), 227_000_000_u64.into(), 227_000_000_i32.into(), 227e6.into()];
        assert_eq!(all.map(length), [Some(227); 4]);
        assert_eq!([0_i64.into(), (-1_i64).into(), "3:47".into()].map(length), [None; 3]);
        let path = OwnedObjectPath::try_from("/track/1").unwrap();
        assert_eq!(track(&[("mpris:trackid", "/track/1".into())]).track, Some(path));
        assert_eq!(track(&[("mpris:trackid", "track 1".into())]).track, None);
        assert_eq!(track(&[("xesam:title", "é".repeat(600).into())]).title.chars().count(), 512);
    }

    #[test]
    fn what_a_player_says_is_the_last_of_each_and_it_comes_and_goes_once() {
        use crate::bus::tests::{owned, signal};
        let mut says = Says { owner: ":1.1".into(), ..Says::default() };
        let changed = [PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged"];
        for n in 0..1000_i64 {
            let own = format!("Own{n}");
            let values = HashMap::from([("Shuffle", Value::from(n == 999)), (&*own, n.into())]);
            says.put(&signal(":1.1", changed, &(PLAYER, values, Vec::<&str>::new())));
            says.put(&signal(":1.1", [PATH, PLAYER, "Seeked"], &n));
            says.put(&signal(":1.9", [PATH, PLAYER, "Seeked"], &7_i64));
        }
        let Some(Wake::Changed(values, false)) = says.take() else { panic!("nothing has changed") };
        assert_eq!((values.len(), is_set(&values, "Shuffle")), (1, Some(true)));
        assert!(matches!(says.take(), Some(Wake::Seeked(999))));
        assert!(says.take().is_none());

        let mut names = Names::default();
        let (name, other) = (format!("{PREFIX}one"), format!("{PREFIX}other"));
        for by in [":1.1", "", ":1.2"] {
            names.put(&owned(&name, by));
            names.put(&owned(&other, ""));
        }
        assert!(matches!(names.take(), Some(Named::One(of, true)) if of == name));
        assert!(matches!(names.take(), Some(Named::One(of, false)) if of == other));
        assert!(names.take().is_none());
        for n in 0..=MAX_NAMES {
            names.put(&owned(&format!("{PREFIX}{n}"), ":1.1"));
        }
        assert!(matches!(names.take(), Some(Named::All)));
        assert!(matches!(names.take(), Some(Named::One(_, true))));
    }

    /// The letters of an emoji are held together by one that can not be seen, which stays.
    #[test]
    fn what_a_web_page_writes_stays_in_its_line_and_turns_nothing_round() {
        let all = "Night\n\tFerry\u{202e} \u{2067}live\u{200b}\u{1b}[1m \u{1f468}\u{200d}\u{1f373}\0";
        let clean = "Night Ferry live[1m \u{1f468}\u{200d}\u{1f373}";
        let artists = Value::from(vec![all, "Marisol Vega"]);
        let track = track(&[("xesam:title", all.into()), ("xesam:album", all.into()), ("xesam:artist", artists)]);
        assert_eq!([&*track.title, &*track.album], [clean; 2]);
        assert_eq!(track.artist, format!("{clean}, Marisol Vega"));
        assert_eq!(identity_of(&props(&[("Identity", all.into())])).name, clean);
    }

    #[test]
    fn what_a_player_leaves_out_it_can_not_do() {
        assert_eq!(report_of(&Props::new()), Report::default());
        let modes = props(&[("Shuffle", true.into()), ("LoopStatus", "Track".into()), ("CanPause", true.into())]);
        let report = report_of(&modes);
        assert_eq!((report.shuffle, report.repeat), (Some(true), Some(Repeat::Track)));
        assert_eq!((report.can_pause, report.can_play), (true, false));
    }
}
