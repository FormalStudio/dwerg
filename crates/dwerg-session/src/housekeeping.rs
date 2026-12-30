//! What is seen to while the desktop runs: apps that nobody sees or hears are on the efficient cores ([`apps`]), and the user
//! hears of a disk that is almost full ([`disk`]). A timer starts [`clean`] by itself.

mod clean;
mod disk;
mod folder;

use std::path::{Path, PathBuf};

use zbus::Connection;

pub use self::clean::clean;
use crate::{
    Failure,
    apps::{self, Heard, Machine},
    topology::Topology,
};

/// Runs until the user's bus ends. `root` is `/` but for a test.
pub fn keep(root: &Path) -> Result<(), Failure> {
    let mounts = root.join("proc/self/mountinfo");
    // On a thread of its own, since a disk can take its time.
    std::thread::Builder::new().name("disks".into()).spawn(move || disk::watch(&mounts))?;
    async_io::block_on(async {
        let bus = Connection::session().await?;
        let Some(topology) = Topology::read(&root.join("sys/devices")) else {
            tracing::debug!("the processor has one kind of core");
            return Ok(until_it_ends(&bus).await?);
        };
        apps::take_back(&bus, &runtime()?, &topology).await?;
        let machine = Machine { root, topology };
        if !machine.has_cores_to_give() {
            tracing::warn!("apps stay on all cores: the user's systemd has no cpuset, which it gets at a new login");
            return Ok(until_it_ends(&bus).await?);
        }
        let system = Connection::system().await;
        if let Err(error) = &system {
            tracing::debug!("it is not known what holds the machine: {error}");
        }
        let (tell, hear) = async_channel::unbounded();
        let allows = |settings: &dwerg_settings::Settings| Heard::Allowed(settings.housekeeping.efficiency_cores);
        let _watch = match dwerg_settings::user_file(|name| std::env::var_os(name)) {
            Some(file) => {
                let changed = tell.clone();
                let (settings, _, watch) = dwerg_settings::Watch::start(&file, None, move |settings, _| {
                    changed.try_send(allows(&settings)).ok();
                });
                tell.try_send(allows(&settings)).ok();
                Some(watch?)
            }
            None => {
                tell.try_send(allows(&dwerg_settings::Settings::default())).ok();
                None
            }
        };
        Ok(apps::keep(&bus, system.as_ref().ok(), &machine, (tell, hear)).await?)
    })
}

/// Gives every app all cores again. Nothing on a processor with one kind.
pub fn take_back(root: &Path) -> Result<(), Failure> {
    let Some(topology) = Topology::read(&root.join("sys/devices")) else { return Ok(()) };
    Ok(async_io::block_on(async { apps::take_back(&Connection::session().await?, &runtime()?, &topology).await })?)
}

fn runtime() -> zbus::Result<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    folder.ok_or_else(|| zbus::Error::Failure("there is no XDG_RUNTIME_DIR".into()))
}

async fn until_it_ends(bus: &Connection) -> zbus::Result<()> {
    use futures_lite::StreamExt;
    let mut messages = zbus::MessageStream::from(bus);
    while messages.next().await.is_some_and(|message| message.is_ok()) {}
    Ok(())
}
