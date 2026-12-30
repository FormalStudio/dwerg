//! What asks the user through the shell, each with a caller of the test's own on a bus of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod players;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use aes::Aes128;
use async_channel::{Receiver, Sender};
use async_io::{Timer, block_on};
use base64::{Engine, prelude::BASE64_STANDARD};
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use dwerg_services::{
    agents::{self, About, Answer, Asker, Event, Kind, Request, keyring, mount, secrets},
    machine::network::Security,
};
use futures_lite::future::{or, zip};
use hkdf::Hkdf;
use num_bigint::BigUint;
use players::Bus;
use sha2::Sha256;
use zbus::{
    Connection, interface,
    message::Header,
    object_server::ObjectServer,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

type Properties = HashMap<String, OwnedValue>;

async fn soon<T>(what: &str, comes: impl Future<Output = T>) -> T {
    let late = async {
        Timer::after(Duration::from_secs(20)).await;
        panic!("{what} does not come");
    };
    or(comes, late).await
}

/// The shell, which hears the questions.
struct Shell(Receiver<Event>);

impl Shell {
    async fn asked(&self) -> Request {
        match soon("a question", self.0.recv()).await.unwrap() {
            Event::Asked(request) => *request,
            event => panic!("{event:?}"),
        }
    }

    async fn withdrawn(&self) -> u64 {
        match soon("the end of a question", self.0.recv()).await.unwrap() {
            Event::Withdrawn(id) => id,
            event => panic!("{event:?}"),
        }
    }
}

fn answer(values: &[&str], checks: &[bool]) -> Answer {
    Answer {
        choice: 0,
        values: values.iter().map(|value| (*value).to_owned().into()).collect(),
        checks: checks.into(),
        ..Answer::default()
    }
}

/// Runs a test next to an agent, which may not end before it.
fn beside(agent: impl Future<Output = zbus::Result<()>>, test: impl Future<Output = ()>) {
    let agent = async {
        agent.await.unwrap();
        panic!("the agent has ended");
    };
    block_on(or(test, agent));
}

async fn has_owner(bus: &Connection, name: &str) {
    let names = zbus::fdo::DBusProxy::new(bus).await.unwrap();
    soon(name, async {
        while !names.name_has_owner(name.try_into().unwrap()).await.unwrap() {
            Timer::after(Duration::from_millis(10)).await;
        }
    })
    .await;
}

const PROMPTER: &str = "org.gnome.keyring.SystemPrompter";
const PRIME: &str = "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b22514a08798e3404dd\
                     ef9519b3cd3a431b302b0a6df25f14374fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed\
                     ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf0598da48361c55d39a69163fa8fd24cf5f\
                     83655d23dca3ad961c62f356208552bb9ed529077096966d670c354e4abc9804f1746c08ca237327ffffffffffffffff";

/// What a program that asks with gcr is told.
#[derive(Debug)]
enum Told {
    Ready { said: String, properties: Properties, exchange: String },
    Done,
}

struct Callback(Sender<Told>);

#[interface(name = "org.gnome.keyring.internal.Prompter.Callback")]
impl Callback {
    fn prompt_ready(&self, said: String, properties: Properties, exchange: String) {
        self.0.try_send(Told::Ready { said, properties, exchange }).unwrap();
    }

    fn prompt_done(&self) {
        self.0.try_send(Told::Done).unwrap();
    }
}

/// Such a program, with its end of the exchange.
struct Program {
    bus: Connection,
    told: Receiver<Told>,
    private: BigUint,
}

const OWN: &str = "/org/gnome/keyring/Prompt/p0";

impl Program {
    async fn start(on: &Bus, private: u64) -> Self {
        let (tells, told) = async_channel::unbounded();
        let bus = on.connect().await;
        bus.object_server().at(OWN, Callback(tells)).await.unwrap();
        Self { bus, told, private: BigUint::from(private).pow(9) }
    }

    async fn call<B: serde::Serialize + zbus::zvariant::DynamicType>(&self, method: &str, body: &B) {
        let (path, interface) = ("/org/gnome/keyring/Prompter", "org.gnome.keyring.internal.Prompter");
        self.bus.call_method(Some(PROMPTER), path, Some(interface), method, body).await.unwrap();
    }

    fn own() -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(OWN)
    }

    async fn begin(&self) {
        self.call("BeginPrompting", &Self::own()).await;
        let (said, _, exchange) = self.ready().await;
        assert!(said.is_empty() && exchange.starts_with("[sx-aes-1]\n"), "{said:?} {exchange:?}");
    }

    async fn perform(&self, kind: &str, properties: &[(&str, Value<'_>)]) {
        let public = BigUint::from(2u8).modpow(&self.private, &BigUint::parse_bytes(PRIME.as_bytes(), 16).unwrap());
        let exchange = format!("[sx-aes-1]\npublic={}\n", BASE64_STANDARD.encode(public.to_bytes_be()));
        let properties: HashMap<_, _> = properties.iter().map(|(name, value)| (*name, value)).collect();
        self.call("PerformPrompt", &(Self::own(), kind, properties, exchange)).await;
    }

    async fn ready(&self) -> (String, Properties, String) {
        match soon("the prompter", self.told.recv()).await.unwrap() {
            Told::Ready { said, properties, exchange } => (said, properties, exchange),
            Told::Done => panic!("it is over"),
        }
    }

    async fn stop(&self) {
        self.call("StopPrompting", &Self::own()).await;
        assert!(matches!(soon("the end", self.told.recv()).await, Ok(Told::Done)));
    }

    /// What is in the prompter's part.
    fn secret(&self, exchange: &str) -> Option<String> {
        let part = |name: &str| {
            let line = exchange.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('='));
            line.map(|line| BASE64_STANDARD.decode(line).unwrap())
        };
        let (secret, iv) = (part("secret")?, part("iv")?);
        let prime = BigUint::parse_bytes(PRIME.as_bytes(), 16).unwrap();
        let shared = BigUint::from_bytes_be(&part("public")?).modpow(&self.private, &prime).to_bytes_be();
        let mut key = [0; 16];
        Hkdf::<Sha256>::new(None, &shared).expand(&[], &mut key).unwrap();
        let cipher = cbc::Decryptor::<Aes128>::new(&key.into(), iv.as_slice().into());
        Some(String::from_utf8(cipher.decrypt_padded_vec_mut::<Pkcs7>(&secret).unwrap()).unwrap())
    }
}

#[test]
fn a_keyring_is_opened_gets_a_new_password_and_hears_a_no() {
    let bus = Bus::start();
    let (asker, events) = agents::channel();
    let shell = Shell(events);
    let own = block_on(bus.connect());
    beside(keyring::serve(&own, &asker, keyring::PATIENCE), async {
        let (first, second) = (Program::start(&bus, 0x1234_5678_9abc_def1).await, Program::start(&bus, 77_777).await);
        has_owner(&first.bus, PROMPTER).await;
        first.begin().await;
        // It is not the other one's turn before this one ends.
        second.call("BeginPrompting", &Program::own()).await;

        let unlock = [
            ("message", "Unlock Keyring".into()),
            ("description", "An app wants the keyring.".into()),
            ("choice-label", "_Open it at login".into()),
            ("continue-label", "_Unlock".into()),
        ];
        first.perform("password", &unlock).await;
        let request = shell.asked().await;
        let question = &request.question;
        assert_eq!((question.kind, &*question.title), (Kind::Unlock, "Unlock Keyring"));
        assert_eq!((&*question.message, &*question.choices), ("An app wants the keyring.", &["Unlock".to_owned()][..]));
        assert_eq!((question.fields.len(), &*question.checks[0].label), (1, "Open it at login"));
        let original = request.id;
        request.answer(answer(&["wröng"], &[true]));
        let (said, properties, exchange) = first.ready().await;
        assert_eq!((&*said, first.secret(&exchange).as_deref()), ("yes", Some("wröng")));
        assert_eq!(*properties["choice-chosen"], Value::Value(Box::new(true.into())));
        assert!(!exchange.contains("wröng"), "it is on the bus as it is");

        // What is not said again stays as it was.
        first.perform("password", &[("warning", "That was wrong.".into())]).await;
        let request = shell.asked().await;
        assert_eq!(
            (&*request.question.title, request.question.note.as_deref()),
            ("Unlock Keyring", Some("That was wrong."))
        );
        assert_eq!(request.question.replaces, Some(original));
        assert!(request.question.checks[0].on);
        drop(request);
        let (said, _, exchange) = first.ready().await;
        assert_eq!((&*said, first.secret(&exchange)), ("no", None));
        assert!(second.told.is_empty());
        first.stop().await;

        let (said, ..) = second.ready().await;
        assert_eq!(said, "");
        second.perform("password", &[("message", "New Keyring".into()), ("password-new", true.into())]).await;
        let request = shell.asked().await;
        let id = request.id;
        assert_eq!((request.question.kind, request.question.fields.len()), (Kind::NewPassword, 2));
        request.answer(answer(&["one", "two"], &[]));
        let request = shell.asked().await;
        assert_eq!(request.question.replaces, Some(id));
        assert_eq!(request.question.note.as_deref(), Some("The passwords do not match."));
        request.answer(answer(&["one", "one"], &[]));
        let (said, properties, exchange) = second.ready().await;
        assert_eq!((&*said, second.secret(&exchange).as_deref()), ("yes", Some("one")));
        assert_eq!(*properties["password-strength"], Value::Value(Box::new(1i32.into())));

        second.perform("confirm", &[("message", "No Password?".into()), ("password-new", false.into())]).await;
        let request = shell.asked().await;
        assert_eq!((request.question.kind, request.question.fields.len()), (Kind::Confirm, 0));
        request.answer(answer(&[], &[]));
        let (said, _, exchange) = second.ready().await;
        assert_eq!((&*said, second.secret(&exchange)), ("yes", None));

        // The program takes it back, and another one is gone without a word.
        second.perform("confirm", &[]).await;
        let request = shell.asked().await;
        second.stop().await;
        assert_eq!(shell.withdrawn().await, request.id);
        let third = Program::start(&bus, 5).await;
        third.begin().await;
        third.perform("password", &[]).await;
        let request = shell.asked().await;
        third.bus.close().await.unwrap();
        assert_eq!(shell.withdrawn().await, request.id);
        first.begin().await;
        first.perform("password", &unlock).await;
        let accepted = shell.asked().await;
        accepted.answer(answer(&["ok"], &[false]));
        assert_eq!(first.ready().await.0, "yes");
        assert!(shell.0.is_empty());
        first.stop().await;
        assert_eq!(shell.withdrawn().await, accepted.id);
    });
}

#[test]
fn a_program_that_does_not_go_on_loses_its_turn_and_the_user_can_take_longer() {
    const SHORT: Duration = Duration::from_secs(2);
    let bus = Bus::start();
    let (asker, events) = agents::channel();
    let shell = Shell(events);
    let own = block_on(bus.connect());
    beside(keyring::serve(&own, &asker, SHORT), async {
        let (first, second, third) =
            (Program::start(&bus, 3_333).await, Program::start(&bus, 77_777).await, Program::start(&bus, 5_555).await);
        has_owner(&first.bus, PROMPTER).await;
        first.begin().await;
        // It stays on the bus and says nothing more.
        second.begin().await;
        assert!(matches!(first.told.try_recv(), Ok(Told::Done)), "it hears that it is over");
        third.call("BeginPrompting", &Program::own()).await;

        second.perform("password", &[("message", "Unlock Keyring".into())]).await;
        let request = shell.asked().await;
        Timer::after(SHORT * 2).await;
        assert!(shell.0.is_empty() && second.told.is_empty() && third.told.is_empty(), "the user still thinks");
        request.answer(answer(&["late"], &[]));
        let (said, _, exchange) = second.ready().await;
        assert_eq!((&*said, second.secret(&exchange).as_deref()), ("yes", Some("late")));
        // The dialog of an unlock is there until the program says how it went, which this one never does.
        assert_eq!(shell.withdrawn().await, request.id);
        assert_eq!(third.ready().await.0, "");
        third.perform("confirm", &[]).await;
        shell.asked().await.answer(answer(&[], &[]));
        assert_eq!(third.ready().await.0, "yes");
        third.stop().await;
    });
}

/// The secrets in the keyring, with what they are found by.
type Kept = Arc<Mutex<Vec<(HashMap<String, String>, String)>>>;
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

const KEYRING: &str = "/org/freedesktop/secrets";

fn path(path: String) -> OwnedObjectPath {
    ObjectPath::try_from(path).unwrap().into()
}

struct Service(Kept);

#[interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    fn open_session(&self, _algorithm: &str, _input: Value<'_>) -> (OwnedValue, OwnedObjectPath) {
        (Value::from("").try_to_owned().unwrap(), path(format!("{KEYRING}/session")))
    }

    fn search_items(&self, wanted: HashMap<String, String>) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        let kept = self.0.lock().unwrap();
        let fits = |has: &HashMap<String, String>| wanted.iter().all(|(name, value)| has.get(name) == Some(value));
        let found = kept.iter().enumerate().filter(|(_, (has, _))| fits(has));
        (found.map(|(at, _)| path(format!("{KEYRING}/item/{at}"))).collect(), Vec::new())
    }

    fn unlock(&self, objects: Vec<OwnedObjectPath>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
        (objects, path("/".into()))
    }
}

struct Collection(Kept);

#[interface(name = "org.freedesktop.Secret.Collection")]
impl Collection {
    async fn create_item(
        &self,
        mut properties: Properties,
        secret: Secret,
        _replace: bool,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        let has = properties.remove("org.freedesktop.Secret.Item.Attributes").unwrap().try_into().unwrap();
        let at = {
            let mut kept = self.0.lock().unwrap();
            kept.push((has, String::from_utf8(secret.2).unwrap()));
            kept.len() - 1
        };
        let item = path(format!("{KEYRING}/item/{at}"));
        server.at(&item, Item(self.0.clone(), at)).await.unwrap();
        (item, path("/".into()))
    }
}

struct Item(Kept, usize);

#[interface(name = "org.freedesktop.Secret.Item")]
impl Item {
    fn get_secret(&self, session: OwnedObjectPath) -> (Secret,) {
        ((session, Vec::new(), self.0.lock().unwrap()[self.1].1.clone().into_bytes(), "text/plain".into()),)
    }

    fn delete(&self) -> OwnedObjectPath {
        // The others keep their places.
        self.0.lock().unwrap()[self.1] = Default::default();
        path("/".into())
    }
}

struct Session;

#[interface(name = "org.freedesktop.Secret.Session")]
impl Session {
    fn close(&self) {}
}

async fn safe(bus: &Bus, kept: &Kept) -> Connection {
    let safe = bus.connect().await;
    let server = safe.object_server();
    server.at(KEYRING, Service(kept.clone())).await.unwrap();
    server.at(format!("{KEYRING}/aliases/default"), Collection(kept.clone())).await.unwrap();
    server.at(format!("{KEYRING}/session"), Session).await.unwrap();
    safe.request_name("org.freedesktop.secrets").await.unwrap();
    safe
}

const NETWORK_MANAGER: &str = "org.freedesktop.NetworkManager";

/// Hands on who has registered.
struct AgentManager(Sender<String>);

#[interface(name = "org.freedesktop.NetworkManager.AgentManager")]
impl AgentManager {
    fn register_with_capabilities(&self, identifier: &str, capabilities: u32, #[zbus(header)] header: Header<'_>) {
        assert_eq!((identifier, capabilities), ("org.dwerg.Shell", 1));
        self.0.try_send(header.sender().unwrap().to_string()).unwrap();
    }
}

type Settings = HashMap<&'static str, HashMap<&'static str, Value<'static>>>;

struct NetworkManager {
    bus: Connection,
    agent: String,
}

impl NetworkManager {
    async fn start(on: &Bus) -> (Self, Receiver<String>) {
        let (tells, registered) = async_channel::unbounded();
        let bus = on.connect().await;
        let path = "/org/freedesktop/NetworkManager/AgentManager";
        bus.object_server().at(path, AgentManager(tells)).await.unwrap();
        bus.request_name(NETWORK_MANAGER).await.unwrap();
        (Self { bus, agent: String::new() }, registered)
    }

    async fn call<B: serde::Serialize + zbus::zvariant::DynamicType>(
        &self,
        from: &Connection,
        method: &str,
        body: &B,
    ) -> zbus::Result<zbus::Message> {
        let (path, interface) =
            ("/org/freedesktop/NetworkManager/SecretAgent", "org.freedesktop.NetworkManager.SecretAgent");
        from.call_method(Some(&*self.agent), path, Some(interface), method, body).await
    }

    /// The secrets that the agent has for a setting, or the last part of its error's name.
    async fn secrets(&self, of: &Settings, name: &str, flags: u32) -> Result<HashMap<String, String>, String> {
        self.secrets_from(&self.bus, of, name, flags).await
    }

    async fn secrets_from(
        &self,
        from: &Connection,
        of: &Settings,
        name: &str,
        flags: u32,
    ) -> Result<HashMap<String, String>, String> {
        let hints: [&str; 0] = [];
        let said = self.call(from, "GetSecrets", &(of, connection(), name, &hints[..], flags)).await;
        let said = said.map_err(|error| match error {
            zbus::Error::MethodError(name, ..) => name.rsplit('.').next().unwrap().to_owned(),
            error => panic!("{error}"),
        })?;
        let mut all: HashMap<String, Properties> = said.body().deserialize().unwrap();
        assert_eq!(all.len(), 1);
        let setting = all.remove(name).unwrap();
        if name == "vpn" {
            return Ok(setting.into_iter().next().unwrap().1.try_into().unwrap());
        }
        Ok(setting.into_iter().map(|(key, secret)| (key, secret.try_into().unwrap())).collect())
    }
}

fn connection() -> ObjectPath<'static> {
    ObjectPath::from_static_str_unchecked("/org/freedesktop/NetworkManager/Settings/7")
}

fn network(uuid: &'static str, setting: &'static str, of: &[(&'static str, Value<'static>)]) -> Settings {
    let connection = HashMap::from([("id", "Office".into()), ("uuid", uuid.into())]);
    HashMap::from([
        ("connection", connection),
        (setting, of.iter().map(|(a, b)| (*a, b.try_clone().unwrap())).collect()),
    ])
}

const WIFI: &str = "802-11-wireless-security";
const ENTERPRISE: &str = "802-1x";

#[test]
fn a_network_gets_its_secrets_from_the_user_and_then_from_the_keyring() {
    let bus = Bus::start();
    let kept = Kept::default();
    let (asker, events) = agents::channel();
    let shell = Shell(events);
    let own = block_on(bus.connect());
    beside(secrets::serve(&own, &own, &asker), async {
        let _safe = safe(&bus, &kept).await;
        // It comes after the shell.
        let (mut manager, registered) = NetworkManager::start(&bus).await;
        manager.agent = soon("the agent", registered.recv()).await.unwrap();
        let has = |key: &str, secret: &str| Ok(HashMap::from([(key.to_owned(), secret.to_owned())]));
        let is_kept = async |count: usize| {
            soon("the secret in the keyring", async {
                while kept.lock().unwrap().len() < count {
                    Timer::after(Duration::from_millis(10)).await;
                }
            })
            .await;
        };

        let wifi = network("a-1", WIFI, &[("key-mgmt", "wpa-psk".into()), ("psk-flags", 1u32.into())]);
        // Without the user there is none.
        assert_eq!(manager.secrets(&wifi, WIFI, 0).await, Err("NoSecrets".into()));
        let says = async {
            let request = shell.asked().await;
            let question = &request.question;
            assert_eq!((question.kind, &*question.message), (Kind::Network, "Office needs a password."));
            assert!(matches!(question.about, Some(About::Network { security: Some(Security::WpaPsk), .. })));
            assert!(question.timeout.is_some() && question.fields[0].hidden && question.checks[0].on);
            request.answer(answer(&["correct horse"], &[true]));
        };
        let (secrets, ()) = zip(manager.secrets(&wifi, WIFI, 1), says).await;
        assert_eq!(secrets, has("psk", "correct horse"));
        is_kept(1).await;
        let attributes = kept.lock().unwrap()[0].0.clone();
        let wanted = [
            ("xdg:schema", "org.freedesktop.NetworkManager.Connection"),
            ("connection-uuid", "a-1"),
            ("setting-name", WIFI),
            ("setting-key", "psk"),
        ];
        assert_eq!(attributes, wanted.map(|(name, value)| (name.to_owned(), value.to_owned())).into());
        // From now on nobody is asked, unless it was wrong.
        assert_eq!(manager.secrets(&wifi, WIFI, 0).await, has("psk", "correct horse"));
        let says = async { drop(shell.asked().await) };
        let (secrets, ()) = zip(manager.secrets(&wifi, WIFI, 1 | 2), says).await;
        assert_eq!(secrets, Err("UserCanceled".into()));

        for (key, rule) in [("none", Security::Wep), ("sae", Security::Sae)] {
            let profile = network("wifi", WIFI, &[("key-mgmt", key.into())]);
            let says = async {
                let request = shell.asked().await;
                assert!(
                    matches!(request.question.about, Some(About::Network { security: Some(found), .. }) if found == rule)
                );
            };
            let (secrets, ()) = zip(manager.secrets(&profile, WIFI, 3), says).await;
            assert_eq!(secrets, Err("UserCanceled".into()));
        }

        let of = [("eap", vec!["peap"].into()), ("identity", "kim".into()), ("password-flags", 1u32.into())];
        let enterprise = network("b-2", ENTERPRISE, &of);
        let says = async {
            let request = shell.asked().await;
            assert_eq!(request.question.message, "Office needs the password of kim.");
            request.answer(answer(&["not kept"], &[false]));
        };
        let (secrets, ()) = zip(manager.secrets(&enterprise, ENTERPRISE, 1), says).await;
        assert_eq!(secrets, has("password", "not kept"));
        assert_eq!(manager.secrets(&enterprise, ENTERPRISE, 0).await, Err("NoSecrets".into()));
        let says = async { shell.asked().await.answer(answer(&["kept"], &[true])) };
        zip(manager.secrets(&enterprise, ENTERPRISE, 1), says).await.0.unwrap();
        is_kept(2).await;
        assert_eq!(manager.secrets(&enterprise, ENTERPRISE, 1).await, has("password", "kept"));

        // NetworkManager takes a question back.
        let cancels = async {
            let request = shell.asked().await;
            manager.call(&manager.bus, "CancelGetSecrets", &(connection(), ENTERPRISE)).await.unwrap();
            assert_eq!(shell.withdrawn().await, request.id);
        };
        let (secrets, ()) = zip(manager.secrets(&enterprise, ENTERPRISE, 1 | 2), cancels).await;
        assert_eq!(secrets, Err("AgentCanceled".into()));

        // The system keeps this one itself, so there is nothing to ask about that.
        let data = HashMap::from([("password-flags", "0"), ("username", "kim")]);
        let vpn = network("c-3", "vpn", &[("data", data.into())]);
        let says = async {
            let request = shell.asked().await;
            assert_eq!((request.question.kind, request.question.checks.len()), (Kind::Vpn, 0));
            request.answer(answer(&["tunnel"], &[]));
        };
        let (secrets, ()) = zip(manager.secrets(&vpn, "vpn", 1), says).await;
        assert_eq!(secrets, has("password", "tunnel"));

        // Nobody else gets one.
        let other = bus.connect().await;
        assert_eq!(manager.secrets_from(&other, &wifi, WIFI, 1).await, Err("NotAuthorized".into()));

        manager.call(&manager.bus, "DeleteSecrets", &(&wifi, connection())).await.unwrap();
        assert_eq!(manager.secrets(&wifi, WIFI, 0).await, Err("NoSecrets".into()));
        assert_eq!(manager.secrets(&enterprise, ENTERPRISE, 0).await, has("password", "kept"));
        let new = [("key-mgmt", "wpa-psk".into()), ("psk-flags", 1u32.into()), ("psk", "from the settings".into())];
        manager.call(&manager.bus, "SaveSecrets", &(network("a-1", WIFI, &new), connection())).await.unwrap();
        assert_eq!(manager.secrets(&wifi, WIFI, 0).await, has("psk", "from the settings"));

        // It starts again, with a question open.
        let ends = async {
            let request = shell.asked().await;
            manager.bus.clone().close().await.unwrap();
            assert_eq!(shell.withdrawn().await, request.id);
        };
        let asks = async {
            // The connection ends under it.
            let hints: [&str; 0] = [];
            manager.call(&manager.bus, "GetSecrets", &(&wifi, connection(), WIFI, &hints[..], 3u32)).await.ok();
            std::future::pending::<()>().await;
        };
        or(ends, asks).await;
        let (_again, registered) = NetworkManager::start(&bus).await;
        soon("the agent again", registered.recv()).await.unwrap();
    });
}

/// What GTK is told: how it went, and what the user says.
type Said = (u32, Properties);

async fn mounts<B: serde::Serialize + zbus::zvariant::DynamicType>(app: &Connection, method: &str, body: &B) -> Said {
    let (path, interface) = ("/org/gtk/MountOperationHandler", "org.Gtk.MountOperationHandler");
    app.call_method(Some(mount::NAME), path, Some(interface), method, body).await.unwrap().body().deserialize().unwrap()
}

#[test]
fn gtk_asks_for_a_password_about_a_busy_drive_and_what_to_do() {
    let bus = Bus::start();
    let (asker, events): (Asker, _) = agents::channel();
    let shell = Shell(events);
    let own = block_on(bus.connect());
    // It returns once it has the name.
    block_on(mount::serve(&own, &asker)).unwrap();
    block_on(async {
        let app = bus.connect().await;
        let text = "Unlock “Work”\nIt is encrypted.";
        // A password that can be kept.
        let asks = |id: &'static str| (id, text, "drive-harddisk", "", "", 1u32 | 8);
        let says = async {
            let request = shell.asked().await;
            let question = &request.question;
            assert_eq!((question.kind, &*question.title), (Kind::Mount, "Unlock “Work”"));
            assert_eq!((&*question.message, question.fields.len()), ("It is encrypted.", 1));
            assert_eq!(question.lists[0].taken, Some(0));
            request.answer(Answer { lists: vec![Some(2)], ..answer(&["open sesame"], &[]) });
        };
        let ((result, said), ()) = zip(mounts(&app, "AskPassword", &asks("one")), says).await;
        assert_eq!((result, <&str>::try_from(&said["password"]).unwrap()), (0, "open sesame"));
        assert_eq!(u32::try_from(&said["password_save"]).unwrap(), 2);
        let says = async { drop(shell.asked().await) };
        let ((result, said), ()) = zip(mounts(&app, "AskPassword", &asks("two")), says).await;
        assert_eq!((result, said.len()), (1, 0));

        let choices = ["Unmount Anyway", "Cancel"];
        let asks = |ids: Vec<i32>| ("three", "The drive is busy\nClose these.", "", ids, choices.to_vec());
        let me = i32::try_from(std::process::id()).unwrap();
        let list = asks(vec![me]);
        let first = mounts(&app, "ShowProcesses", &list);
        let second = async {
            let request = shell.asked().await;
            assert_eq!((request.question.kind, request.question.cancel.as_deref()), (Kind::Busy, None));
            let name = std::fs::read_to_string("/proc/self/comm").unwrap();
            let processes: Vec<_> = request.question.processes.iter().map(|one| (one.id as i32, &*one.name)).collect();
            assert_eq!(processes, [(me, name.trim())]);
            // Another list for the same drive.
            let says = async {
                let next = shell.asked().await;
                assert_eq!((next.question.replaces, next.question.processes.len()), (Some(request.id), 0));
                assert_eq!(shell.withdrawn().await, request.id);
                next.answer(Answer { choice: 1, ..Answer::default() });
            };
            let ((result, said), ()) = zip(mounts(&app, "ShowProcesses", &asks(vec![])), says).await;
            assert_eq!((result, i32::try_from(&said["choice"]).unwrap()), (0, 1));
        };
        let ((result, _), ()) = zip(first, second).await;
        assert_eq!(result, 2, "the first one is not answered");

        let asks = ("four", "Trust this server?", "", vec!["Trust", "Stop"]);
        let says = async {
            let request = shell.asked().await;
            assert_eq!((request.question.kind, request.question.cancel.as_deref()), (Kind::Choose, Some("Cancel")));
            request.answer(answer(&[], &[]));
        };
        let ((result, said), ()) = zip(mounts(&app, "AskQuestion", &asks), says).await;
        assert_eq!((result, i32::try_from(&said["choice"]).unwrap()), (0, 0));

        // The app has no use for it any more.
        let closes = async {
            let request = shell.asked().await;
            let (path, interface) = ("/org/gtk/MountOperationHandler", "org.Gtk.MountOperationHandler");
            app.call_method(Some(mount::NAME), path, Some(interface), "Close", &()).await.unwrap();
            assert_eq!(shell.withdrawn().await, request.id);
        };
        let ((result, _), ()) = zip(mounts(&app, "AskQuestion", &asks), closes).await;
        assert_eq!(result, 2);
    });
}
