//! The accounts whose server has the calendars somewhere else. The shell asks the servers and keeps what they said.

use std::{
    collections::BTreeMap,
    fs, io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
};

use async_io::Async;
use dwerg_services::calendars::{Login, elsewhere};
use nd::prelude::*;
use rustix::fs::inotify::{CreateFlags, WatchFlags, add_watch, init};

use super::Plugins;

/// The server that has the calendars, for each account that it is another one for.
pub(super) type Moves = BTreeMap<Login, String>;

/// Those of each plugin, by its ID. Two can have the same account and not have asked at the same time.
pub(super) type Elsewhere = BTreeMap<String, Moves>;

/// Everything that is kept in the folder, and a watch that is readable once that is no longer all.
fn look(folder: &Path) -> io::Result<(Async<OwnedFd>, Elsewhere)> {
    fs::create_dir_all(folder)?;
    let watch = init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    // Each file is written beside its place and then moved there.
    add_watch(&watch, folder, WatchFlags::MOVED_TO)?;
    let files = fs::read_dir(folder)?.filter_map(|file| Some(file.ok()?.path()));
    let kept = files.filter(|file| file.extension().is_some_and(|kind| kind == "json"));
    let of = |file: PathBuf| Some((file.file_stem()?.to_str()?.to_owned(), elsewhere(&file)));
    Ok((Async::new(watch)?, kept.filter_map(of).collect()))
}

/// Tells the plugins now and after each change, for as long as they are there.
pub(super) fn follow(folder: PathBuf, watch: Option<Async<OwnedFd>>, plugins: WeakEntity<Plugins>) {
    let looks = async move {
        if let Some(watch) = watch {
            watch.readable().await?;
        }
        look(&folder).map(|(watch, found)| (folder, watch, found))
    };
    nd::system::spawn(looks, move |result: io::Result<_>, cx| match result {
        Ok((folder, watch, found)) => {
            if plugins.update(cx, |plugins, cx| plugins.hear_elsewhere(found, cx)).is_some() {
                follow(folder, Some(watch), plugins);
            }
        }
        Err(error) => tracing::warn!("nobody says where the calendars of accounts are: {error}"),
    });
}
