//! New versions of what is on the machine: its packages and apps, which [`dwerg_store`] finds and installs, and the
//! firmware of its parts, which is fwupd's. Beside that whether the machine has to start again for what is new, and one
//! notification when something was found that the user has not heard of.

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use dwerg_settings::UpdateCheck;
use dwerg_store::{Catalog, Error as StoreError, OfferId, Store, Transaction, Update};
use serde::{Deserialize, Serialize};
use zbus::Connection;

use crate::{
    bus,
    notify::{self, Notification},
};

mod firmware;

pub use self::firmware::{Error, Firmware, Phase, Step};

/// Where a click on the notification leads.
const APP: &str = "org.dwerg.Store";

const HOUR: i64 = 3600;

/// What there is. A part that is nothing is not to be had on this machine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Packages and apps. Those with [`Update::together`] are one update, however many they are: no one of them is ever
    /// installed without the others.
    pub software: Option<Vec<Update>>,
    /// Those of [`Found::software`] that [`Updates::update_software`] leaves out, and why. With FormalSpec that is an app that
    /// was installed beside it.
    pub refused: Vec<(OfferId, StoreError)>,
    /// Firmware.
    pub firmware: Option<Vec<Firmware>>,
    /// Whether the machine has to start again for something that is new already.
    pub restart: bool,
    /// When somebody last looked on the network, in seconds since 1970.
    pub checked: Option<i64>,
    /// Whether a look on the network came to nothing.
    pub offline: bool,
    /// Who could not be asked, and why.
    pub failed: Vec<(String, StoreError)>,
}

impl Found {
    /// The packages and apps that can be installed.
    fn installable(&self) -> impl Iterator<Item = &Update> {
        self.software.iter().flatten().filter(|it| !self.refused.iter().any(|(offer, _)| *offer == it.offer))
    }

    /// Whether the system has an update, and how many apps and how much firmware do.
    fn counts(&self) -> (bool, usize, usize) {
        let apps = self.installable().filter(|it| !it.together).count();
        (self.installable().any(|it| it.together), apps, self.firmware.as_ref().map_or(0, Vec::len))
    }

    /// How many updates can be installed. The packages of the system are one.
    pub fn count(&self) -> usize {
        let (system, apps, firmware) = self.counts();
        usize::from(system) + apps + firmware
    }

    /// What tells one from the next version of the same.
    fn names(&self) -> BTreeSet<String> {
        let version = |version: &Option<String>| version.clone().unwrap_or_default();
        let software = self.installable().map(|it| format!("{} {}", it.offer.reference, version(&it.to)));
        software.chain(self.firmware.iter().flatten().map(|it| format!("{} {}", it.device, it.to))).collect()
    }
}

/// Where the files are.
#[derive(Clone, Debug)]
pub struct Places {
    /// What is before each path of the system: `/`.
    pub root: PathBuf,
    /// The file with what the user has heard of.
    pub state: Option<PathBuf>,
    /// The program that has fwupd fetch what there is: `fwupdmgr`.
    pub fetches: PathBuf,
}

impl Places {
    /// Those of the environment.
    pub fn new(variable: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
        let state = set("XDG_STATE_HOME").or_else(|| Some(set("HOME")?.join(".local/state")));
        Self {
            root: "/".into(),
            state: state.map(|folder| folder.join("dwerg/updates.json")),
            fetches: "fwupdmgr".into(),
        }
    }
}

/// What is known from one time to the next.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    checked: Option<i64>,
    told: BTreeSet<String>,
}

/// The updates of a machine.
#[derive(Clone)]
pub struct Updates {
    store: Store,
    buses: Option<Connection>,
    places: Places,
}

impl Updates {
    /// Those of this one, for the user of this process.
    pub fn of_machine() -> Self {
        Self { store: Store::open(), buses: None, places: Places::new(|name| std::env::var(name).ok()) }
    }

    /// Those that this store has, with fwupd on this bus and files elsewhere.
    pub fn new(store: Store, bus: Connection, places: Places) -> Self {
        Self { store, buses: Some(bus), places }
    }

    /// The store that has the packages and apps.
    pub fn store(&self) -> &Store {
        &self.store
    }

    async fn system(&self) -> zbus::Result<Connection> {
        match &self.buses {
            Some(bus) => Ok(bus.clone()),
            None => bus::system().await,
        }
    }

    /// What there is by what was fetched last. Nothing goes to the network.
    pub async fn look(&self) -> Found {
        let catalog = self.store.load().await;
        self.found(&catalog).await
    }

    async fn found(&self, catalog: &Catalog) -> Found {
        let software = (!catalog.sources.is_empty()).then(|| self.store.updates());
        let offers = software.iter().flatten().map(|update| update.offer.clone()).collect();
        let refused = self.refused(offers).await;
        let mut failed = catalog.failed.clone();
        let firmware = match self.system().await {
            Ok(system) => match firmware::all(&system).await {
                Ok(all) => Some(all),
                Err(Error::Missing) => None,
                Err(error) => {
                    failed.push(of_fwupd(error));
                    Some(firmware::All::default())
                }
            },
            Err(_) => None,
        };
        let places = self.places.clone();
        let (waits, state) =
            blocking::unblock(move || (is_restart_needed(&places.root), read_state(places.state.as_deref()))).await;
        Found {
            software,
            refused,
            restart: waits || firmware.as_ref().is_some_and(|all| all.restart),
            firmware: firmware.map(|all| all.updates),
            checked: state.checked,
            offline: false,
            failed,
        }
    }

    /// Has everybody look on the network, and says what there is then.
    pub async fn check(&self) -> Found {
        let fetches = self.places.fetches.clone();
        let is_there = match self.system().await {
            Ok(system) => firmware::is_there(&system).await,
            Err(_) => false,
        };
        let firmware = async { if is_there { blocking::unblock(move || fetch(&fetches)).await } else { Ok(()) } };
        let (catalog, fetched) = futures_lite::future::zip(self.store.refresh(), firmware).await;
        let mut found = self.found(&catalog).await;
        let is_offline = |(_, error): &(String, StoreError)| matches!(error, StoreError::Offline(_));
        // Without a store there is only fwupd to say so. What fails with a network fails again in an hour as well.
        found.offline = catalog.failed.iter().any(is_offline) || catalog.sources.is_empty() && fetched.is_err();
        if let Err(why) = fetched {
            found.failed.push(of_fwupd(why));
        }
        if !found.offline {
            let now = now();
            found.checked = Some(now);
            self.remember(move |state| state.checked = Some(now)).await;
        }
        found
    }

    /// Which of these are not updated, and why.
    async fn refused(&self, offers: Vec<OfferId>) -> Vec<(OfferId, StoreError)> {
        if offers.is_empty() {
            return Vec::new();
        }
        let store = self.store.clone();
        blocking::unblock(move || store.update_refusals(&offers)).await
    }

    /// Installs all packages and apps that are new, but for those of [`Found::refused`]: one of them would have it end as if
    /// something had gone wrong with the others. Where nothing is left to install there is nothing to follow.
    pub async fn update_software(&self) -> Option<Transaction> {
        let mut offers: Vec<_> = self.store.updates().into_iter().map(|update| update.offer).collect();
        let refused = self.refused(offers.clone()).await;
        offers.retain(|offer| !refused.iter().any(|(it, _)| it == offer));
        (!offers.is_empty()).then(|| self.store.update(&offers))
    }

    /// Fetches firmware and has fwupd write it, and says whether the machine has to start again for it. It can not be
    /// stopped, and the machine must stay on.
    pub async fn install_firmware(&self, what: &Firmware, hear: impl FnMut(Step)) -> Result<bool, Error> {
        let system = match &self.buses {
            Some(bus) => bus.clone(),
            None => bus::patient_to_system().await?,
        };
        firmware::install(&system, what, hear).await
    }

    /// Looks when it is time to, and tells the user once of what is new. Returns what it found when it looked.
    pub async fn check_when_due(&self, how: UpdateCheck, user: &Connection) -> Option<Found> {
        // A timer is never as late as the day before to the second.
        let least = match how {
            UpdateCheck::Daily => 20 * HOUR,
            UpdateCheck::Weekly => (7 * 24 - 4) * HOUR,
            UpdateCheck::Never => return None,
        };
        let file = self.places.state.clone();
        let state = blocking::unblock(move || read_state(file.as_deref())).await;
        // A clock that was wrong then does not keep it from looking for ever.
        if state.checked.is_some_and(|checked| (0..least).contains(&(now() - checked))) {
            return None;
        }
        let found = self.check().await;
        let mut names = found.names();
        if !names.is_subset(&state.told) {
            let (title, body) = words(&found);
            let what = Notification {
                icon: "software-update-available-symbolic",
                title,
                body: &body,
                app: Some(APP),
                ..Notification::default()
            };
            if notify::show(user, what).await.is_none() {
                return Some(found);
            }
        }
        // What is no longer there was installed. One that could not be asked now has the same ones tomorrow.
        if !found.failed.is_empty() {
            names.extend(state.told);
        }
        self.remember(|state| state.told = names).await;
        Some(found)
    }

    async fn remember(&self, change: impl FnOnce(&mut State) + Send + 'static) {
        let Some(file) = self.places.state.clone() else { return };
        blocking::unblock(move || {
            let mut state = read_state(Some(&file));
            change(&mut state);
            let write = || {
                file.parent().map_or(Ok(()), fs::create_dir_all)?;
                let new = file.with_extension(format!("{}.new", std::process::id()));
                fs::write(&new, serde_json::to_vec(&state)?)?;
                fs::rename(new, &file)
            };
            if let Err(error) = write() {
                tracing::warn!("nobody will know which updates were told: {error}");
            }
        })
        .await;
    }
}

fn of_fwupd(why: impl ToString) -> (String, StoreError) {
    ("fwupd".into(), StoreError::Failed { program: "fwupd".into(), said: why.to_string() })
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
}

fn read_state(file: Option<&Path>) -> State {
    let text = file.and_then(|file| fs::read(file).ok());
    text.and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

/// What the user is told.
fn words(found: &Found) -> (&'static str, String) {
    let count = |many: usize, one: &str| match many {
        1 => format!("1 {one} update"),
        many => format!("{many} {one} updates"),
    };
    let (system, apps, _) = found.counts();
    let firmware = found.firmware.as_deref().unwrap_or_default();
    let of_firmware = match firmware {
        [] => None,
        [one] => Some(format!("new firmware for {}", one.name)),
        many => Some(count(many.len(), "firmware")),
    };
    let of_system = system.then(|| "a system update".to_owned());
    let of_apps = (apps > 0).then(|| count(apps, "app"));
    let mut all: Vec<_> = [of_system, of_apps, of_firmware].into_iter().flatten().collect();
    let last = all.pop().unwrap_or_default();
    let body = if all.is_empty() { last } else { format!("{} and {last}", all.join(", ")) };
    let first = body.chars().next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
    let title = if found.count() == 1 { "An Update Is Available" } else { "Updates Are Available" };
    (title, first + body.get(1..).unwrap_or_default() + ".")
}

/// Has fwupd's own program fetch the lists, since it checks who has signed them before it hands them over.
fn fetch(program: &Path) -> Result<(), String> {
    let mut command = Command::new(program);
    // Where its lists come from is for the owner to say, so it is not asked about one that is off.
    command.args(["refresh", "--no-remote-check", "--no-metadata-check"]);
    command.env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    match command.output() {
        // It has nothing to do when the lists are new already.
        Ok(done) if matches!(done.status.code(), Some(0 | 2)) => Ok(()),
        Ok(done) => {
            let said = String::from_utf8_lossy(&done.stderr).into_owned();
            Err(said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("it does not say why").trim().into())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// Whether the kernel that runs is no longer installed, or systemd is newer than the last start. Nothing loads the modules
/// of such a kernel any more, and nothing but a start has the new systemd be the first process.
pub fn is_restart_needed(root: &Path) -> bool {
    let read = |file: &str| fs::read_to_string(root.join(file)).ok();
    let modules = root.join("usr/lib/modules");
    let has_modules = fs::read_dir(&modules).is_ok_and(|mut all| all.next().is_some());
    if has_modules && read("proc/sys/kernel/osrelease").is_some_and(|name| !modules.join(name.trim()).exists()) {
        return true;
    }
    let began = read("proc/stat")
        .and_then(|text| text.lines().find_map(|line| line.strip_prefix("btime ")?.trim().parse::<i64>().ok()));
    let systemd = fs::read_dir(root.join("var/lib/pacman/local")).into_iter().flatten().flatten().find(|package| {
        // `systemd-libs-…` is another one.
        let name = package.file_name();
        name.to_str()
            .and_then(|it| it.strip_prefix("systemd-"))
            .is_some_and(|it| it.starts_with(|it: char| it.is_ascii_digit()))
    });
    let installed = systemd.and_then(|package| {
        let about = fs::read_to_string(package.path().join("desc")).ok()?;
        about.split_once("%INSTALLDATE%\n")?.1.lines().next()?.trim().parse::<i64>().ok()
    });
    installed.zip(began).is_some_and(|(installed, began)| installed > began)
}
