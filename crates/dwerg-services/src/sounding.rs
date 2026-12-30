//! Which apps play or record, for `dwerg-session housekeeping`, which leaves those alone. An app is known by the systemd
//! unit of the process that a stream says it is from.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::{
    Connection,
    fdo::{self, DBusProxy},
    proxy::MethodFlags,
};

use crate::bus;

const NAME: &str = "org.dwerg.Housekeeping";
const PATH: &str = "/org/dwerg/Housekeeping";

/// Before it begins again on a bus that has ended. After these it is over.
const AGAIN: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(5), Duration::from_secs(30)];

/// The numbers of the processes that a sound is from, or none for a stream that does not say.
pub type From = BTreeSet<Option<u32>>;

/// Says from which processes a sound is.
pub struct Sounding(Sender<From>);

/// The other end of it.
pub struct Heard(Receiver<From>);

impl Sounding {
    /// Both ends.
    pub fn new() -> (Self, Heard) {
        let (tell, hear) = async_channel::unbounded();
        (Self(tell), Heard(hear))
    }

    /// It is from these now.
    pub fn set(&self, from: From) {
        self.0.try_send(from).ok();
    }
}

/// Tells whoever keeps house, for as long as [`Sounding`] is there. Nothing is told before the first word of it.
///
/// The user's bus is there before the shell and as long as the session, so without one it is over at once. Whoever keeps
/// house can come at any time: the bus says so.
pub async fn tell(heard: Heard) {
    let mut last = None;
    for wait in AGAIN {
        let bus = match bus::session().await {
            Ok(bus) => bus,
            Err(error) => return tracing::debug!("nobody hears which apps play: {}", bus::name_of(&error)),
        };
        match tell_on(&bus, Path::new("/proc"), &heard, &mut last).await {
            Ok(()) => return,
            Err(error) => tracing::debug!("nobody hears which apps play for now: {}", bus::name_of(&error)),
        }
        Timer::after(wait).await;
    }
}

enum Next {
    From(From),
    Owner(bool),
    Closed,
}

/// The same on one bus, until that ends.
pub async fn tell_on(bus: &Connection, proc: &Path, heard: &Heard, last: &mut Option<From>) -> zbus::Result<()> {
    let names = DBusProxy::new(bus).await?;
    let mut owners = names.receive_name_owner_changed_with_args(&[(0, NAME)]).await?;
    let mut is_there = match names.get_name_owner(NAME.try_into()?).await {
        Ok(_) => true,
        Err(fdo::Error::NameHasNoOwner(_)) => false,
        Err(error) => return Err(error.into()),
    };
    loop {
        if let Some(from) = last.as_ref().filter(|_| is_there) {
            let service = zbus::Proxy::new(bus, NAME, PATH, NAME).await?;
            let flags = MethodFlags::NoReplyExpected | MethodFlags::NoAutoStart;
            service.call_with_flags::<_, _, ()>("Sounds", flags, &units(proc, from)).await?;
        }
        let from = async {
            let Ok(mut from) = heard.0.recv().await else { return Ok(Next::Closed) };
            while let Ok(next) = heard.0.try_recv() {
                from = next;
            }
            Ok(Next::From(from))
        };
        let owner = async {
            let gone = || zbus::Error::InputOutput(io::Error::from(io::ErrorKind::BrokenPipe).into());
            Ok::<_, zbus::Error>(Next::Owner(owners.next().await.ok_or_else(gone)?.args()?.new_owner().is_some()))
        };
        match future::or(from, owner).await? {
            Next::From(from) => *last = Some(from),
            Next::Owner(there) => is_there = there,
            Next::Closed => return Ok(()),
        }
    }
}

/// The units of these processes, and whether every one of them was found.
///
/// What is in a sandbox says the number that it has in there, which another process has out here. So a number stands for all
/// that have it anywhere, and one app too many is left alone.
fn units(proc: &Path, from: &From) -> (Vec<String>, bool) {
    let wanted: BTreeSet<u32> = from.iter().flatten().copied().collect();
    let (mut units, mut found) = (BTreeSet::new(), BTreeSet::new());
    if !wanted.is_empty() {
        for process in processes(proc) {
            let status = fs::read_to_string(process.join("status")).unwrap_or_default();
            let numbers = status.lines().find_map(|line| line.strip_prefix("NSpid:")).unwrap_or_default();
            let numbers = numbers.split_ascii_whitespace().filter_map(|number| number.parse().ok());
            let its: Vec<u32> = numbers.filter(|number| wanted.contains(number)).collect();
            if !its.is_empty() {
                units.extend(unit(&process));
                found.extend(its);
            }
        }
    }
    (units.into_iter().collect(), !from.contains(&None) && found == wanted)
}

fn processes(proc: &Path) -> impl Iterator<Item = PathBuf> {
    let is_one = |path: &PathBuf| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
    };
    fs::read_dir(proc).into_iter().flatten().flatten().map(|entry| entry.path()).filter(is_one)
}

fn unit(process: &Path) -> Option<String> {
    let groups = fs::read_to_string(process.join("cgroup")).ok()?;
    let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
    // Not those of the machine, which are not the user's to change.
    let (_, path) = path.split_once("/user@")?;
    let mut units = path.rsplit('/').filter(|name| name.ends_with(".service") || name.ends_with(".scope"));
    units.next().map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANAGER: &str = "0::/user.slice/user-1000.slice/user@1000.service";

    fn process(proc: &Path, number: u32, inside: &str, group: &str) {
        let folder = proc.join(number.to_string());
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("status"), format!("Name:\ta\nNSpid:\t{number}{inside}\nVmPeak:\t1 kB\n")).unwrap();
        fs::write(folder.join("cgroup"), group.to_owned() + "\n").unwrap();
    }

    #[test]
    fn a_stream_is_of_the_unit_of_its_process_also_from_inside_a_sandbox() {
        let proc = tempfile::tempdir().unwrap();
        let proc = proc.path();
        let (music, call) = ("app-dwerg-org.example.Music@1.service", "app-flatpak-org.example.Call-70.scope");
        process(proc, 40, "", &format!("{MANAGER}/app.slice/{music}"));
        process(proc, 90, "\t3", &format!("{MANAGER}/app.slice/{call}"));
        process(proc, 3, "", "0::/system.slice/other.service");
        fs::create_dir(proc.join("sys")).unwrap();
        let of = |from: &[Option<u32>]| units(proc, &from.iter().copied().collect());
        assert_eq!(of(&[]), (vec![], true));
        assert_eq!(of(&[Some(40)]), (vec![music.into()], true));
        assert_eq!(of(&[Some(40), Some(3)]), (vec![music.into(), call.into()], true));
        assert_eq!(of(&[Some(40), None]), (vec![music.into()], false), "one that does not say who it is");
        assert_eq!(of(&[Some(41)]), (vec![], false), "one that is not there");
        process(proc, 41, "", "0::/user.slice/user-1000.slice/session-2.scope");
        assert_eq!(of(&[Some(41)]), (vec![], true), "one that is no app");
    }
}
