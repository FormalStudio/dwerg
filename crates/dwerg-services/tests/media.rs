//! The players on a bus of the test's own, and a Kopuz that speaks as much HTTP/2 as it takes.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    pin::pin,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use async_io::{Timer, block_on};
use dwerg_services::media::{self, Players, Press, Repeat};
use fs_kopuz::pb::Writer;
use futures_lite::future;
use zbus::{
    Connection,
    connection::Builder,
    interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath, Value},
};

struct Bus {
    daemon: Child,
    address: String,
    folder: tempfile::TempDir,
}

impl Bus {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let address = format!("unix:path={}", folder.path().join("bus").display());
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address", "--address", &address]);
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut daemon = command.stdout(Stdio::piped()).spawn().unwrap();
        // It listens once it has said where.
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self { daemon, address, folder }
    }

    async fn connect(&self) -> Connection {
        Builder::address(&*self.address).unwrap().build().await.unwrap()
    }

    /// A player that is there under this name for as long as the connection is.
    async fn play(&self, name: &str, track: Track) -> (Connection, Receiver<String>) {
        let (told, hears) = channel();
        let name = format!("org.mpris.MediaPlayer2.{name}");
        let builder = Builder::address(&*self.address).unwrap().name(name).unwrap();
        let builder = builder.serve_at("/org/mpris/MediaPlayer2", App).unwrap();
        let builder = builder.serve_at("/org/mpris/MediaPlayer2", Player { track, told }).unwrap();
        (builder.build().await.unwrap(), hears)
    }

    /// Follows the players until `test` is done with them.
    fn follow<T>(&self, test: impl AsyncFnOnce(&Connection, &RefCell<Players>) -> T) -> T {
        block_on(async {
            let bus = self.connect().await;
            let players = RefCell::new(Players::default());
            let hear = |event| players.borrow_mut().hear(event, Instant::now());
            let follow = async {
                media::follow(&bus, Some(self.folder.path()), hear).await.unwrap();
                panic!("the bus is gone");
            };
            let late = async {
                Timer::after(Duration::from_secs(60)).await;
                panic!("it did not come to that: {:?}", players.borrow());
            };
            future::or(test(&bus, &players), future::or(follow, late)).await
        })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().unwrap();
        self.daemon.wait().unwrap();
    }
}

struct App;

#[interface(name = "org.mpris.MediaPlayer2")]
impl App {
    #[zbus(property)]
    fn identity(&self) -> &str {
        "Mock"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "org.example.Mock"
    }
}

#[derive(Clone)]
struct Track {
    title: &'static str,
    status: &'static str,
    at: i64,
}

const PAUSED: Track = Track { title: "Lanterns on the Water", status: "Paused", at: 83_000_000 };
const PLAYING: Track = Track { status: "Playing", ..PAUSED };

struct Player {
    track: Track,
    told: Sender<String>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    async fn play_pause(&mut self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.track.status = if self.track.status == "Playing" { "Paused" } else { "Playing" };
        self.playback_status_changed(&emitter).await.unwrap();
    }

    fn next(&self) {
        self.told.send("next".into()).unwrap();
    }

    async fn set_position(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>, track: OwnedObjectPath, to: i64) {
        self.told.send(format!("{track} {to}")).unwrap();
        // It only goes to whole seconds.
        Self::seeked(&emitter, to / 1_000_000 * 1_000_000).await.unwrap();
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        self.track.status
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<&str, Value<'_>> {
        HashMap::from([
            ("mpris:trackid", ObjectPath::from_static_str_unchecked("/track/1").into()),
            ("mpris:length", 227_000_000_i64.into()),
            ("xesam:title", self.track.title.into()),
            ("xesam:artist", vec!["Marisol Vega"].into()),
        ])
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.track.at
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn set_shuffle(&mut self, on: bool) {
        self.told.send(format!("shuffle {on}")).unwrap();
    }
}

async fn until(players: &RefCell<Players>, is_so: impl Fn(&Players) -> bool) {
    while !is_so(&players.borrow()) {
        Timer::after(Duration::from_millis(5)).await;
    }
}

fn title(players: &Players) -> Option<&str> {
    players.current().map(media::Player::title)
}

async fn press(bus: &Connection, players: &RefCell<Players>, press: Press) {
    let command = players.borrow_mut().press(press, Instant::now()).unwrap();
    for event in media::carry_out(bus, command).await {
        players.borrow_mut().hear(event, Instant::now());
    }
}

#[test]
fn a_player_is_read_changes_and_goes() {
    let bus = Bus::start();
    bus.follow(async |_, players| {
        let (connection, _) = bus.play("mock", PAUSED).await;
        until(players, |players| players.current().is_some_and(|player| player.name() == "Mock")).await;
        let is_at = |seconds| {
            move |players: &Players| {
                players.current().is_some_and(|player| player.position(Instant::now()).as_secs() == seconds)
            }
        };
        until(players, is_at(83)).await;
        {
            let players = players.borrow();
            let player = players.current().unwrap();
            assert_eq!((player.title(), player.artist()), ("Lanterns on the Water", "Marisol Vega"));
            assert_eq!(player.length(), Some(Duration::from_secs(227)));
            assert_eq!(player.desktop_entry(), Some("org.example.Mock"));
            assert_eq!(player.process(), Some(std::process::id()));
            assert!(!player.is_playing() && player.can_seek() && player.can_go_next() && !player.can_go_previous());
        }
        let mock = connection.object_server().interface::<_, Player>("/org/mpris/MediaPlayer2").await.unwrap();
        mock.get_mut().await.track = Track { title: "Moving Tide", at: 5_000_000, ..PLAYING };
        mock.get().await.metadata_changed(mock.signal_emitter()).await.unwrap();
        // It was asked again where it is, and the rest is as it was.
        until(players, is_at(5)).await;
        assert_eq!(title(&players.borrow()), Some("Moving Tide"));
        assert_eq!(players.borrow().current().unwrap().artist(), "Marisol Vega");
        drop(mock);
        connection.close().await.unwrap();
        until(players, |players| players.current().is_none()).await;
    });
}

#[test]
fn a_player_does_what_it_is_told() {
    let bus = Bus::start();
    block_on(async {
        // This one is there before anybody looks.
        let (_connection, hears) = bus.play("mock", PAUSED).await;
        bus.follow(async |own, players| {
            until(players, |players| title(players).is_some()).await;
            press(own, players, Press::PlayPause).await;
            until(players, |players| players.current().unwrap().is_playing()).await;
            press(own, players, Press::Next).await;
            press(own, players, Press::Shuffle).await;
            press(own, players, Press::Seek(Duration::from_millis(60_900))).await;
            assert_eq!(
                ["next", "shuffle true", "/track/1 60900000"].map(|_| hears.recv().unwrap()),
                ["next", "shuffle true", "/track/1 60900000"]
            );
            // What it says of its place counts more than what was asked for.
            let at = |players: &Players| players.current().unwrap().position(Instant::now());
            until(players, |players| at(players) < Duration::from_millis(60_900)).await;
            assert!(at(&players.borrow()) >= Duration::from_secs(60));
        });
    });
}

#[test]
fn one_that_hangs_holds_up_no_other() {
    let bus = Bus::start();
    block_on(async {
        // It has the name, and nobody there who answers.
        let name = "org.mpris.MediaPlayer2.hangs";
        let _hangs = Builder::address(&*bus.address).unwrap().name(name).unwrap().build().await.unwrap();
        bus.follow(async |own, players| {
            let ask = own.call_method(Some(name), "/org/mpris/MediaPlayer2", None::<&str>, "Raise", &());
            let begin = Instant::now();
            let mut ask = pin!(ask);
            assert!(future::poll_once(&mut ask).await.is_none());
            let (_connection, _) = bus.play("mock", PLAYING).await;
            until(players, |players| title(players).is_some()).await;
            assert!(future::poll_once(&mut ask).await.is_none(), "it answers");
            assert!(begin.elapsed() < Duration::from_secs(20));
        });
    });
}

/// A Kopuz at a socket: what it is on, and what it was asked.
#[derive(Clone)]
struct Kopuz(Arc<Mutex<Kopuzd>>);

struct Kopuzd {
    title: &'static str,
    favorites: BTreeSet<String>,
    shuffle: bool,
    repeat: i32,
    refuses: bool,
    asked: Vec<String>,
    listeners: Vec<UnixStream>,
}

impl Kopuz {
    fn start(socket: &Path, title: &'static str) -> Self {
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(socket).unwrap();
        let kopuz = Self(Arc::new(Mutex::new(Kopuzd {
            title,
            favorites: BTreeSet::new(),
            shuffle: false,
            repeat: 1,
            refuses: false,
            asked: Vec::new(),
            listeners: Vec::new(),
        })));
        let served = kopuz.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let kopuz = served.clone();
                thread::spawn(move || kopuz.answer(stream.unwrap()));
            }
        });
        kopuz
    }

    fn change(&self, change: impl FnOnce(&mut Kopuzd)) {
        change(&mut self.0.lock().unwrap());
    }

    fn asked(&self, method: &str) -> usize {
        self.0.lock().unwrap().asked.iter().filter(|asked| *asked == method).count()
    }

    /// Tells an event to whoever has subscribed.
    fn tell(&self, field: u32, event: &[u8]) {
        let event = written(|envelope| envelope.bytes(2, &written(|all| all.bytes(field, event))));
        self.0.lock().unwrap().listeners.iter_mut().for_each(|stream| frame(stream, 0, 0, &grpc(&event)));
    }

    /// Ends every connection that is open.
    fn hang_up(&self) {
        for stream in self.0.lock().unwrap().listeners.drain(..) {
            stream.shutdown(std::net::Shutdown::Both).unwrap();
        }
    }

    fn answer(&self, mut stream: UnixStream) {
        let mut preface = [0; 24];
        stream.read_exact(&mut preface).unwrap();
        let (mut method, mut request) = (String::new(), Vec::new());
        loop {
            let mut head = [0; 9];
            stream.read_exact(&mut head).unwrap();
            let mut body = vec![0; u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize];
            stream.read_exact(&mut body).unwrap();
            if head[3] == 1 {
                let text = String::from_utf8_lossy(&body).into_owned();
                method = text.split("/kopuz.v1.Kopuz/").nth(1).unwrap().split('\0').next().unwrap().into();
            } else if head[3] == 0 {
                request.extend(body);
                if head[4] & 1 == 1 {
                    break;
                }
            }
        }
        let mut kopuz = self.0.lock().unwrap();
        kopuz.asked.push(method.clone());
        frame(&mut stream, 4, 0, &[]);
        if method == "Subscribe" {
            let resync = written(|envelope| envelope.bytes(2, &written(|event| event.bytes(12, &[]))));
            frame(&mut stream, 0, 0, &grpc(&resync));
            kopuz.listeners.push(stream.try_clone().unwrap());
        } else if let Some(answer) = kopuz.carry_out(&method, &request[5..]) {
            frame(&mut stream, 0, 0, &grpc(&answer));
            frame(&mut stream, 1, 5, &[]);
        } else {
            frame(&mut stream, 1, 5, &[]);
        }
        drop(kopuz);
        // Whoever closes with something unread takes away what was not read at the other end.
        let _ = stream.read_to_end(&mut Vec::new());
    }
}

impl Kopuzd {
    fn state(&self) -> Vec<u8> {
        written(|state| {
            state.bytes(
                7,
                &written(|queue| {
                    queue.bool(4, self.shuffle);
                    queue.enumeration(5, self.repeat);
                }),
            );
            state.bytes(
                14,
                &written(|track| {
                    track.string(1, &format!("key of {}", self.title));
                    track.string(3, self.title);
                    track.string(6, "applemusic:1440833449");
                    track.enumeration(12, 1);
                }),
            );
        })
    }

    fn carry_out(&mut self, method: &str, request: &[u8]) -> Option<Vec<u8>> {
        let mut fields = fs_kopuz::pb::Reader::new(request);
        match method {
            "GetPlayerState" => return Some(self.state()),
            "GetFavorites" => {
                return Some(written(|all| self.favorites.iter().for_each(|key| all.string(1, key))));
            }
            _ if self.refuses => return None,
            "SetFavorite" => {
                let (mut key, mut liked) = (String::new(), false);
                while let Some((field, value)) = fields.field().unwrap() {
                    if field == 1 { key = value.string().unwrap() } else { liked = value.bool().unwrap() }
                }
                if liked {
                    self.favorites.insert(key)
                } else {
                    self.favorites.remove(&key)
                };
            }
            "SetMode" => {
                while let Some((field, value)) = fields.field().unwrap() {
                    if field == 1 { self.shuffle = value.bool().unwrap() } else { self.repeat = value.int32().unwrap() }
                }
            }
            _ => panic!("{method}"),
        }
        Some(Vec::new())
    }
}

fn written(write: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut writer = Writer::default();
    write(&mut writer);
    writer.into_bytes()
}

fn grpc(message: &[u8]) -> Vec<u8> {
    let length = u32::try_from(message.len()).unwrap().to_be_bytes();
    [&[0], &length[..], message].concat()
}

fn frame(stream: &mut UnixStream, kind: u8, flags: u8, payload: &[u8]) {
    let length = u32::try_from(payload.len()).unwrap().to_be_bytes();
    let on = u8::from(kind != 4);
    stream.write_all(&[&length[1..], &[kind, flags, 0, 0, 0, on], payload].concat()).unwrap();
}

const SOCKET: &str = "kopuz/kopuzd.sock";
const NIGHTLY: &str = "app/moe.kopuz.kopuz.nightly/kopuzd-nightly.sock";

fn liked(players: &Players) -> Option<bool> {
    players.current()?.liked()
}

#[test]
fn kopuz_says_and_does_more_than_mpris() {
    let bus = Bus::start();
    // Another one runs beside it, and one that has crashed has left its socket behind.
    let other = Kopuz::start(&bus.folder.path().join(SOCKET), "Something Else");
    let dead = bus.folder.path().join("kopuz-nightly");
    std::fs::create_dir(&dead).unwrap();
    drop(UnixListener::bind(dead.join("kopuzd.sock")).unwrap());
    let kopuz = Kopuz::start(&bus.folder.path().join(NIGHTLY), PLAYING.title);
    let key = format!("key of {}", PLAYING.title);
    kopuz.change(|kopuz| kopuz.favorites.extend([key.clone()]));
    bus.follow(async |own, players| {
        let (connection, _) = bus.play("kopuz_nightly", PLAYING).await;
        until(players, |players| liked(players) == Some(true)).await;
        assert_eq!(other.asked("Subscribe"), 0);
        {
            let players = players.borrow();
            let player = players.current().unwrap();
            assert_eq!((player.shuffle(), player.repeat()), (Some(false), Some(Repeat::Off)));
            assert_eq!(player.apple_album().unwrap().id, "1440833449");
        }
        press(own, players, Press::Like).await;
        press(own, players, Press::Shuffle).await;
        press(own, players, Press::Repeat).await;
        kopuz.change(|kopuz| {
            assert!(kopuz.favorites.is_empty());
            assert_eq!((kopuz.shuffle, kopuz.repeat), (true, 2));
        });
        press(own, players, Press::Shuffle).await;
        kopuz.change(|kopuz| assert!(!kopuz.shuffle));

        // It shows at once, and goes back when Kopuz does not do it.
        kopuz.change(|kopuz| kopuz.refuses = true);
        let command = players.borrow_mut().press(Press::Like, Instant::now()).unwrap();
        assert_eq!(liked(&players.borrow()), Some(true));
        for event in media::carry_out(own, command).await {
            players.borrow_mut().hear(event, Instant::now());
        }
        assert_eq!(liked(&players.borrow()), Some(false));

        // Another window of Kopuz likes it.
        kopuz.change(|kopuz| kopuz.favorites.extend([key.clone()]));
        kopuz.tell(6, &written(|change| change.enumeration(1, 4)));
        until(players, |players| liked(players) == Some(true)).await;

        // Kopuz is on the next track before its player says so. A favourite of that one is none of this one.
        kopuz.change(|kopuz| {
            kopuz.title = "Moving Tide";
            kopuz.favorites.insert("key of Moving Tide".into());
        });
        kopuz.tell(6, &written(|change| change.enumeration(1, 4)));
        let state = kopuz.0.lock().unwrap().state();
        kopuz.tell(1, &state);
        until(players, |players| liked(players) == Some(false)).await;
        assert!(players.borrow_mut().press(Press::Like, Instant::now()).is_none());
        assert_eq!(players.borrow().current().unwrap().apple_album(), None);

        // Without Kopuz' own channel there is still MPRIS, which knows no favourites.
        drop(connection);
        let (_connection, _) = bus.play("mock", PLAYING).await;
        until(players, |players| {
            players.current().is_some_and(|player| player.bus_name().ends_with(".mock") && player.shuffle().is_some())
        })
        .await;
        assert_eq!(liked(&players.borrow()), None);
    });
}

/// Counts how often what it stands for is woken.
struct Counts(AtomicUsize, Waker);

impl Wake for Counts {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
        self.1.wake_by_ref();
    }
}

#[test]
fn nothing_wakes_while_nothing_plays() {
    let bus = Bus::start();
    let kopuz = Kopuz::start(&bus.folder.path().join(SOCKET), PLAYING.title);
    block_on(async {
        let (connection, _) = bus.play("kopuz", PLAYING).await;
        let own = bus.connect().await;
        let players = RefCell::new(Players::default());
        let mut follow = pin!(media::follow(&own, Some(bus.folder.path()), |event| {
            players.borrow_mut().hear(event, Instant::now());
        }));
        let counts = RefCell::new(None::<Arc<Counts>>);
        let follow = std::future::poll_fn(|context| {
            let mut counts = counts.borrow_mut();
            let counts = counts.get_or_insert_with(|| Arc::new(Counts(AtomicUsize::new(0), context.waker().clone())));
            let ended = follow.as_mut().poll(&mut Context::from_waker(&Waker::from(counts.clone())));
            assert!(ended.is_pending());
            Poll::<()>::Pending
        });
        let woken = || counts.borrow().as_ref().unwrap().0.load(Ordering::Relaxed);
        let test = async {
            until(&players, |players| liked(players).is_some()).await;
            // While it plays a link that is lost is looked for again.
            kopuz.hang_up();
            until(&players, |players| liked(players).is_none()).await;
            until(&players, |players| liked(players).is_some()).await;
            assert_eq!(kopuz.asked("Subscribe"), 2);

            let mock = connection.object_server().interface::<_, Player>("/org/mpris/MediaPlayer2").await.unwrap();
            mock.get_mut().await.track = PAUSED;
            mock.get().await.playback_status_changed(mock.signal_emitter()).await.unwrap();
            until(&players, |players| !players.current().unwrap().is_playing()).await;
            kopuz.hang_up();
            until(&players, |players| liked(players).is_none()).await;
            Timer::after(Duration::from_millis(500)).await;
            let before = woken();
            // Others come and go on the bus.
            for _ in 0..3 {
                let other = Builder::address(&*bus.address).unwrap().name("org.example.Other").unwrap();
                other.build().await.unwrap().close().await.unwrap();
            }
            Timer::after(Duration::from_secs(4)).await;
            assert_eq!(woken(), before);
            assert_eq!(kopuz.asked("Subscribe"), 2);

            mock.get_mut().await.track = PLAYING;
            mock.get().await.playback_status_changed(mock.signal_emitter()).await.unwrap();
            until(&players, |players| liked(players).is_some()).await;
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it did not come to that: {:?}", players.borrow());
        };
        future::or(test, future::or(follow, late)).await;
    });
}
