//! The users of the machine and the way from one to the next, against an AccountsService, a logind and login screens of the
//! test's own on a bus of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use async_io::block_on;
use dwerg_setup::{
    Account, AccountKind, Avatar, Error, NewAccount, NewPassword, Passwd, Secret, Sessions, Users, login_of,
};
use futures_lite::StreamExt;
use zbus::{
    Connection, DBusError, ObjectServer, interface,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedObjectPath},
};

mod daemon;
mod logind;

use self::{
    daemon::Bus,
    logind::{Logind, One},
};

const OLD: &str = "Quartz-lemon-51";
const NEW: &str = "Velvet-harbour-88";

fn secret(text: &str) -> Secret {
    text.to_owned().into()
}

#[derive(Debug, DBusError)]
#[zbus(prefix = "org.freedesktop.Accounts.Error")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    PermissionDenied(String),
    UserExists(String),
    UserDoesNotExist(String),
    Failed(String),
}

#[derive(Clone, Debug, Default)]
struct User {
    login: String,
    name: String,
    kind: i32,
    picture: String,
    /// What the file of the picture had when it was given.
    pixels: Vec<u8>,
    by_itself: bool,
    hash: String,
    mode: i32,
    is_system: bool,
}

#[derive(Default)]
struct Kept {
    users: BTreeMap<u32, User>,
    /// The next call of this name is refused.
    refuses: Option<&'static str>,
    removed: Vec<(u32, bool)>,
}

#[derive(Clone, Default)]
struct Accounts(Arc<Mutex<Kept>>);

fn path(id: u32) -> OwnedObjectPath {
    ObjectPath::try_from(format!("/org/freedesktop/Accounts/User{id}")).unwrap().into()
}

impl Accounts {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap()
    }

    fn user(&self, id: u32) -> User {
        self.kept().users[&id].clone()
    }

    fn may(&self, call: &'static str) -> Result<(), Refusal> {
        let mut kept = self.kept();
        if kept.refuses == Some(call) {
            kept.refuses = None;
            return Err(Refusal::PermissionDenied("Not authorized".into()));
        }
        Ok(())
    }

    async fn on(&self, bus: &Bus, users: &[(u32, &str, &str, i32)]) -> Connection {
        let builder = bus.builder().serve_at("/org/freedesktop/Accounts", self.clone()).unwrap();
        let service = builder.name("org.freedesktop.Accounts").unwrap().build().await.unwrap();
        for (id, login, name, kind) in users {
            let user = User { login: (*login).into(), name: (*name).into(), kind: *kind, ..User::default() };
            self.kept().users.insert(*id, user);
            service.object_server().at(path(*id), OneUser(self.clone(), *id)).await.unwrap();
        }
        service
    }
}

#[interface(name = "org.freedesktop.Accounts")]
impl Accounts {
    fn list_cached_users(&self) -> Vec<OwnedObjectPath> {
        self.kept().users.keys().map(|id| path(*id)).collect()
    }

    fn find_user_by_id(&self, id: i64) -> Result<OwnedObjectPath, Refusal> {
        let is_there = self.kept().users.contains_key(&(id as u32));
        if is_there { Ok(path(id as u32)) } else { Err(Refusal::UserDoesNotExist("no such user".into())) }
    }

    async fn create_user(
        &self,
        login: &str,
        name: &str,
        kind: i32,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> Result<OwnedObjectPath, Refusal> {
        self.may("CreateUser")?;
        let id = {
            let mut kept = self.kept();
            if kept.users.values().any(|user| user.login == login) {
                return Err(Refusal::UserExists(format!("A user with name '{login}' already exists")));
            }
            let id = kept.users.keys().max().map_or(1000, |last| last + 1);
            kept.users.insert(id, User { login: login.into(), name: name.into(), kind, ..User::default() });
            id
        };
        server.at(path(id), OneUser(self.clone(), id)).await?;
        Self::user_added(&emitter, path(id)).await?;
        Ok(path(id))
    }

    async fn delete_user(
        &self,
        id: i64,
        with_files: bool,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> Result<(), Refusal> {
        self.may("DeleteUser")?;
        let id = id as u32;
        {
            let mut kept = self.kept();
            kept.users.remove(&id).ok_or(Refusal::Failed("no such user".into()))?;
            kept.removed.push((id, with_files));
        }
        server.remove::<OneUser, _>(path(id)).await?;
        Ok(())
    }

    #[zbus(signal)]
    async fn user_added(emitter: &SignalEmitter<'_>, user: OwnedObjectPath) -> zbus::Result<()>;
}

struct OneUser(Accounts, u32);

impl OneUser {
    fn set(&self, call: &'static str, how: impl FnOnce(&mut User)) -> Result<(), Refusal> {
        self.0.may(call)?;
        how(self.0.kept().users.get_mut(&self.1).unwrap());
        Ok(())
    }

    fn is(&self) -> User {
        self.0.user(self.1)
    }
}

#[interface(name = "org.freedesktop.Accounts.User")]
impl OneUser {
    #[zbus(name = "SetUserName")]
    fn login(&self, login: &str) -> Result<(), Refusal> {
        self.set("SetUserName", |user| user.login = login.into())
    }

    #[zbus(name = "SetRealName")]
    fn name(&self, name: &str) -> Result<(), Refusal> {
        self.set("SetRealName", |user| user.name = name.into())
    }

    #[zbus(name = "SetAccountType")]
    fn kind(&self, kind: i32) -> Result<(), Refusal> {
        self.set("SetAccountType", |user| user.kind = kind)
    }

    #[zbus(name = "SetIconFile")]
    fn picture(&self, file: &str) -> Result<(), Refusal> {
        self.set("SetIconFile", |user| {
            user.pixels = if file.is_empty() { Vec::new() } else { fs::read(file).unwrap() };
            user.picture = file.into();
        })
    }

    #[zbus(name = "SetPassword")]
    fn password(&self, hash: &str, _hint: &str) -> Result<(), Refusal> {
        self.set("SetPassword", |user| (user.hash, user.mode) = (hash.into(), 0))
    }

    #[zbus(name = "SetPasswordMode")]
    fn mode(&self, mode: i32) -> Result<(), Refusal> {
        self.set("SetPasswordMode", |user| user.mode = mode)
    }

    #[zbus(name = "SetAutomaticLogin")]
    fn by_itself(&self, on: bool) -> Result<(), Refusal> {
        self.set("SetAutomaticLogin", |user| user.by_itself = on)
    }

    #[zbus(property)]
    fn uid(&self) -> zbus::fdo::Result<u64> {
        self.0.may("Uid").map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
        Ok(self.1.into())
    }

    #[zbus(property)]
    fn user_name(&self) -> String {
        self.is().login
    }

    #[zbus(property)]
    fn real_name(&self) -> String {
        self.is().name
    }

    #[zbus(property)]
    fn account_type(&self) -> i32 {
        self.is().kind
    }

    #[zbus(property)]
    fn icon_file(&self) -> String {
        self.is().picture
    }

    #[zbus(property)]
    fn automatic_login(&self) -> bool {
        self.is().by_itself
    }

    #[zbus(property)]
    fn password_mode(&self) -> i32 {
        self.is().mode
    }

    #[zbus(property)]
    fn locked(&self) -> bool {
        self.is().hash.is_empty()
    }

    #[zbus(property)]
    fn system_account(&self) -> bool {
        self.is().is_system
    }
}

const TWO: [(u32, &str, &str, i32); 2] = [(1000, "kyan", "Kyan de Sutter", 1), (1001, "ana", "Ámbar", 0)];

fn new(login: &str, password: NewPassword) -> NewAccount {
    let (kind, name) = (AccountKind::Standard, "Leo Costa".into());
    NewAccount { login: login.into(), name, kind, password, logs_in_by_itself: false }
}

fn logins(all: &[Account]) -> Vec<&str> {
    all.iter().map(|account| &*account.login).collect()
}

#[test]
fn users_are_listed_by_their_names_without_those_of_the_system() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let _service = accounts.on(&bus, &[TWO[0], TWO[1], (1002, "zoe", "", 0), (960, "gdm", "GDM", 0)]).await;
        accounts.kept().users.get_mut(&960).unwrap().is_system = true;
        let users = Users::new(&bus.connect().await);
        let all = users.list().await.unwrap();
        assert_eq!(logins(&all), ["ana", "kyan", "zoe"]);
        assert_eq!((all[1].id, all[1].kind, all[1].avatar.clone()), (1000, AccountKind::Administrator, None));
        assert_eq!((all[2].shown_name(), all[0].shown_name()), ("zoe", "Ámbar"));
        assert_eq!(login_of("Ana María", &all).as_deref(), Some("ana2"));
    });
}

/// As an installer does on a system that has nobody yet, and no logind either.
#[test]
fn users_are_added_from_the_first_one_on() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let _service = accounts.on(&bus, &[]).await;
        let users = Users::of_new_system(&bus.connect().await);
        assert!(users.list().await.unwrap().is_empty());
        let mut changes = users.changes().await.unwrap();
        let first = NewAccount {
            kind: AccountKind::Administrator,
            logs_in_by_itself: true,
            ..new("leo", NewPassword::Set(secret(NEW)))
        };
        let leo = users.add(&first).await.unwrap();
        changes.next().await.unwrap().unwrap();
        assert_eq!((&*leo.login, &*leo.name, leo.kind), ("leo", "Leo Costa", AccountKind::Administrator));
        assert!(leo.logs_in_by_itself && !leo.is_locked && !leo.chooses_password);
        let hash = accounts.user(leo.id).hash;
        assert!(hash.starts_with('$') && !hash.contains(NEW), "{hash}");

        let ines = users.add(&new("ines", NewPassword::AtLogin)).await.unwrap();
        assert!(ines.chooses_password && !ines.logs_in_by_itself);
        assert!(matches!(users.add(&new("leo", NewPassword::AtLogin)).await, Err(Error::NameTaken)));
        assert!(matches!(users.add(&new("Leo", NewPassword::AtLogin)).await, Err(Error::Invalid(_))));
        assert_eq!(users.list().await.unwrap().len(), 2);
        users.remove(ines.id, true).await.unwrap();
        assert_eq!(accounts.kept().removed, [(ines.id, true)]);
    });
}

#[test]
fn users_who_would_not_be_complete_are_not_added() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        accounts.kept().refuses = Some("SetPassword");
        assert!(matches!(users.add(&new("leo", NewPassword::Set(secret(NEW)))).await, Err(Error::Refused)));
        // The folder can be that of somebody who had the name before.
        assert_eq!(accounts.kept().removed, [(1002, false)]);
        let bad = new("leo", NewPassword::Set(secret("a\nb")));
        assert!(matches!(users.add(&bad).await, Err(Error::NotTaken(_))));
        accounts.kept().refuses = Some("SetAutomaticLogin");
        let by_itself = NewAccount { logs_in_by_itself: true, ..new("leo", NewPassword::AtLogin) };
        assert!(matches!(users.add(&by_itself).await, Err(Error::Refused)));
        assert_eq!(accounts.kept().removed, [(1002, false); 2]);
        assert_eq!(logins(&users.list().await.unwrap()), ["ana", "kyan"]);
    });
}

#[test]
fn users_who_are_complete_stay_when_they_cannot_be_read_back() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        accounts.kept().refuses = Some("Uid");
        assert!(matches!(users.add(&new("leo", NewPassword::AtLogin)).await, Err(Error::Unread)));
        assert!(accounts.kept().removed.is_empty());
        assert_eq!(logins(&users.list().await.unwrap()), ["ana", "kyan", "leo"]);
    });
}

/// The one administrator that is known to be there has to be another one, and one who cannot be read can be the last.
#[test]
fn users_are_all_known_before_an_administrator_goes() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        service.object_server().remove::<OneUser, _>(path(1000)).await.unwrap();
        assert_eq!(logins(&users.list().await.unwrap()), ["ana"]);
        for id in [1000, 1001] {
            assert!(users.remove(id, true).await.is_err());
            assert!(users.set_kind(id, AccountKind::Standard).await.is_err());
        }
        assert!(accounts.kept().removed.is_empty());
        assert_eq!(accounts.user(1000).kind, 1);
    });
}

#[test]
fn users_are_renamed_and_have_another_type() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        users.set_name(1001, "Ámbar Ruiz").await.unwrap();
        users.set_login(1001, "ambar").await.unwrap();
        assert!(matches!(users.set_name(1001, "a:b").await, Err(Error::Invalid(_))));
        assert!(matches!(users.set_login(1001, "../b").await, Err(Error::Invalid(_))));
        let ambar = accounts.user(1001);
        assert_eq!((&*ambar.login, &*ambar.name), ("ambar", "Ámbar Ruiz"));

        assert!(matches!(users.set_kind(1000, AccountKind::Standard).await, Err(Error::LastAdministrator)));
        users.set_kind(1001, AccountKind::Administrator).await.unwrap();
        users.set_kind(1000, AccountKind::Standard).await.unwrap();
        assert_eq!((accounts.user(1000).kind, accounts.user(1001).kind), (0, 1));
        users.set_logs_in_by_itself(1001, true).await.unwrap();
        assert!(accounts.user(1001).by_itself);
        accounts.kept().refuses = Some("SetRealName");
        assert!(matches!(users.set_name(1001, "b").await, Err(Error::Refused)));
    });
}

#[test]
fn users_who_are_needed_or_there_are_not_removed() {
    let (bus, accounts, logind) = (Bus::start(), Accounts::default(), Logind::default());
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let machine = logind.on(bus.address()).await;
        logind.opens(&machine, One::desktop("4", 1001, "ana")).await;
        let users = Users::new(&bus.connect().await);
        assert!(matches!(users.remove(1000, false).await, Err(Error::LastAdministrator)));
        assert!(matches!(users.remove(1001, false).await, Err(Error::LoggedIn)));
        logind.change("4", |one| one.state = "closing");
        users.remove(1001, false).await.unwrap();
        assert_eq!(accounts.kept().removed, [(1001, false)]);
    });
}

#[test]
fn users_are_not_removed_when_logind_goes_after_its_list() {
    let (bus, accounts, logind) = (Bus::start(), Accounts::default(), Logind::default());
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let machine = logind.on(bus.address()).await;
        logind.opens(&machine, One::desktop("4", 1001, "ana")).await;
        let here = bus.connect().await;
        logind.goes_after_the_list();
        assert!(matches!(Users::new(&here).remove(1001, true).await, Err(Error::System(_))));
        // Settings asks again with nothing that it knew before.
        for with_files in [true, false] {
            assert!(matches!(Users::new(&here).remove(1001, with_files).await, Err(Error::Missing(_))));
        }
        assert!(accounts.kept().removed.is_empty());
    });
}

#[test]
fn users_have_the_middle_of_a_picture() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    let folder = tempfile::tempdir().unwrap();
    let (wide, small, text) = (folder.path().join("wide"), folder.path().join("small"), folder.path().join("text"));
    // Red, green and blue beside each other, and only green is in the middle.
    let stripes = image::RgbImage::from_fn(1800, 600, |x, _| {
        image::Rgb([[255, 0, 0], [0, 255, 0], [0, 0, 255]][x as usize / 600])
    });
    stripes.save_with_format(&wide, image::ImageFormat::Png).unwrap();
    image::RgbImage::new(40, 60).save_with_format(&small, image::ImageFormat::Jpeg).unwrap();
    fs::write(&text, "no picture").unwrap();
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        users.set_avatar(1001, Some(&Avatar::from_file(&wide).unwrap())).await.unwrap();
        let user = accounts.user(1001);
        let kept = image::load_from_memory(&user.pixels).unwrap().into_rgb8();
        assert_eq!(kept.dimensions(), (480, 480));
        assert!(kept.pixels().all(|pixel| pixel.0 == [0, 255, 0]));
        assert!(user.pixels.len() < 1 << 20 && !Path::new(&user.picture).exists(), "the file is left behind");
        users.set_avatar(1001, None).await.unwrap();
        assert!(accounts.user(1001).picture.is_empty());
    });
    let small = image::load_from_memory(Avatar::from_file(&small).unwrap().png()).unwrap();
    assert_eq!((small.width(), small.height()), (40, 40), "it is not made larger");
    assert!(matches!(Avatar::from_file(&text), Err(Error::NoPicture(_))));
    assert!(matches!(Avatar::from_file(&folder.path().join("none")), Err(Error::System(_))));
}

/// Talks as `passwd` of shadow does with PAM's modules, and writes down what it was told.
fn passwd(folder: &Path) -> (Passwd, PathBuf) {
    let (program, told) = (folder.join("passwd"), folder.join("told"));
    let script = format!(
        r#"#!/bin/sh
told='{}'
ask() {{ printf '%s' "$1" >&2; IFS= read -r answer; printf '%s\n' "$answer" >>"$told"; }}
fail() {{ echo "passwd: Authentication token manipulation error" >&2; echo "passwd: password unchanged"; exit 10; }}
[ "$LC_ALL" = C ] || exit 3
echo "Changing password for kyan."
[ ! -e "$told.code" ] || {{ ask "One-time code: "; exit 0; }}
ask "Current password: "
[ "$answer" = '{OLD}' ] || {{ sleep 0.1; fail; }}
[ ! -e "$told.early" ] || {{ echo "You must wait longer to change your password." >&2; fail; }}
while :; do
    ask "New password: "
    first=$answer
    case $first in *88) break ;; esac
    echo "BAD PASSWORD: The password is too short" >&2
done
ask "Retype new password: "
[ "$answer" = "$first" ] || fail
echo "passwd: password updated successfully"
"#,
        told.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (Passwd::at(program), told)
}

#[test]
fn users_change_their_own_password_with_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    let (passwd, told) = passwd(folder.path());
    let heard = || {
        let text = fs::read_to_string(&told).unwrap_or_default();
        fs::remove_file(&told).ok();
        text.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    passwd.change(&secret(OLD), &secret(NEW)).unwrap();
    assert_eq!(heard(), [OLD, NEW, NEW]);
    assert!(matches!(passwd.change(&secret("wrong"), &secret(NEW)), Err(Error::WrongPassword)));
    assert_eq!(heard(), ["wrong"]);
    let short = passwd.change(&secret(OLD), &secret("abc"));
    assert!(matches!(&short, Err(Error::NotTaken(why)) if why == "The password is too short"), "{short:?}");
    assert_eq!(heard(), [OLD, "abc"]);
    assert!(matches!(passwd.change(&secret(OLD), &secret("a\nb")), Err(Error::NotTaken(_))));
    assert!(heard().is_empty());

    fs::write(folder.path().join("told.early"), "").unwrap();
    let early = passwd.change(&secret(OLD), &secret(NEW));
    assert!(matches!(&early, Err(Error::NotTaken(why)) if why.starts_with("You must wait")), "{early:?}");
    heard();
    fs::write(folder.path().join("told.code"), "").unwrap();
    assert!(matches!(passwd.change(&secret(OLD), &secret(NEW)), Err(Error::NotTaken(_))));
    assert!(heard().is_empty(), "no password is an answer to that");
    assert!(matches!(Passwd::at("/nowhere/passwd").change(&secret(OLD), &secret(NEW)), Err(Error::System(_))));
}

#[test]
fn users_get_a_password_from_an_administrator() {
    let (bus, accounts) = (Bus::start(), Accounts::default());
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        users.set_password(1001, &NewPassword::Set(secret(NEW))).await.unwrap();
        assert!(accounts.user(1001).hash.starts_with('$'));
        users.set_password(1001, &NewPassword::AtLogin).await.unwrap();
        assert_eq!(accounts.user(1001).mode, 1);
        accounts.kept().refuses = Some("SetPassword");
        assert!(matches!(users.set_password(1001, &NewPassword::Set(secret(NEW))).await, Err(Error::Refused)));
    });
}

/// All that anything in this process logs.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn users_never_find_a_password_in_a_log_or_a_debug_print() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false);
    subscriber.with_writer(move || writer.clone()).init();
    let (bus, accounts) = (Bus::start(), Accounts::default());
    let folder = tempfile::tempdir().unwrap();
    let (passwd, _) = passwd(folder.path());
    let mut printed = String::new();
    block_on(async {
        let _service = accounts.on(&bus, &TWO).await;
        let users = Users::new(&bus.connect().await);
        let leo = new("leo", NewPassword::Set(secret(NEW)));
        printed += &format!("{leo:?} {:#?} {:?}", leo.password, users.add(&leo).await);
        let given = NewPassword::Set(secret(NEW));
        printed += &format!("{:?}", users.set_password(1001, &given).await);
        accounts.kept().refuses = Some("SetPassword");
        printed += &format!("{:?}", users.set_password(1001, &given).await);
    });
    for (old, new) in [(OLD, NEW), (NEW, OLD), (OLD, "Harbour-7")] {
        printed += &format!("{:?}", passwd.change(&secret(old), &secret(new)));
    }
    let hash = accounts.user(1001).hash;
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("zbus"), "the log has what is sent on the bus");
    for told in [OLD, NEW, "Harbour-7", &*hash] {
        assert!(!log.contains(told) && !printed.contains(told));
        // As bytes in a list, which is how a message would be printed.
        let bytes = format!("{:?}", told.as_bytes());
        assert!(!log.contains(bytes.trim_matches(['[', ']'])));
    }
}

/// What brings login screens: systemd with our units, and GDM.
#[derive(Clone)]
struct Screens {
    logind: Logind,
    machine: Connection,
    running: Arc<Mutex<Vec<String>>>,
    /// What is started shows nothing.
    is_broken: Arc<AtomicBool>,
    asked: Arc<Mutex<Vec<String>>>,
}

type Unit = (String, String, String, String, String, String, OwnedObjectPath, u32, String, OwnedObjectPath);

#[interface(name = "org.freedesktop.systemd1.Manager")]
impl Screens {
    fn list_units_by_patterns(&self, states: Vec<String>, patterns: Vec<String>) -> Vec<Unit> {
        assert!(states.contains(&"active".into()) && patterns == ["dwerg-switch@*.service"]);
        let none = || String::new();
        let root = || OwnedObjectPath::from(ObjectPath::from_static_str_unchecked("/"));
        let of = |name: &String| {
            (name.clone(), none(), "loaded".into(), "active".into(), none(), none(), root(), 0, none(), root())
        };
        self.running.lock().unwrap().iter().map(of).collect()
    }

    async fn start_unit(&self, unit: String, mode: &str) -> OwnedObjectPath {
        assert!(self.logind.is_locked("2") && mode == "fail", "the session is locked before anybody else is let in");
        self.running.lock().unwrap().push(unit.clone());
        let count = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(unit);
            asked.len()
        };
        if !self.is_broken.load(Ordering::Relaxed) {
            self.logind.opens(&self.machine, One::greeter(["c7", "c8"][count - 1])).await;
        }
        ObjectPath::from_static_str_unchecked("/org/freedesktop/systemd1/job/1").into()
    }
}

struct Gdm(Screens);

#[interface(name = "org.gnome.DisplayManager.LocalDisplayFactory")]
impl Gdm {
    async fn create_transient_display(&self) -> OwnedObjectPath {
        assert!(self.0.logind.is_locked("2"));
        self.0.asked.lock().unwrap().push("gdm".into());
        self.0.logind.opens(&self.0.machine, One { service: "gdm-launch-environment", ..One::greeter("c9") }).await;
        ObjectPath::from_static_str_unchecked("/org/gnome/DisplayManager/Displays/1").into()
    }
}

/// Somebody who is logged in, with what their session was started by.
async fn logged_in(bus: &Bus, service: &'static str) -> (Screens, Connection, Sessions) {
    let logind = Logind::default();
    let machine = logind.on(bus.address()).await;
    logind.opens(&machine, One { service, ..One::desktop("2", 1000, "kyan") }).await;
    let screens =
        Screens { logind, machine, running: Arc::default(), is_broken: Arc::default(), asked: Arc::default() };
    let builder = bus.builder().serve_at("/org/freedesktop/systemd1", screens.clone()).unwrap();
    let builder = builder.serve_at("/org/gnome/DisplayManager/LocalDisplayFactory", Gdm(screens.clone())).unwrap();
    let builder = builder.name("org.freedesktop.systemd1").unwrap().name("org.gnome.DisplayManager").unwrap();
    let served = builder.build().await.unwrap();
    let sessions = Sessions::new(&bus.connect().await);
    (screens, served, sessions)
}

#[test]
fn users_switch_without_a_logout_and_come_back_to_what_was_open() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "dwerg-login").await;
        let logind = &screens.logind;
        assert!(sessions.can_switch_user("2").await.unwrap());
        assert!(!logind.is_locked("2") && logind.take().is_empty(), "nothing happens by the question");
        sessions.switch_user("2").await.unwrap();
        assert_eq!(*screens.asked.lock().unwrap(), ["dwerg-switch@1.service"]);
        assert_eq!((logind.take(), logind.seen()), (vec!["lock 2".into()], "c7"));

        // Another one logs in there, whose login screen goes as the session comes.
        logind.change("c7", |one| one.state = "closing");
        logind.opens(&screens.machine, One::desktop("8", 1001, "ana")).await;
        let open = sessions.open().await.unwrap();
        let of = |login: &str| open.iter().find(|session| session.login == login).unwrap().clone();
        assert_eq!((open.len(), of("kyan").is_locked, of("kyan").is_seen, of("ana").is_seen), (2, true, false, true));

        // The second unit runs that session, so the next login screen is another one.
        logind.change("2", |one| one.is_locked = true);
        sessions.return_to(&of("kyan")).await.unwrap();
        assert_eq!((logind.take(), logind.seen()), (vec!["activate 2".into()], "2"));
        assert_eq!(sessions.open().await.unwrap().len(), 2, "no session was started for somebody who has one");
        logind.change("2", |one| one.is_locked = false);
        sessions.switch_user("2").await.unwrap();
        assert_eq!(*screens.asked.lock().unwrap(), ["dwerg-switch@1.service", "dwerg-switch@2.service"]);
    });
}

#[test]
fn users_switch_to_a_login_screen_that_is_there_already() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "dwerg-login").await;
        let logind = &screens.logind;
        logind.opens(&screens.machine, One::greeter("c3")).await;
        assert!(!sessions.go_to_another_login_screen("c3").await.unwrap());
        assert!(logind.take().is_empty());
        logind.opens(&screens.machine, One::desktop("5", 1001, "ana")).await;
        assert!(sessions.go_to_another_login_screen("5").await.unwrap());
        assert_eq!((logind.take(), logind.seen()), (vec!["activate c3".into()], "c3"));
        sessions.switch_user("2").await.unwrap();
        assert_eq!((logind.take(), logind.seen()), (vec!["lock 2".into(), "activate c3".into()], "c3"));
        assert!(screens.asked.lock().unwrap().is_empty());

        // The session of a second user ends while the first is at work, and theirs is one login screen too many.
        logind.opens(&screens.machine, One::greeter("c7")).await;
        let open = sessions.open().await.unwrap();
        sessions.return_to(open.iter().find(|session| session.login == "kyan").unwrap()).await.unwrap();
        logind.take();
        assert!(sessions.go_to_another_login_screen("c7").await.unwrap());
        assert_eq!((logind.take(), logind.seen()), (vec![], "2"));
    });
}

#[test]
fn users_get_the_displays_back_from_a_login_screen_that_took_them() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "dwerg-login").await;
        let logind = &screens.logind;
        assert!(!sessions.give_back().await.unwrap(), "it is seen");
        logind.opens(&screens.machine, One::greeter("c7")).await;
        assert_eq!(logind.seen(), "c7");
        assert!(sessions.give_back().await.unwrap());
        assert_eq!((logind.take(), logind.seen()), (vec!["lock 2".into(), "activate 2".into()], "2"));

        // This one was asked for.
        logind.opens(&screens.machine, One::greeter("c8")).await;
        assert!(!sessions.give_back().await.unwrap());
        assert_eq!((logind.take(), logind.seen()), (vec![], "c8"));

        logind.change("2", |one| (one.is_locked, one.locks) = (false, false));
        assert!(matches!(sessions.give_back().await, Err(Error::NotLocked)));
        assert_eq!((logind.take(), logind.seen()), (vec!["lock 2".into()], "c8"), "it is seen without its lock");
    });
}

#[test]
fn users_who_came_by_gdm_switch_by_gdm() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "gdm-password").await;
        sessions.switch_user("2").await.unwrap();
        assert_eq!((&**screens.asked.lock().unwrap(), screens.logind.seen()), (&["gdm".to_owned()][..], "c9"));
    });
}

#[test]
fn users_are_not_offered_a_switch_by_a_gdm_that_has_ended() {
    let bus = Bus::start();
    block_on(async {
        let (screens, served, sessions) = logged_in(&bus, "gdm-password").await;
        assert!(sessions.can_switch_user("2").await.unwrap());
        served.release_name("org.gnome.DisplayManager").await.unwrap();
        assert!(!sessions.can_switch_user("2").await.unwrap());
        assert!(matches!(sessions.switch_user("2").await, Err(Error::NoLoginScreen)));
        assert!(screens.logind.take().is_empty(), "it is not locked for nothing");
    });
}

/// The menu and Settings can both ask for it, and somebody can press twice.
#[test]
fn users_who_ask_twice_get_one_login_screen() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "dwerg-login").await;
        let (one, other) = futures_lite::future::zip(sessions.switch_user("2"), sessions.switch_user("2")).await;
        one.unwrap();
        other.unwrap();
        assert_eq!(*screens.asked.lock().unwrap(), ["dwerg-switch@1.service"]);
        assert_eq!(
            (screens.logind.take(), screens.logind.seen()),
            (vec!["lock 2".into(), "lock 2".into(), "activate c7".into()], "c7")
        );
    });
}

/// systemd has begun with it, and that is all that its answer says.
#[test]
fn users_hear_of_a_login_screen_that_does_not_come() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "dwerg-login").await;
        screens.is_broken.store(true, Ordering::Relaxed);
        assert!(matches!(sessions.switch_user("2").await, Err(Error::NotSeen)));
        assert_eq!((screens.logind.seen(), screens.asked.lock().unwrap().len()), ("2", 1));
    });
}

#[test]
fn users_whose_session_is_not_read_are_not_taken_for_logged_out() {
    let (bus, logind) = (Bus::start(), Logind::default());
    block_on(async {
        let machine = logind.on(bus.address()).await;
        logind.opens(&machine, One::desktop("4", 1000, "kyan")).await;
        let sessions = Sessions::new(&bus.connect().await);
        logind.only_lists(&machine, One::desktop("5", 1001, "ana"), true).await;
        assert_eq!(sessions.open().await.unwrap().len(), 1, "one that has gone is no mistake");
        logind.only_lists(&machine, One::desktop("6", 1001, "ana"), false).await;
        assert!(matches!(sessions.open().await, Err(Error::Bus(_))));
    });
}

#[test]
fn users_stay_where_they_are_when_they_cannot_switch() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "sddm").await;
        let logind = &screens.logind;
        assert!(!sessions.can_switch_user("2").await.unwrap());
        assert!(matches!(sessions.switch_user("2").await, Err(Error::NoLoginScreen)));
        assert!(logind.take().is_empty(), "it is not locked for nothing");
        logind.change("2", |one| one.service = "dwerg-login");
        let all: Vec<_> = (1..=4).map(|number| format!("dwerg-switch@{number}.service")).collect();
        *screens.running.lock().unwrap() = all;
        assert!(matches!(sessions.switch_user("2").await, Err(Error::NoLoginScreen)));
        screens.running.lock().unwrap().clear();
        // One that does not lock would leave the desktop to whoever comes next.
        logind.change("2", |one| one.locks = false);
        assert!(matches!(sessions.switch_user("2").await, Err(Error::NotLocked)));
        assert_eq!((logind.seen(), screens.asked.lock().unwrap().len()), ("2", 0));
    });
}

/// A login screen that comes in the background takes the displays from nobody.
#[test]
fn users_are_left_alone_by_a_login_screen_that_nobody_asked_for() {
    let bus = Bus::start();
    block_on(async {
        let (screens, _served, sessions) = logged_in(&bus, "dwerg-login").await;
        let logind = &screens.logind;
        logind.opens(&screens.machine, One { kind: "tty", ..One::desktop("5", 1001, "ana") }).await;
        let greeter = async {
            async_io::Timer::after(std::time::Duration::from_millis(100)).await;
            logind.opens(&screens.machine, One::greeter("6")).await;
        };
        let waits = async {
            sessions.wait_until_none_is_seen().await.unwrap();
            assert_eq!(logind.seen(), "6");
        };
        futures_lite::future::zip(waits, greeter).await;
        sessions.wait_until_none_is_seen().await.unwrap();
    });
}
