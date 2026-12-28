//! Players on a bus of a test's own, and a Kopuz that speaks as much HTTP/2 as it takes.
#![allow(dead_code, reason = "the tests of the players and those of the desktop each need a part of it")]

use std::{
    collections::{BTreeSet, HashMap},
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

pub mod cider;

use fs_kopuz::pb::Writer;
use zbus::{
    Connection,
    connection::Builder,
    interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath, Value},
};

pub const PATH: &str = "/org/mpris/MediaPlayer2";

/// A bus with nobody on it.
pub struct Bus {
    daemon: Child,
    pub address: String,
    pub folder: tempfile::TempDir,
}

impl Bus {
    pub fn start() -> Self {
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

    pub async fn connect(&self) -> Connection {
        Builder::address(&*self.address).unwrap().build().await.unwrap()
    }

    /// A player that is there under this name for as long as the connection is.
    pub async fn play(&self, name: &str, track: Track) -> (Connection, Receiver<String>) {
        let (told, hears) = channel();
        let name = format!("org.mpris.MediaPlayer2.{name}");
        let builder = Builder::address(&*self.address).unwrap().name(name).unwrap();
        let builder = builder.serve_at(PATH, App(track.identity, track.desktop_entry)).unwrap();
        let builder = builder.serve_at(PATH, Player { track, told }).unwrap();
        (builder.build().await.unwrap(), hears)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.daemon.kill().unwrap();
        self.daemon.wait().unwrap();
    }
}

struct App(&'static str, &'static str);

#[interface(name = "org.mpris.MediaPlayer2")]
impl App {
    #[zbus(property)]
    fn identity(&self) -> &str {
        self.0
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        self.1
    }
}

/// What a player plays, and what it says of itself.
#[derive(Clone, Copy)]
pub struct Track {
    pub identity: &'static str,
    pub desktop_entry: &'static str,
    pub title: &'static str,
    pub artist: &'static str,
    pub album: &'static str,
    /// Where its cover is.
    pub art: &'static str,
    /// In microseconds, as its place. A stream has none.
    pub length: i64,
    pub at: i64,
    pub status: &'static str,
}

pub const PAUSED: Track = Track {
    identity: "Mock",
    desktop_entry: "org.example.Mock",
    title: "Lanterns on the Water",
    artist: "Marisol Vega",
    album: "",
    art: "",
    length: 227_000_000,
    at: 83_000_000,
    status: "Paused",
};
pub const PLAYING: Track = Track { status: "Playing", ..PAUSED };

pub struct Player {
    pub track: Track,
    told: Sender<String>,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    async fn play_pause(&mut self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.told.send("play-pause".into()).unwrap();
        self.track.status = if self.track.status == "Playing" { "Paused" } else { "Playing" };
        self.playback_status_changed(&emitter).await.unwrap();
    }

    fn pause(&self) {
        self.told.send("pause".into()).unwrap();
    }

    fn stop(&self) {
        self.told.send("stop".into()).unwrap();
    }

    fn previous(&self) {
        self.told.send("previous".into()).unwrap();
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
        let mut track = HashMap::from([
            ("mpris:trackid", ObjectPath::from_static_str_unchecked("/track/1").into()),
            ("xesam:title", self.track.title.into()),
            ("xesam:artist", vec![self.track.artist].into()),
            ("xesam:album", self.track.album.into()),
            ("mpris:artUrl", self.track.art.into()),
        ]);
        if self.track.length > 0 {
            track.insert("mpris:length", self.track.length.into());
        }
        track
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
    fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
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

/// Has a player play something else.
pub async fn change(connection: &Connection, track: Track) {
    let mock = connection.object_server().interface::<_, Player>(PATH).await.unwrap();
    mock.get_mut().await.track = track;
    let mock = (mock.get().await, mock.signal_emitter());
    mock.0.metadata_changed(mock.1).await.unwrap();
    mock.0.playback_status_changed(mock.1).await.unwrap();
}

/// A Kopuz at a socket: what it is on, and what it was asked.
#[derive(Clone)]
pub struct Kopuz(pub Arc<Mutex<Kopuzd>>);

pub struct Kopuzd {
    pub title: &'static str,
    pub favorites: BTreeSet<String>,
    pub shuffle: bool,
    pub repeat: i32,
    pub refuses: bool,
    asked: Vec<String>,
    listeners: Vec<UnixStream>,
}

impl Kopuz {
    pub fn start(socket: &Path, title: &'static str) -> Self {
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

    pub fn change(&self, change: impl FnOnce(&mut Kopuzd)) {
        change(&mut self.0.lock().unwrap());
    }

    pub fn asked(&self, method: &str) -> usize {
        self.0.lock().unwrap().asked.iter().filter(|asked| *asked == method).count()
    }

    /// Tells an event to whoever has subscribed.
    pub fn tell(&self, field: u32, event: &[u8]) {
        let event = written(|envelope| envelope.bytes(2, &written(|all| all.bytes(field, event))));
        self.0.lock().unwrap().listeners.iter_mut().for_each(|stream| frame(stream, 0, 0, &grpc(&event)));
    }

    /// Ends every connection that is open.
    pub fn hang_up(&self) {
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
    pub fn state(&self) -> Vec<u8> {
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

pub fn written(write: impl FnOnce(&mut Writer)) -> Vec<u8> {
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
