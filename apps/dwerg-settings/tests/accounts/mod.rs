//! An AccountsService and a polkit authority on the test's private system bus.
#![allow(clippy::unwrap_used, reason = "a missing bus ends the test")]

use std::{
    collections::HashMap,
    pin::Pin,
    sync::mpsc::{self, Receiver, Sender},
};
use zbus::{
    Connection,
    connection::Builder,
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

pub struct Authority {
    calls: Sender<Call>,
    /// How many temporary authorizations there were, the last of which can be in force.
    count: u32,
    held: bool,
    /// Whether it refuses to take one back.
    pub keeps: bool,
    /// Whether it fails to answer a question that nobody is asked a password for.
    pub fails: bool,
    /// What the next one who is asked for a password takes to type it.
    pub password: Option<Wait>,
}

impl Authority {
    fn id(&self) -> String {
        format!("tmpauthz{}", self.count)
    }
}

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    async fn check_authorization(
        &mut self,
        #[zbus(header)] header: Header<'_>,
        subject: (String, HashMap<String, OwnedValue>),
        action: &str,
        _details: HashMap<String, String>,
        flags: u32,
        _cancel: &str,
    ) -> zbus::fdo::Result<(bool, bool, HashMap<String, String>)> {
        assert_eq!(action, "org.freedesktop.accounts.user-administration");
        assert_eq!(subject.0, "system-bus-name");
        let name = subject.1.get("name").and_then(|name| name.downcast_ref::<&str>().ok());
        if name.is_none() || name != header.sender().map(|sender| sender.as_str()) {
            return Err(zbus::fdo::Error::AccessDenied("only one's own authorization".into()));
        }
        if self.fails && flags == 0 {
            return Err(zbus::fdo::Error::Failed("not now".into()));
        }
        if !self.held && flags == 0 {
            return Ok((false, true, HashMap::new()));
        }
        if !self.held {
            if let Some(password) = self.password.take() {
                password.await;
            }
            (self.held, self.count) = (true, self.count + 1);
            self.calls.send(Call::Unlock).unwrap();
        }
        Ok((true, false, HashMap::from([("polkit.temporary_authorization_id".into(), self.id())])))
    }

    fn revoke_temporary_authorization_by_id(&mut self, id: String) -> zbus::fdo::Result<()> {
        if self.keeps || !self.held || id != self.id() {
            let _ = self.calls.send(Call::Kept);
            return Err(zbus::fdo::Error::Failed("it stays".into()));
        }
        self.held = false;
        let _ = self.calls.send(Call::Lock(id));
        Ok(())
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
    let authority =
        Authority { calls: send.clone(), count: 0, held: false, keeps: false, fails: false, password: None };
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
