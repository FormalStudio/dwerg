//! The firmware of the machine and of what is plugged into it. fwupd knows which part has a newer one and writes it, and
//! whoever asks for that fetches the file.

use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Seek, Write},
    time::Duration,
};

use fs_dbus::{Props, prop};
use futures_lite::{
    StreamExt,
    future::{or, yield_now},
};
use rustix::fs::{MemfdFlags, memfd_create};
use sha2::{Digest, Sha256};
use zbus::{
    Connection, MatchRule, MessageStream, Proxy,
    message::Type,
    proxy::{CacheProperties, MethodFlags},
    zvariant::{Fd, OwnedValue, Value},
};

use crate::bus;

const FWUPD: &str = "org.freedesktop.fwupd";

const UPDATABLE: u64 = 1 << 1;
const REQUIRE_AC: u64 = 1 << 3;
const SUPPORTED: u64 = 1 << 5;
const NEEDS_REBOOT: u64 = 1 << 8;
const NEEDS_SHUTDOWN: u64 = 1 << 17;

/// What fwupd has written and the next start puts to use.
const WAITS_FOR_START: u32 = 4;

/// More than any firmware has.
const LARGEST: u64 = 2 << 30;

/// How long nothing comes from the server before that counts as gone.
const PATIENCE: Duration = Duration::from_secs(30);

/// Why firmware was not found or not installed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The machine has no fwupd.
    #[error("firmware updates are not set up on this computer")]
    Missing,
    /// The user did not give a password, or may not.
    #[error("not authorized to change firmware")]
    Refused,
    /// It needs the charger, or more in the battery.
    #[error("connect the power supply first")]
    Power,
    /// The file could not be fetched.
    #[error("the firmware could not be downloaded: {0}")]
    Offline(String),
    /// What was fetched is not what the vendor has made.
    #[error("the file is not the one that the vendor has made")]
    Invalid,
    /// This machine could not keep the file, or read one that it has.
    #[error("the firmware could not be stored: {0}")]
    Storage(String),
    /// In fwupd's words.
    #[error("{0}")]
    Failed(String),
}

impl From<zbus::Error> for Error {
    fn from(error: zbus::Error) -> Self {
        let zbus::Error::MethodError(name, said, _) = &error else { return Self::Failed(bus::name_of(&error)) };
        match name.rsplit('.').next().unwrap_or_default() {
            "ServiceUnknown" | "NameHasNoOwner" | "SpawnFailed" => Self::Missing,
            "PermissionDenied" | "AuthFailed" | "AccessDenied" | "AuthExpired" => Self::Refused,
            "AcPowerRequired" | "BatteryLevelTooLow" => Self::Power,
            _ => Self::Failed(said.clone().unwrap_or_else(|| name.to_string())),
        }
    }
}

/// Newer firmware for a part of the machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Firmware {
    /// fwupd's name for the part.
    pub device: String,
    /// What it is.
    pub name: String,
    /// Who made it.
    pub vendor: String,
    /// The version that it has.
    pub from: String,
    /// The one that there is.
    pub to: String,
    /// What is new, as the vendor has it, with the marks of AppStream.
    pub about: String,
    /// How much is downloaded, in bytes.
    pub size: u64,
    /// Whether the machine has to be plugged in for it.
    pub needs_power: bool,
    places: Vec<String>,
    checksums: Vec<String>,
}

/// What happens to a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The file is fetched.
    Downloading,
    /// The user is asked for a password, by the polkit agent of the session.
    Authorizing,
    /// It is looked at.
    Preparing,
    /// It is written. The machine must stay on.
    Writing,
    /// The part starts again.
    Restarting,
    /// Whether it went well is looked at.
    Verifying,
}

/// How far it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// What happens.
    pub phase: Phase,
    /// How much of that is done, from 0 to 1, where it is known.
    pub done: Option<f64>,
}

/// Everything that fwupd says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct All {
    pub(super) updates: Vec<Firmware>,
    /// Something was written that the next start puts to use.
    pub(super) restart: bool,
}

async fn fwupd(system: &Connection) -> zbus::Result<Proxy<'static>> {
    let daemon = zbus::proxy::Builder::new(system).destination(FWUPD)?.path("/")?.interface(FWUPD)?;
    daemon.cache_properties(CacheProperties::No).build().await
}

/// Whether the machine has fwupd, which the bus starts for the first question.
pub(super) async fn is_there(system: &Connection) -> bool {
    let asked = async { fwupd(system).await?.get_property::<String>("DaemonVersion").await };
    asked.await.is_ok()
}

/// A part that the next start changes. Its flags say what any update of it needs, also when there was none.
fn waits(device: &Props) -> bool {
    prop::<u32>(device, "UpdateState") == Some(WAITS_FOR_START)
}

/// Whether what was just installed on it needs a start.
fn needs_start(device: &Props) -> bool {
    waits(device) || prop::<u64>(device, "Flags").unwrap_or(0) & (NEEDS_REBOOT | NEEDS_SHUTDOWN) != 0
}

pub(super) async fn all(system: &Connection) -> Result<All, Error> {
    let daemon = fwupd(system).await?;
    let devices: Vec<Props> = match daemon.call("GetDevices", &()).await {
        Ok(devices) => devices,
        Err(error) => match (error_name(&error), Error::from(error)) {
            (Some(name), _) if is_nothing(&name) => Vec::new(),
            (_, error) => return Err(error),
        },
    };
    let mut all = All { restart: devices.iter().any(waits), ..All::default() };
    for device in &devices {
        let flags = prop::<u64>(device, "Flags").unwrap_or(0);
        let Some(id) = prop::<String>(device, "DeviceId") else { continue };
        // One that waits for a start already has its new one.
        if flags & UPDATABLE == 0 || flags & SUPPORTED == 0 || waits(device) {
            continue;
        }
        let releases: Vec<Props> = match daemon.call("GetUpgrades", &(&*id,)).await {
            Ok(releases) => releases,
            Err(error) => {
                if !error_name(&error).is_some_and(|name| is_nothing(&name)) {
                    tracing::debug!("fwupd does not say what is new: {}", bus::name_of(&error));
                }
                continue;
            }
        };
        // The newest one comes first.
        all.updates.extend(releases.first().map(|release| read(id, device, release)));
    }
    all.updates.sort_by_key(|update| update.name.to_lowercase());
    Ok(all)
}

fn error_name(error: &zbus::Error) -> Option<String> {
    let zbus::Error::MethodError(name, ..) = error else { return None };
    name.rsplit('.').next().map(Into::into)
}

/// The errors that say that there is nothing.
fn is_nothing(name: &str) -> bool {
    ["NothingToDo", "NotSupported", "NotFound", "VersionNewest"].contains(&name)
}

fn read(id: String, device: &Props, release: &Props) -> Firmware {
    let of = |props: &Props, name: &str| prop::<String>(props, name).unwrap_or_default();
    let words = |text: String| text.split(',').map(|it| it.trim().to_owned()).filter(|it| !it.is_empty()).collect();
    let mut places: Vec<String> =
        prop::<OwnedValue>(release, "Locations").and_then(|all| Vec::<String>::try_from(all).ok()).unwrap_or_default();
    // Its name before there could be several.
    places.extend(prop::<String>(release, "Uri").filter(|uri| !places.contains(uri)));
    Firmware {
        device: id,
        name: of(device, "Name"),
        vendor: of(device, "Vendor"),
        from: of(device, "Version"),
        to: of(release, "Version"),
        about: of(release, "Description"),
        size: prop(release, "Size").unwrap_or(0),
        needs_power: prop::<u64>(device, "Flags").unwrap_or(0) & REQUIRE_AC != 0,
        places,
        checksums: words(of(release, "Checksum")),
    }
}

/// Fetches it into memory, which no other program can write to on the way.
fn fetch(what: &Firmware, tell: &async_channel::Sender<f64>) -> Result<File, Error> {
    let storage = |error: io::Error| Error::Storage(error.to_string());
    let mut why = Error::Failed("fwupd does not say where it is".into());
    for place in &what.places {
        let is_here = place.starts_with("file://");
        let mut from: Box<dyn Read> = if let Some(path) = place.strip_prefix("file://") {
            match File::open(path) {
                Ok(file) => Box::new(file),
                Err(error) => {
                    why = storage(error);
                    continue;
                }
            }
        } else if place.starts_with("https://") {
            let config = ureq::Agent::config_builder()
                .user_agent("dwerg")
                .https_only(true)
                .timeout_connect(Some(PATIENCE))
                .timeout_per_read(Some(PATIENCE))
                .build();
            match config.new_agent().get(place).call() {
                Ok(answer) => Box::new(answer.into_body().into_reader()),
                Err(error) => {
                    why = Error::Offline(error.to_string());
                    continue;
                }
            }
        } else {
            continue;
        };
        let memory = memfd_create("firmware", MemfdFlags::CLOEXEC).map_err(|error| storage(error.into()))?;
        let mut file = File::from(memory);
        match copy(&mut from, &mut file, what, tell) {
            Ok(()) => return Ok(file),
            Err(Error::Offline(error)) if is_here => why = Error::Storage(error),
            Err(error) => why = error,
        }
    }
    Err(why)
}

fn copy(from: &mut dyn Read, to: &mut File, what: &Firmware, tell: &async_channel::Sender<f64>) -> Result<(), Error> {
    let storage = |error: io::Error| Error::Storage(error.to_string());
    let (mut hash, mut part, mut done) = (Sha256::new(), vec![0; 1 << 16], 0_u64);
    loop {
        let count = from.read(&mut part).map_err(|error| Error::Offline(error.to_string()))?;
        if count == 0 {
            break;
        }
        to.write_all(&part[..count]).map_err(storage)?;
        hash.update(&part[..count]);
        done += count as u64;
        if done > LARGEST {
            return Err(Error::Invalid);
        }
        if what.size > 0 {
            tell.try_send((done as f64 / what.size as f64).min(1.)).ok();
        }
    }
    // The others are of older kinds. fwupd looks at the signature all the same.
    let wanted = what.checksums.iter().find(|sum| sum.len() == 64);
    let is: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if wanted.is_some_and(|wanted| !wanted.eq_ignore_ascii_case(&is)) {
        return Err(Error::Invalid);
    }
    to.rewind().map_err(storage)
}

/// What fwupd does, by its number.
fn phase(status: u32) -> Option<Phase> {
    Some(match status {
        2 | 3 | 7 | 9 | 12 => Phase::Preparing,
        4 => Phase::Restarting,
        5 | 10 => Phase::Writing,
        6 => Phase::Verifying,
        8 => Phase::Downloading,
        11 => Phase::Authorizing,
        _ => return None,
    })
}

pub(super) async fn install(system: &Connection, what: &Firmware, mut hear: impl FnMut(Step)) -> Result<bool, Error> {
    let (tell, told) = async_channel::bounded(1);
    let wanted = what.clone();
    let mut hears = |phase, done| hear(Step { phase, done });
    hears(Phase::Downloading, None);
    let fetched = blocking::unblock(move || fetch(&wanted, &tell));
    let follows = async {
        while let Ok(done) = told.recv().await {
            hears(Phase::Downloading, Some(done));
        }
        std::future::pending().await
    };
    let file = or(fetched, follows).await?;
    let daemon = fwupd(system).await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(FWUPD)?.member("PropertiesChanged")?.path("/")?;
    // Any program can send a signal to this connection alone, past the rule.
    let owner = dwerg_calls::owner(system, FWUPD).await?;
    let mut changes = MessageStream::for_match_rule(rule.build(), system, None).await?;
    hears(Phase::Preparing, None);
    let options = HashMap::from([("reason", Value::from("user-action")), ("filename", Value::from("firmware.cab"))]);
    let body = (&*what.device, Fd::from(&file), options);
    let flags = MethodFlags::AllowInteractiveAuth.into();
    let writes = async {
        let done = daemon.call_with_flags::<_, _, ()>("Install", flags, &body).await;
        // What was said before the answer can still wait to be heard.
        yield_now().await;
        Ok(done.map(drop)?)
    };
    let follows = async {
        let (mut now, mut done) = (Phase::Preparing, None);
        while let Some(Ok(change)) = changes.next().await {
            if change.header().sender() != owner.as_deref() {
                continue;
            }
            let body = change.body();
            let Ok((_, new, _)) = body.deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>() else {
                continue;
            };
            let before = (now, done);
            if let Some(next) = prop::<u32>(&new, "Status").and_then(phase)
                && next != now
            {
                (now, done) = (next, None);
            }
            if let Some(percent) = prop::<u32>(&new, "Percentage") {
                // It says 0 as well when it does not know.
                done = (1..=100).contains(&percent).then(|| f64::from(percent) / 100.);
            }
            if (now, done) != before {
                hears(now, done);
            }
        }
        std::future::pending::<Result<(), Error>>().await
    };
    or(follows, writes).await?;
    // Nobody reads it any more, and a full one would hold up the next answer.
    drop(changes);
    let devices: Vec<Props> = daemon.call("GetDevices", &()).await?;
    let part = devices.iter().find(|device| prop::<String>(device, "DeviceId").as_deref() == Some(&what.device));
    Ok(part.is_some_and(needs_start))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_no_lost_connection() {
        struct Lost;
        impl Read for Lost {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::ConnectionReset.into())
            }
        }
        let (tell, _told) = async_channel::bounded(1);
        let copy = |from: &mut dyn Read, to: &str| {
            let mut to = File::options().write(true).open(to).unwrap();
            super::copy(from, &mut to, &Firmware::default(), &tell)
        };
        assert!(matches!(copy(&mut &b"data"[..], "/dev/full"), Err(Error::Storage(_))));
        assert!(matches!(copy(&mut Lost, "/dev/null"), Err(Error::Offline(_))));
    }
}
