//! Tells the user of a volume that is almost full, by the limits that GNOME has.

use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs, io,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::{Connection, proxy, zvariant::Value};

use super::folder::{Folder, Identity, Top};

/// A volume is almost full when less than this share of it is free, and less than this in bytes.
const SHARE: f64 = 0.05;
const FREE: u64 = 1 << 30;
/// It is not any more once there is this much more than that. Nobody is told twice of a file that comes and goes.
const ROOM: f64 = 1.1;
/// The user hears of it again when so much more of it is gone, and not before this time.
const FURTHER: f64 = 0.01;
const PAUSE: Duration = Duration::from_secs(10 * 60);
/// How often all of them are looked at. The kernel tells nobody.
const LOOK: Duration = Duration::from_secs(60);
/// One that is smaller is made for something, and being full is how it is meant.
const TINY: u64 = 1 << 30;

/// Where the system has its own, which the user has nothing to delete in.
const SYSTEMS: [&str; 10] = ["/boot", "/efi", "/usr", "/var", "/nix", "/run", "/tmp", "/etc", "/opt", "/snap"];

/// A disk or a part of one, with every place it is seen at.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Volume {
    source: String,
    places: Vec<PathBuf>,
    /// The kernel's numbers of all its mounts, also of those in the system's folders.
    mounts: Vec<u64>,
}

#[derive(Clone, Copy, Debug)]
struct Space {
    total: u64,
    free: u64,
}

impl Space {
    fn of(place: &Path) -> Option<Self> {
        let known = rustix::fs::statvfs(place).ok()?;
        let bytes = |blocks: u64| blocks.saturating_mul(known.f_frsize);
        Some(Self { total: bytes(known.f_blocks), free: bytes(known.f_bavail) })
    }

    fn share(self) -> f64 {
        self.free as f64 / self.total.max(1) as f64
    }
}

/// The volumes that the user can write to, from the kernel's list of what is mounted.
fn volumes(mounts: &str) -> Vec<Volume> {
    let mut all = Vec::<Volume>::new();
    for line in mounts.lines() {
        let Some((before, after)) = line.split_once(" - ") else { continue };
        let (before, after) = (before.split(' ').collect::<Vec<_>>(), after.splitn(3, ' ').collect::<Vec<_>>());
        let (&[mount, _, _, _, place, options, ..], &[kind, source, of_all]) = (&before[..], &after[..]) else {
            continue;
        };
        let may_write = |options: &str| options.split(',').any(|option| option == "rw");
        if !(source.starts_with("/dev/") || kind == "zfs") || !may_write(options) || !may_write(of_all) {
            continue;
        }
        let Ok(mount) = mount.parse() else { continue };
        let (source, place) = (plain(source).to_string_lossy().into_owned(), plain(place));
        let at = all.iter().position(|volume| volume.source == source).unwrap_or_else(|| {
            all.push(Volume { source, places: Vec::new(), mounts: Vec::new() });
            all.len() - 1
        });
        all[at].mounts.push(mount);
        if !is_the_systems(&place) {
            all[at].places.push(place);
        }
    }
    all.retain(|volume| !volume.places.is_empty());
    all
}

fn is_the_systems(place: &Path) -> bool {
    SYSTEMS.iter().any(|folder| place.starts_with(folder)) && !place.starts_with("/run/media")
}

/// A space in a name is `\040` there.
fn plain(text: &str) -> PathBuf {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let code = after.get(..3).filter(|_| *first == b'\\');
        let code = code.and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 8).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    OsString::from_vec(bytes).into()
}

/// What the user was told of a volume.
#[derive(Clone, Debug)]
struct Told {
    share: f64,
    at: Instant,
    /// The notification, while it can be seen.
    number: Option<u32>,
    /// The trash folders that this asks about, while it does. Another disk can have the same name a moment later, and the
    /// same disk one more place.
    asked: Vec<Identity>,
}

#[derive(Debug, PartialEq, Eq)]
enum Say {
    Nothing,
    /// It is almost full, in place of what was said before.
    Full(Option<u32>),
    /// There is room again, so this has nothing to say any more.
    Room(Option<u32>),
}

#[derive(Default)]
struct Watcher {
    told: BTreeMap<String, Told>,
}

impl Watcher {
    fn look(&mut self, source: &str, space: Space, now: Instant) -> Say {
        if space.total < TINY {
            return Say::Nothing;
        }
        let share = space.share();
        let told = self.told.get(source).cloned();
        let Some(told) = told else {
            if share > SHARE || space.free >= FREE {
                return Say::Nothing;
            }
            self.told.insert(source.to_owned(), Told { share, at: now, number: None, asked: Vec::new() });
            return Say::Full(None);
        };
        if share > SHARE * ROOM || space.free as f64 >= FREE as f64 * ROOM {
            self.told.remove(source);
            return Say::Room(told.number);
        }
        if told.share - share < FURTHER || now.duration_since(told.at) < PAUSE {
            return Say::Nothing;
        }
        let number = told.number;
        self.told.insert(source.to_owned(), Told { share, at: now, ..told });
        Say::Full(number)
    }

    fn said(&mut self, source: &str, number: u32, asked: Vec<Identity>) {
        if let Some(told) = self.told.get_mut(source) {
            (told.number, told.asked) = (Some(number), asked);
        }
    }

    fn closed(&mut self, number: u32) {
        self.told.values_mut().filter(|told| told.number == Some(number)).for_each(|told| told.number = None);
    }
}

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments, reason = "the interface has them")]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        title: &str,
        text: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        for_ms: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, number: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn action_invoked(&self, number: u32, action: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    fn activation_token(&self, number: u32, token: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_closed(&self, number: u32, why: u32) -> zbus::Result<()>;
}

const EMPTY: &str = "empty-trash";
const EXAMINE: &str = "examine";
const DELETE: &str = "delete-trash";

/// What the user is told and can do.
struct Words {
    title: String,
    text: String,
    actions: Vec<&'static str>,
}

fn full(name: Option<&str>, free: u64, has_trash: bool) -> Words {
    let title = name.map_or_else(|| "Your disk is almost full".into(), |name| format!("“{name}” is almost full"));
    let mut actions = vec![EXAMINE, "Examine"];
    if has_trash {
        actions.splice(0..0, [EMPTY, "Empty Trash"]);
    }
    Words { title, text: format!("{} left. Apps can fail to save when there is none.", size(free)), actions }
}

fn on(name: Option<&str>) -> String {
    name.map_or_else(|| "your disk".into(), |name| format!("“{name}”"))
}

/// With the place, since two disks can have one name.
fn asks(name: Option<&str>, place: &Path) -> Words {
    let place = place.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Words {
        title: format!("Empty the trash on {}?", on(name)),
        text: format!("Everything in the trash on the disk at {place} is deleted for good."),
        actions: vec![DELETE, "Empty Trash"],
    }
}

fn stays(name: Option<&str>) -> Words {
    Words {
        title: format!("Not everything in the trash on {} was deleted", on(name)),
        text: "What is left is still in the trash.".into(),
        actions: Vec::new(),
    }
}

fn is_another(name: Option<&str>) -> Words {
    Words {
        title: format!("The trash on {} was not emptied", on(name)),
        text: "It is not the one you were asked about any more.".into(),
        actions: Vec::new(),
    }
}

/// As file managers write it.
fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} kB", bytes / 1000),
        1_000_000..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

impl Volume {
    /// Nothing for the disk that the system is on.
    fn name(&self) -> Option<&str> {
        if self.places.iter().any(|place| place == Path::new("/")) {
            return None;
        }
        self.places.first()?.file_name()?.to_str()
    }

    /// The trash folders of the user on it. `mounts` is the kernel's list, and `data` the folder that the trash at home is
    /// in. One that can not be told from every other is left out.
    ///
    /// The list is read when all are open: a mount that something is open in keeps its number, and its disk that name.
    fn trash(&self, mounts: &Path, data: Option<&Path>, user: u32) -> Vec<(Identity, Folder)> {
        let tops: Vec<_> = self.places.iter().filter_map(|place| Top::open(place).ok()).collect();
        let own = format!(".Trash-{user}");
        let on_volume = tops.iter().flat_map(|top| [top.in_shared_trash(user), top.inside(&own)]);
        let at_home = data.map(|data| Top::open(data)?.inside("Trash"));
        let all: Vec<_> = on_volume.chain(at_home).flatten().collect();
        let now = volumes(&fs::read_to_string(mounts).unwrap_or_default());
        let now = now.into_iter().find(|volume| volume.source == self.source).map_or_else(Vec::new, |now| now.mounts);
        let on_it = all.into_iter().filter(|folder| folder.mount().is_ok_and(|mount| now.contains(&mount)));
        on_it.filter_map(|folder| Some((folder.identity().ok()?, folder))).collect()
    }
}

fn has_something(trash: &Folder) -> bool {
    trash.inside("files".as_ref()).is_ok_and(|files| files.names().is_ok_and(|names| !names.is_empty()))
}

/// Deletes what is in a trash folder, each with its own note of where it was. What stays keeps that, and a note without
/// anything is left alone: a program writes it before it moves the file. It gives the first reason for what stays.
fn empty(trash: &Folder) -> io::Result<()> {
    let files = match trash.inside("files".as_ref()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        files => files?,
    };
    let notes = trash.inside("info".as_ref());
    let mut done = Ok(());
    for name in files.names()? {
        let deleted = files.delete(&name);
        // Somebody else has deleted or restored it, and sees to its note.
        if deleted.is_err() && files.about(&name).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
            continue;
        }
        if let (Ok(()), Ok(notes)) = (&deleted, &notes) {
            let mut note = name;
            note.push(".trashinfo");
            notes.delete_file(&note).ok();
        }
        done = done.and(deleted);
    }
    done?;
    trash.delete_file("directorysizes".as_ref()).ok();
    Ok(())
}

/// Opens whatever shows what a folder has in it, in a unit of its own as every app.
fn examine(place: &Path, token: Option<&str>) {
    let program = |name: &str| {
        let folders = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&folders).any(|folder| folder.join(name).is_file())
    };
    let (id, command): (_, &[&str]) = if program("trove") {
        ("dev.formalsnake.trove", &["trove", "--usage"])
    } else if program("baobab") {
        ("org.gnome.baobab", &["baobab"])
    } else {
        ("org.freedesktop.FileManager", &["xdg-open"])
    };
    let mut run = Command::new("systemd-run");
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    run.args(["--user", "--quiet", "--collect", "--slice=app.slice"])
        .arg(format!("--unit=app-dwerg-{id}@{when:x}.service"));
    run.args(token.map(|token| format!("--setenv=XDG_ACTIVATION_TOKEN={token}")));
    match run.arg("--").args(command).arg(place).status() {
        Ok(status) if status.success() => {}
        failed => tracing::warn!("nothing shows what is on the disk: {failed:?}"),
    }
}

/// Watches for as long as the process is there. Without a bus it looks again with the next volume that fills up.
pub fn watch(mounts: &Path) {
    async_io::block_on(async {
        loop {
            let watched = async {
                watch_on(mounts, |name| std::env::var_os(name), &Connection::session().await?, Space::of, LOOK).await
            };
            if let Err(error) = watched.await {
                tracing::warn!("nobody hears of a full disk for now: {error}");
            }
            Timer::after(LOOK).await;
        }
    });
}

enum Next {
    Look,
    Did(u32, String),
    Token(u32, String),
    Closed(u32),
}

async fn watch_on(
    mounts: &Path,
    set: impl Fn(&str) -> Option<OsString>,
    bus: &Connection,
    space: impl Fn(&Path) -> Option<Space>,
    every: Duration,
) -> zbus::Result<()> {
    let mut watcher = Watcher::default();
    let user = rustix::process::getuid().as_raw();
    // As it is set. Where that leads is looked at each time, and nowhere when a link is on the way.
    let data = data_folder(set);
    let trash = |volume: &Volume| volume.trash(mounts, data.as_deref(), user);
    let notices = NotificationsProxy::new(bus).await?;
    let gone = || zbus::Error::InputOutput(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into());
    let mut actions = notices.receive_action_invoked().await?;
    let mut tokens = notices.receive_activation_token().await?;
    let mut closes = notices.receive_notification_closed().await?;
    let (mut at, mut token) = (Instant::now(), None);
    loop {
        let look = async {
            Timer::at(at).await;
            Ok(Next::Look)
        };
        let acts = async {
            let action = actions.next().await.ok_or_else(gone)?;
            let args = action.args()?;
            Ok(Next::Did(*args.number(), (*args.action()).to_owned()))
        };
        let gets = async {
            let token = tokens.next().await.ok_or_else(gone)?;
            let args = token.args()?;
            Ok(Next::Token(*args.number(), (*args.token()).to_owned()))
        };
        let ends = async { Ok(Next::Closed(*closes.next().await.ok_or_else(gone)?.args()?.number())) };
        // The token comes before what was done with it, and the end after.
        let next: zbus::Result<Next> = future::or(future::or(gets, acts), future::or(ends, look)).await;
        let next = next?;
        let all = volumes(&fs::read_to_string(mounts).unwrap_or_default());
        let of = |watcher: &Watcher, number| {
            let (source, told) = watcher.told.iter().find(|(_, told)| told.number == Some(number))?;
            Some((all.iter().find(|volume| volume.source == *source)?, told.asked.clone()))
        };
        let show = async |volume: &Volume, before: Option<u32>, words: Words| {
            let hints = HashMap::from([("urgency", Value::from(2_u8)), ("desktop-entry", "org.dwerg.Session".into())]);
            let Words { title, text, actions } = words;
            let icon = "drive-harddisk-symbolic";
            let number = notices.notify("Dwerg", before.unwrap_or(0), icon, &title, &text, &actions, hints, 0).await;
            number
                .map_err(|error| tracing::warn!("“{}” is almost full, and nobody hears it: {error}", volume.source))
                .ok()
        };
        match next {
            Next::Look => {
                at = Instant::now() + every;
                for volume in &all {
                    let Some(space) = volume.places.first().and_then(|place| space(place)) else { continue };
                    match watcher.look(&volume.source, space, Instant::now()) {
                        Say::Nothing => {}
                        Say::Full(before) => {
                            let has_trash = trash(volume).iter().any(|(_, trash)| has_something(trash));
                            let words = full(volume.name(), space.free, has_trash);
                            match show(volume, before, words).await {
                                Some(number) => watcher.said(&volume.source, number, Vec::new()),
                                // It is tried again with the next look.
                                None => drop(watcher.told.remove(&volume.source)),
                            }
                        }
                        Say::Room(before) => {
                            if let Some(number) = before {
                                notices.close_notification(number).await.ok();
                            }
                        }
                    }
                }
                watcher.told.retain(|source, _| all.iter().any(|volume| volume.source == *source));
            }
            Next::Token(number, its) => token = Some((number, its)),
            Next::Closed(number) => watcher.closed(number),
            Next::Did(number, action) => {
                let Some((volume, asked)) = of(&watcher, number) else { continue };
                match &*action {
                    EXAMINE => {
                        let token = token.take().filter(|(of, _)| *of == number).map(|(_, token)| token);
                        volume.places.first().into_iter().for_each(|place| examine(place, token.as_deref()));
                    }
                    EMPTY => {
                        let about = trash(volume).into_iter().map(|(identity, _)| identity).collect();
                        let Some(place) = volume.places.first() else { continue };
                        // The other one is closed by the answer to it.
                        if let Some(number) = show(volume, None, asks(volume.name(), place)).await {
                            watcher.said(&volume.source, number, about);
                        }
                    }
                    DELETE => {
                        let mut all = trash(volume);
                        all.retain(|(identity, _)| asked.contains(identity));
                        let failed: Vec<_> = all.iter().filter_map(|(_, trash)| empty(trash).err()).collect();
                        failed
                            .iter()
                            .for_each(|error| tracing::warn!("something stays in the trash: {}", error.kind()));
                        if all.is_empty() {
                            // The disk that is there now is told of by itself.
                            watcher.told.remove(&volume.source);
                            show(volume, None, is_another(volume.name())).await;
                        } else if !failed.is_empty() {
                            show(volume, None, stays(volume.name())).await;
                        }
                        // Says so when there is room, and nothing when there is not.
                        at = Instant::now();
                    }
                    _ => {}
                }
            }
        }
    }
}

fn data_folder(set: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name| set(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    set("XDG_DATA_HOME").or_else(|| Some(set("HOME")?.join(".local/share")))
}

#[cfg(test)]
#[path = "disk/tests.rs"]
mod tests;
