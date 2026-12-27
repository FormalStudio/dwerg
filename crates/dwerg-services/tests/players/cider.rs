//! A Cider at a port, and a keyring on the bus that has its key.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use serde_json::{Value as Json, json};
use zbus::{
    Connection,
    connection::Builder,
    interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

/// Where it asks the user for a key.
pub const ASK: &str = "/api/v2/auth/request";

/// What it is on, and what it was asked.
#[derive(Clone)]
pub struct Cider(pub Arc<Mutex<Ciderd>>, pub u16);

pub struct Ciderd {
    pub title: &'static str,
    pub liked: bool,
    pub shuffle: u8,
    pub repeat: u8,
    /// What it takes, or everything.
    pub key: Option<&'static str>,
    /// Whether it can ask the user for a key.
    pub asks: bool,
    /// Whether the user has not answered yet.
    pub thinks: bool,
    pub asked: Vec<String>,
}

impl Cider {
    pub fn start(title: &'static str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Vec::new();
        let cider = Ciderd { title, liked: false, shuffle: 0, repeat: 0, key: None, asks: true, thinks: false, asked };
        let cider = Self(Arc::new(Mutex::new(cider)), port);
        let served = cider.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let cider = served.clone();
                thread::spawn(move || cider.answer(stream.unwrap()));
            }
        });
        cider
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut Ciderd) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    pub fn asked(&self, path: &str) -> usize {
        self.change(|cider| cider.asked.iter().filter(|asked| *asked == path).count())
    }

    fn answer(&self, stream: TcpStream) {
        let mut reader = BufReader::new(stream);
        let (mut first, mut length, mut key) = (String::new(), 0, None);
        reader.read_line(&mut first).unwrap();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let Some((name, value)) = line.trim().split_once(": ") else { break };
            match &*name.to_ascii_lowercase() {
                "content-length" => length = value.parse().unwrap(),
                "apptoken" => key = Some(value.to_owned()),
                _ => {}
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let path = first.split(' ').nth(1).unwrap();
        while path == ASK && self.change(|cider| cider.thinks) {
            thread::sleep(Duration::from_millis(10));
        }
        let (status, answer) = self.change(|cider| {
            cider.asked.push(path.to_owned());
            cider.carry_out(path, key.as_deref(), &serde_json::from_slice(&body).unwrap_or_default())
        });
        let answer = answer.to_string();
        let head = format!("HTTP/1.1 {status} So\r\nconnection: close\r\ncontent-length: {}\r\n\r\n", answer.len());
        // Whoever asked may have gone.
        let _ = reader.get_mut().write_all((head + &answer).as_bytes());
    }
}

impl Ciderd {
    fn carry_out(&mut self, path: &str, key: Option<&str>, body: &Json) -> (u16, Json) {
        if path == ASK {
            return match self.key.filter(|_| self.asks) {
                Some(key) => (200, json!({ "token": key })),
                None => (404, json!({})),
            };
        }
        if self.key.is_some() && self.key != key {
            return (403, json!({ "error": "UNAUTHORIZED_APP_TOKEN" }));
        }
        match path.strip_prefix("/api/v1/playback").unwrap() {
            "/now-playing" => {
                let address = "https://music.apple.com/es/album/harbour-lights/1440833449?i=1440833458";
                let info = json!({
                    "name": self.title, "url": address, "inFavorites": self.liked,
                    "shuffleMode": self.shuffle, "repeatMode": self.repeat,
                });
                return (200, json!({ "status": "ok", "info": info }));
            }
            "/set-rating" => self.liked = body["rating"] == 1,
            "/toggle-shuffle" => self.shuffle = 1 - self.shuffle,
            "/toggle-repeat" => self.repeat = (self.repeat + 1) % 3,
            path => panic!("{path}"),
        }
        (200, json!({ "status": "ok" }))
    }
}

type Attributes = HashMap<String, String>;

/// What the keyring of the user has.
#[derive(Default)]
pub struct Safe {
    pub is_locked: bool,
    /// Whether the user does not give its password.
    pub is_refused: bool,
    /// Whether it asks before it takes a secret.
    pub asks_to_keep: bool,
    pub kept: Option<(Attributes, String)>,
    /// How often it has asked for its password.
    pub asked: usize,
}

pub type Kept = Arc<Mutex<Safe>>;

const SERVICE: &str = "/org/freedesktop/secrets";
const KEYRING: &str = "/org/freedesktop/secrets/aliases/default";
const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
const SESSION: &str = "/org/freedesktop/secrets/session/1";
const PROMPT: &str = "/org/freedesktop/secrets/prompt/1";
const NONE: &str = "/";

fn path(path: &'static str) -> OwnedObjectPath {
    ObjectPath::from_static_str_unchecked(path).into()
}

/// A keyring on a bus.
pub async fn keyring(bus: &str, safe: &Kept) -> Connection {
    let builder = Builder::address(bus).unwrap().name("org.freedesktop.secrets").unwrap();
    let builder = builder.serve_at(SERVICE, Service(safe.clone())).unwrap();
    let builder = builder.serve_at(KEYRING, Collection(safe.clone())).unwrap();
    let builder = builder.serve_at(ITEM, Item(safe.clone())).unwrap();
    let builder = builder.serve_at(PROMPT, Prompt(safe.clone())).unwrap();
    builder.serve_at(SESSION, Session).unwrap().build().await.unwrap()
}

struct Service(Kept);

#[interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    fn open_session(&self, algorithm: &str, _input: Value<'_>) -> (OwnedValue, OwnedObjectPath) {
        assert_eq!(algorithm, "plain");
        (Value::from("").try_to_owned().unwrap(), path(SESSION))
    }

    fn search_items(&self, attributes: Attributes) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        let safe = self.0.lock().unwrap();
        let found: Vec<_> = safe.kept.iter().filter(|(kept, _)| *kept == attributes).map(|_| path(ITEM)).collect();
        if safe.is_locked { (Vec::new(), found) } else { (found, Vec::new()) }
    }

    fn unlock(&self, objects: Vec<OwnedObjectPath>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
        if self.0.lock().unwrap().is_locked { (Vec::new(), path(PROMPT)) } else { (objects, path(NONE)) }
    }
}

struct Prompt(Kept);

#[interface(name = "org.freedesktop.Secret.Prompt")]
impl Prompt {
    async fn prompt(&self, _window: &str, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let is_refused = {
            let mut safe = self.0.lock().unwrap();
            safe.asked += 1;
            safe.is_locked = safe.is_refused;
            safe.is_refused
        };
        Self::completed(&emitter, is_refused, Value::from("")).await.unwrap();
    }

    #[zbus(signal)]
    async fn completed(emitter: &SignalEmitter<'_>, dismissed: bool, result: Value<'_>) -> zbus::Result<()>;
}

type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

struct Collection(Kept);

#[interface(name = "org.freedesktop.Secret.Collection")]
impl Collection {
    fn create_item(
        &self,
        properties: HashMap<String, OwnedValue>,
        secret: Secret,
        replace: bool,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        let mut safe = self.0.lock().unwrap();
        assert!(!safe.is_locked && replace && secret.0 == path(SESSION));
        if safe.asks_to_keep {
            return (path(NONE), path(PROMPT));
        }
        let attributes = properties["org.freedesktop.Secret.Item.Attributes"].try_clone().unwrap();
        safe.kept = Some((attributes.try_into().unwrap(), String::from_utf8(secret.2).unwrap()));
        (path(ITEM), path(NONE))
    }
}

struct Item(Kept);

#[interface(name = "org.freedesktop.Secret.Item")]
impl Item {
    fn get_secret(&self, session: OwnedObjectPath) -> (Secret,) {
        let secret = self.0.lock().unwrap().kept.clone().unwrap().1;
        ((session, Vec::new(), secret.into_bytes(), "text/plain".into()),)
    }
}

struct Session;

#[interface(name = "org.freedesktop.Secret.Session")]
impl Session {
    fn close(&self) {}
}
