//! The care of the battery and the ways to sleep: how full it is charged, and whether the machine hibernates.
//!
//! The limit of the charge is UPower's where that has one for the battery. That is on or off, at a mark that UPower
//! knows. Elsewhere it is the kernel's, for which any mark can be asked and only root may write it: polkit lets
//! [`helper`] do that. logind says whether the machine can hibernate, which needs room on a disk that is found again at the
//! next start.

use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
};

use async_channel::{Receiver, Sender};
use dwerg_settings::{Origin, Settings};
use fs_dbus::Props;
use zbus::{Connection, zvariant::OwnedObjectPath};

pub use crate::machine::power::{Profile, ProfilesState, follow_profiles, set_profile};
use crate::{bus, machine::session::ManagerProxy};

pub mod helper;

/// Where the package installs the helper that polkit lets write what is root's.
pub const HELPER: &str = "/usr/lib/dwerg/dwerg-power-helper";

const UPOWER: &str = "org.freedesktop.UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";

/// A battery that is charged all the way.
const FULL: u32 = 100;

/// How full the battery is charged at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeLimit {
    /// The machine has no battery, or none that can stop before it is full.
    Unsupported,
    /// It can stop at one mark.
    Fixed {
        /// The mark, in percent.
        at: u32,
        /// Whether it stops there.
        on: bool,
    },
    /// It can stop anywhere from half full on.
    Any {
        /// Where it stops now, in percent.
        now: u32,
    },
}

/// The ways to sleep that logind allows here. Where none is, none is to be offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hibernation {
    /// The memory goes to the disk, and the machine off.
    pub hibernate: bool,
    /// The memory goes to the disk, and stays on as well.
    pub hybrid: bool,
    /// The machine sleeps, and hibernates after a while.
    pub after_suspend: bool,
}

/// How the machine is to sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sleep {
    /// With its memory on.
    #[default]
    Suspend,
    /// With its memory on, and hibernating after a while. Where it can not, it only sleeps.
    ThenHibernate,
    /// With its memory on the disk, and off.
    Hibernate,
    /// With its memory on, and on the disk as well.
    Hybrid,
}

impl Sleep {
    /// What the settings have it do when the user says "Suspend".
    pub fn usual(settings: &Settings) -> Self {
        if settings.power.hibernate_after > 0 { Self::ThenHibernate } else { Self::Suspend }
    }
}

/// Why something was not done.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The machine can not.
    #[error("this machine can not do that")]
    Unsupported,
    /// The user, or whoever keeps the machine, does not want it.
    #[error("that is not allowed")]
    Refused,
    /// In the helper's words.
    #[error("{0}")]
    Failed(String),
    /// UPower or logind did not do it.
    #[error("{}", bus::name_of(.0))]
    Bus(#[from] zbus::Error),
}

/// Has the machine sleep. polkit asks the user when it wants to.
pub async fn sleep(system: &Connection, how: Sleep) -> zbus::Result<()> {
    let logind = ManagerProxy::new(system).await?;
    match how {
        Sleep::ThenHibernate if is_yes(logind.can_suspend_then_hibernate().await) => {
            logind.suspend_then_hibernate(true).await
        }
        Sleep::Suspend | Sleep::ThenHibernate => logind.suspend(true).await,
        Sleep::Hibernate => logind.hibernate(true).await,
        Sleep::Hybrid => logind.hybrid_sleep(true).await,
    }
}

/// A password is a no: neither the lid nor a machine that nobody is at can give one.
fn is_yes(said: zbus::Result<String>) -> bool {
    said.is_ok_and(|said| said == "yes")
}

/// What gives root's rights to a program of ours.
#[derive(Clone, Debug)]
pub struct Helper {
    /// The program.
    pub program: PathBuf,
    /// What starts it with its rights: `pkexec`. A test needs nothing.
    pub elevate: Option<PathBuf>,
}

impl Default for Helper {
    fn default() -> Self {
        Self { program: HELPER.into(), elevate: Some("pkexec".into()) }
    }
}

impl Helper {
    async fn run(&self, arguments: [String; 2]) -> Result<(), Error> {
        let Self { program, elevate } = self.clone();
        let mut command = match elevate {
            Some(elevate) => {
                let mut command = Command::new(elevate);
                command.arg(program);
                command
            }
            None => Command::new(program),
        };
        command.args(arguments).stdin(Stdio::null());
        let done = blocking::unblock(move || command.output()).await;
        let done = done.map_err(|error| Error::Failed(error.to_string()))?;
        match done.status.code() {
            Some(0) => Ok(()),
            // Those of pkexec: no to the question, and nobody there who could ask it.
            Some(126 | 127) => Err(Error::Refused),
            _ => Err(Error::Failed(String::from_utf8_lossy(&done.stdout).trim().to_owned())),
        }
    }
}

/// What the settings ask of the battery and of a sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wants {
    /// The limit that the user has set. Without one it stays what the firmware or another program made of it.
    pub charge_limit: Option<u32>,
    /// See `power.hibernate-after`.
    pub hibernate_after: u32,
}

impl Wants {
    /// Those of the user.
    pub fn of(settings: &Settings) -> Self {
        let is_set = settings.origin("power.charge-limit") != &Origin::Default;
        Self {
            charge_limit: is_set.then_some(settings.power.charge_limit),
            hibernate_after: settings.power.hibernate_after,
        }
    }
}

/// What says to [`PowerCare::keep`] what is wanted, at first and later on.
pub struct Keeper(Sender<Wants>);

/// The other end of it.
pub struct Kept(Receiver<Wants>);

impl Keeper {
    /// Both ends.
    pub fn new() -> (Self, Kept) {
        let (tell, hear) = async_channel::unbounded();
        (Self(tell), Kept(hear))
    }

    /// Wants this from now on.
    pub fn set(&self, wants: Wants) {
        self.0.try_send(wants).ok();
    }
}

/// The machine whose battery is cared for.
#[derive(Clone, Debug)]
pub struct PowerCare {
    system: Connection,
    root: PathBuf,
    helper: Helper,
}

impl PowerCare {
    /// This one.
    pub async fn of_machine() -> zbus::Result<Self> {
        Ok(Self::new(bus::system().await?, "/".into(), Helper::default()))
    }

    /// One whose services are on this bus, and whose files begin at `root`.
    pub fn new(system: Connection, root: PathBuf, helper: Helper) -> Self {
        Self { system, root, helper }
    }

    /// The batteries of UPower that have a limit, with where it is and whether it is on.
    async fn limited(&self) -> Vec<(OwnedObjectPath, u32, bool)> {
        bus::start(&self.system, UPOWER).await;
        let path = "/org/freedesktop/UPower";
        let said = self.system.call_method(Some(UPOWER), path, Some(UPOWER), "EnumerateDevices", &()).await;
        let devices = said.and_then(|said| said.body().deserialize::<Vec<OwnedObjectPath>>()).unwrap_or_default();
        let mut limited = Vec::new();
        for path in devices {
            let properties = Some("org.freedesktop.DBus.Properties");
            let said = self.system.call_method(Some(UPOWER), &path, properties, "GetAll", &DEVICE).await;
            let Ok(about) = said.and_then(|said| said.body().deserialize::<Props>()) else { continue };
            let is = |name| fs_dbus::prop::<bool>(&about, name).unwrap_or(false);
            // One without a type is no battery. A mouse has one too, and does not supply the machine.
            if fs_dbus::prop::<u32>(&about, "Type") != Some(2) || !is("PowerSupply") || !is("ChargeThresholdSupported")
            {
                continue;
            }
            let end = fs_dbus::prop::<u32>(&about, "ChargeEndThreshold").filter(|end| (1..FULL).contains(end));
            // What UPower has for a battery that it knows nothing about.
            limited.push((path, end.unwrap_or(80), is("ChargeThresholdEnabled")));
        }
        limited
    }

    /// The files of the kernel that say where the batteries stop.
    fn marks(&self) -> Vec<PathBuf> {
        helper::batteries(&self.root).into_iter().map(|battery| battery.join(helper::END)).collect()
    }

    /// How full the battery is charged at most.
    pub async fn charge_limit(&self) -> ChargeLimit {
        let limited = self.limited().await;
        if let Some((_, at, _)) = limited.first() {
            return ChargeLimit::Fixed { at: *at, on: limited.iter().all(|(.., on)| *on) };
        }
        let read = |mark: PathBuf| fs::read_to_string(mark).ok()?.trim().parse::<u32>().ok();
        // Some firmwares say 0 for a battery without a limit.
        let marks = self.marks().into_iter().filter_map(read).map(|now| if now == 0 { FULL } else { now.min(FULL) });
        marks.max().map_or(ChargeLimit::Unsupported, |now| ChargeLimit::Any { now })
    }

    /// Has the battery charged up to this many percent. One with a single mark stops there for everything below full.
    pub async fn set_charge_limit(&self, percent: u32) -> Result<(), Error> {
        let limited = self.limited().await;
        for (path, _, on) in &limited {
            if *on != (percent < FULL) {
                let on = &(percent < FULL);
                self.system.call_method(Some(UPOWER), path, Some(DEVICE), "EnableChargeThreshold", on).await?;
            }
        }
        match (limited.is_empty(), self.marks().is_empty()) {
            (false, _) => Ok(()),
            (true, true) => Err(Error::Unsupported),
            (true, false) => self.helper.run(["charge-limit".into(), percent.to_string()]).await,
        }
    }

    /// The ways to hibernate that there are.
    pub async fn hibernation(&self) -> Hibernation {
        let Ok(logind) = ManagerProxy::new(&self.system).await else { return Hibernation::default() };
        Hibernation {
            hibernate: is_yes(logind.can_hibernate().await),
            hybrid: is_yes(logind.can_hybrid_sleep().await),
            after_suspend: is_yes(logind.can_suspend_then_hibernate().await),
        }
    }

    /// Has a machine that sleeps hibernate after this many seconds. 0 leaves it to systemd again.
    pub async fn set_hibernate_after(&self, seconds: u32) -> Result<(), Error> {
        self.helper.run(["hibernate-after".into(), seconds.to_string()]).await
    }

    /// Makes the machine what is asked for, where it is something else.
    async fn settle(&self, wants: Wants) {
        if let Some(percent) = wants.charge_limit {
            let is_so = match self.charge_limit().await {
                ChargeLimit::Unsupported => true,
                ChargeLimit::Fixed { on, .. } => on == (percent < FULL),
                ChargeLimit::Any { now } => now == percent,
            };
            if !is_so && let Err(error) = self.set_charge_limit(percent).await {
                tracing::warn!("the battery is charged as before: {error}");
            }
        }
        let seconds = wants.hibernate_after;
        // What was written before it could no longer hibernate harms nobody.
        if helper::delay(&self.root) != seconds
            && (seconds == 0 || self.hibernation().await.after_suspend)
            && let Err(error) = self.set_hibernate_after(seconds).await
        {
            tracing::warn!("the machine hibernates as before: {error}");
        }
    }

    /// Keeps the machine as the settings have it, now and each time that they are others. Most firmwares forget the limit
    /// when the machine is turned off.
    pub async fn keep(&self, Kept(wants): Kept) {
        let mut before = Wants::default();
        while let Ok(mut now) = wants.recv().await {
            // Only the last of several counts: somebody drags a slider.
            while let Ok(next) = wants.try_recv() {
                now = next;
            }
            let is_reset = before.charge_limit.is_some() && now.charge_limit.is_none();
            before = now;
            self.settle(Wants { charge_limit: if is_reset { Some(FULL) } else { now.charge_limit }, ..now }).await;
        }
    }
}
