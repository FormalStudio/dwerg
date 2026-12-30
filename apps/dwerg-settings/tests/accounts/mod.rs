//! An AccountsService and a polkit authority on the test's private system bus.
#![allow(clippy::unwrap_used, reason = "a missing bus ends the test")]

use std::{
    collections::HashMap,
    io,
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    pin::Pin,
    sync::{
        Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};
use zbus::{
    Connection,
    connection::Builder,
    fdo::DBusProxy,
    interface,
    message::Header,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

#[derive(Debug, PartialEq)]
pub enum Call {
    Read,
    /// Somebody was asked for a password.
    Unlock,
    Lock(String),
    /// Somebody was, and whoever asked is gone from the bus.
    Nobody,
    /// A revoke that failed.
    Kept,
    Create(String, String, i32),
    Password(u32),
    Kind(u32, i32),
    Name(u32, String),
    Automatic(u32, bool),
    Delete(i64, bool),
}

pub const OTHER: u32 = 36001;
const NEW: u32 = OTHER + 2;

fn path(id: u32) -> OwnedObjectPath {
    ObjectPath::try_from(format!("/org/freedesktop/Accounts/User{id}")).unwrap().into()
}

pub const PATH: &str = "/org/freedesktop/Accounts";

pub type Wait = Pin<Box<dyn Future<Output = ()> + Send + Sync>>;

pub struct Accounts {
    users: Vec<u32>,
    calls: Sender<Call>,
    /// What the next answer with the users waits for.
    pub waits: Option<Wait>,
}

#[interface(name = "org.freedesktop.Accounts")]
impl Accounts {
    async fn list_cached_users(&mut self) -> Vec<OwnedObjectPath> {
        if let Some(waits) = self.waits.take() {
            waits.await;
        }
        let _ = self.calls.send(Call::Read);
        self.users.iter().copied().map(path).collect()
    }

    fn find_user_by_id(&self, id: i64) -> OwnedObjectPath {
        path(id as u32)
    }

    fn create_user(&self, login: &str, name: &str, kind: i32) -> OwnedObjectPath {
        self.calls.send(Call::Create(login.into(), name.into(), kind)).unwrap();
        path(NEW)
    }

    fn delete_user(&self, id: i64, files: bool) {
        self.calls.send(Call::Delete(id, files)).unwrap();
    }
}

struct User(u32, &'static str, &'static str, i32, Sender<Call>);

#[interface(name = "org.freedesktop.Accounts.User")]
impl User {
    #[zbus(property)]
    fn uid(&self) -> u64 {
        self.0.into()
    }
    #[zbus(property)]
    fn user_name(&self) -> &str {
        self.1
    }
    #[zbus(property)]
    fn real_name(&self) -> &str {
        self.2
    }
    #[zbus(property)]
    fn account_type(&self) -> i32 {
        self.3
    }
    #[zbus(property)]
    fn system_account(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn locked(&self) -> bool {
        false
    }

    fn set_account_type(&self, kind: i32) {
        self.4.send(Call::Kind(self.0, kind)).unwrap();
    }
    fn set_real_name(&self, name: &str) {
        self.4.send(Call::Name(self.0, name.into())).unwrap();
    }
    fn set_automatic_login(&self, on: bool) {
        self.4.send(Call::Automatic(self.0, on)).unwrap();
    }
    fn set_password(&self, hash: &str, hint: &str) {
        assert!(hash.starts_with('$') && hint.is_empty());
        self.4.send(Call::Password(self.0)).unwrap();
    }
}

#[derive(Default)]
pub struct Polkit {
    /// How many temporary authorizations there were, the last of which can be in force.
    count: u32,
    held: bool,
    /// How often somebody asked what is there, without a password.
    pub checks: u32,
    /// Whether it refuses to take one back.
    pub keeps: bool,
    /// Whether it fails to answer a question that nobody is asked a password for.
    pub fails: bool,
    /// Whether the next answer to a password is lost, or no.
    pub loses: bool,
    pub refuses: bool,
    /// What the next one who is asked for a password takes to type it.
    pub password: Option<Wait>,
}

impl Polkit {
    fn id(&self) -> String {
        format!("tmpauthz{}", self.count)
    }

    fn answer(&self) -> (bool, bool, HashMap<String, String>) {
        let details = [("polkit.temporary_authorization_id".into(), self.id())];
        (self.held, !self.held, details.into_iter().filter(|_| self.held).collect())
    }
}

/// It answers one question while another waits for its password, as polkit does.
pub struct Authority {
    calls: Sender<Call>,
    polkit: Mutex<Polkit>,
}

impl Authority {
    pub fn set<T>(&self, set: impl FnOnce(&mut Polkit) -> T) -> T {
        set(&mut self.polkit.lock().unwrap())
    }
}

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    #[allow(clippy::too_many_arguments, reason = "polkit's own, and two of zbus")]
    async fn check_authorization(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
        subject: (String, HashMap<String, OwnedValue>),
        action: &str,
        _details: HashMap<String, String>,
        flags: u32,
        _cancel: &str,
    ) -> zbus::fdo::Result<(bool, bool, HashMap<String, String>)> {
        assert_eq!(action, "org.freedesktop.accounts.user-administration");
        assert_eq!(subject.0, "system-bus-name");
        let name = subject.1.get("name").and_then(|name| name.downcast_ref::<&str>().ok());
        let sender = header.sender().unwrap();
        if name != Some(sender.as_str()) {
            return Err(zbus::fdo::Error::AccessDenied("only one's own authorization".into()));
        }
        if flags == 0 {
            return self.set(|polkit| {
                polkit.checks += 1;
                if polkit.fails { Err(zbus::fdo::Error::Failed("not now".into())) } else { Ok(polkit.answer()) }
            });
        }
        let password = self.set(|polkit| polkit.password.take().filter(|_| !polkit.held));
        if let Some(password) = password {
            password.await;
        }
        // The authorization is for the process that has the name when it is given.
        let is_there = DBusProxy::new(bus).await?.name_has_owner(sender.clone().into()).await?;
        self.set(|polkit| {
            if std::mem::take(&mut polkit.refuses) {
                self.calls.send(Call::Unlock).unwrap();
                return Ok((false, false, HashMap::new()));
            }
            if !is_there {
                self.calls.send(Call::Nobody).unwrap();
            } else if !polkit.held {
                (polkit.held, polkit.count) = (true, polkit.count + 1);
                self.calls.send(Call::Unlock).unwrap();
            }
            if std::mem::take(&mut polkit.loses) {
                return Err(zbus::fdo::Error::NoReply("lost".into()));
            }
            Ok(polkit.answer())
        })
    }

    fn revoke_temporary_authorization_by_id(&self, id: String) -> zbus::fdo::Result<()> {
        self.set(|polkit| {
            if polkit.keeps || !polkit.held || id != polkit.id() {
                let _ = self.calls.send(Call::Kept);
                return Err(zbus::fdo::Error::Failed("it stays".into()));
            }
            polkit.held = false;
            let _ = self.calls.send(Call::Lock(id));
            Ok(())
        })
    }
}

pub async fn start(address: &str, count: usize) -> (Connection, Receiver<Call>) {
    let (send, receive) = mpsc::channel();
    let own = rustix::process::getuid().as_raw();
    let users = [
        (own, "lina", "Lina Ortega", 1),
        (OTHER, "ines", "Inés Pérez", 0),
        (OTHER + 1, "tomas", "Tomás Martín", 0),
        (NEW, "mira", "Mira Ruiz", 0),
    ];
    let ids = users.iter().take(count).map(|u| u.0).collect();
    let authority = Authority { calls: send.clone(), polkit: Mutex::default() };
    let mut service = Builder::address(address)
        .unwrap()
        .name("org.freedesktop.Accounts")
        .unwrap()
        .name("org.freedesktop.PolicyKit1")
        .unwrap()
        .name("org.gnome.DisplayManager")
        .unwrap()
        .serve_at("/org/freedesktop/PolicyKit1/Authority", authority)
        .unwrap()
        .serve_at(PATH, Accounts { users: ids, calls: send.clone(), waits: None })
        .unwrap();
    for (id, login, name, kind) in users {
        service = service.serve_at(path(id), User(id, login, name, kind, send.clone())).unwrap();
    }
    (service.build().await.unwrap(), receive)
}

/// A way to the bus for one connection, which the bus still sees after that has ended.
#[allow(dead_code, reason = "the desktop tests include this file and cut no connection")]
pub struct Relay {
    address: String,
    near: Receiver<UnixStream>,
    held: Sender<()>,
}

#[allow(dead_code, reason = "the desktop tests include this file and cut no connection")]
impl Relay {
    pub fn start(bus: &str) -> Self {
        let far = bus.strip_prefix("unix:path=").unwrap().to_owned();
        let path = format!("{far}-relay");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let ((held, holds), (sends, near)) = (mpsc::channel(), mpsc::channel());
        thread::spawn(move || {
            let (mut near, _) = listener.accept().unwrap();
            let mut far = UnixStream::connect(far).unwrap();
            sends.send(near.try_clone().unwrap()).unwrap();
            let (mut from, mut to) = (far.try_clone().unwrap(), near.try_clone().unwrap());
            thread::spawn(move || {
                let _ = io::copy(&mut from, &mut to);
                io::copy(&mut from, &mut io::sink())
            });
            let _ = io::copy(&mut near, &mut far);
            let _ = holds.recv();
            let _ = far.shutdown(Shutdown::Both);
        });
        Self { address: format!("unix:path={path}"), near, held }
    }

    pub async fn connect(&self) -> Connection {
        Builder::address(&*self.address).unwrap().build().await.unwrap()
    }

    /// The connection is lost on this side only.
    pub fn cut(&self) {
        self.near.recv().unwrap().shutdown(Shutdown::Both).unwrap();
    }

    /// The bus sees that it has ended.
    pub fn end(self) {
        self.held.send(()).unwrap();
    }
}
