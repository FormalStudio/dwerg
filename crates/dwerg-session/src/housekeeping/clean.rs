//! Deletes thumbnails that nobody has looked at for long or that take too much room, and what a crash has left of files
//! that Dwerg was writing.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    time::{Duration, SystemTime},
};

use zbus::Connection;

use super::folder::Folder;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// GNOME's limits for thumbnails.
const AGE: Duration = Duration::from_secs(180 * 24 * 60 * 60);
const SIZE: u64 = 512 << 20;

/// The folders that the thumbnail specification has. In the last one each program has a folder of its own.
const SIZES: [&str; 4] = ["normal", "large", "x-large", "xx-large"];
const FAILED: &str = "fail";

/// How a file that is still being written is called. One with what the user had before a change of their settings has
/// another name, and is theirs.
const HALF: [&str; 3] = [".tmp", ".settings.toml.new.", ".last-settings."];

/// `EX_TEMPFAIL`: the timer's service tries again in an hour (`packaging/systemd/dwerg-clean.service`).
const LATER: u8 = 75;

/// Cleans once, or says that it is to be tried later.
pub fn clean() -> ExitCode {
    if async_io::block_on(saves_power()) {
        tracing::info!("the machine saves power, so this waits");
        return ExitCode::from(LATER);
    }
    let set = |name| std::env::var_os(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let folder = |name, usual| set(name).or_else(|| Some(set("HOME")?.join(usual)));
    let now = SystemTime::now();
    let cache = folder("XDG_CACHE_HOME", ".cache");
    let thumbnails = cache.as_ref().map_or(0, |cache| old_thumbnails(cache, now, SIZE));
    let others =
        [("XDG_CONFIG_HOME", ".config"), ("XDG_STATE_HOME", ".local/state"), ("XDG_DATA_HOME", ".local/share")];
    let others = others.into_iter().filter_map(|(name, usual)| folder(name, usual));
    let halves: usize = cache.into_iter().chain(others).map(|folder| halves_in(&folder, now)).sum();
    tracing::info!("deleted {thumbnails} thumbnails and {halves} files that were never finished");
    ExitCode::SUCCESS
}

/// Not when nobody can say so.
async fn saves_power() -> bool {
    let asks = async {
        let bus = Connection::system().await?;
        const NAME: &str = "org.freedesktop.UPower.PowerProfiles";
        let profiles = zbus::Proxy::new(&bus, NAME, "/org/freedesktop/UPower/PowerProfiles", NAME).await?;
        profiles.get_property::<String>("ActiveProfile").await
    };
    asks.await.is_ok_and(|profile| profile == "power-saver")
}

struct Thumbnail {
    /// When it was looked at last, as far as the file system keeps that.
    used: SystemTime,
    size: u64,
    folder: Rc<Folder>,
    name: OsString,
}

/// Deletes those that are too old, and then the oldest until the rest is no more than `most`. How many that were.
fn old_thumbnails(cache: &Path, now: SystemTime, most: u64) -> usize {
    let Ok(thumbnails) = Folder::open(cache, "thumbnails") else { return 0 };
    let mut folders: Vec<_> = SIZES.iter().filter_map(|size| thumbnails.inside(size.as_ref()).ok()).collect();
    if let Ok(failed) = thumbnails.inside(FAILED.as_ref()) {
        folders.extend(failed.names().iter().filter_map(|program| failed.inside(program).ok()));
    }
    let mut all = Vec::new();
    for folder in folders.into_iter().map(Rc::new) {
        for name in folder.names() {
            let Some(about) = folder.about(&name).ok().filter(|about| about.is_file()) else { continue };
            let Ok(changed) = about.modified() else { continue };
            let used = changed.max(about.accessed().unwrap_or(SystemTime::UNIX_EPOCH));
            all.push(Thumbnail { used, size: about.len(), folder: folder.clone(), name });
        }
    }
    all.sort_by_key(|thumbnail| thumbnail.used);
    let mut left: u64 = all.iter().map(|thumbnail| thumbnail.size).sum();
    let mut deleted = 0;
    for Thumbnail { used, size, folder, name } in all {
        if left <= most && now.duration_since(used).unwrap_or_default() <= AGE {
            break;
        }
        if folder.delete_file(&name).is_ok() {
            left -= size;
            deleted += 1;
        }
    }
    deleted
}

/// Deletes the files of Dwerg's in a folder that were begun a day ago and never finished.
fn halves_in(folder: &Path, now: SystemTime) -> usize {
    Folder::open(folder, "dwerg").map_or(0, |own| halves(&own, now))
}

/// A plugin's files are its own.
fn halves(folder: &Folder, now: SystemTime) -> usize {
    let mut deleted = 0;
    for name in folder.names() {
        let Ok(about) = folder.about(&name) else { continue };
        if about.is_dir() && name != "plugins" {
            deleted += folder.inside(&name).map_or(0, |inner| halves(&inner, now));
        }
        let is_half = HALF.iter().any(|start| name.as_encoded_bytes().starts_with(start.as_bytes()));
        let is_old = about.modified().is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > DAY));
        if about.is_file() && is_half && is_old && folder.delete_file(&name).is_ok() {
            deleted += 1;
        }
    }
    deleted
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, FileTimes},
        os::unix::fs::symlink,
    };

    use super::*;

    fn file(path: &Path, size: usize, age: Duration, now: SystemTime) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0; size]).unwrap();
        let times = FileTimes::new().set_modified(now - age).set_accessed(now - age);
        fs::File::options().write(true).open(path).unwrap().set_times(times).unwrap();
    }

    #[test]
    fn thumbnails_go_by_age_and_then_the_oldest_by_size() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, now) = (dir.path().join("thumbnails"), SystemTime::now());
        let all = [
            ("normal/a.png", 100, 181),
            ("fail/gnome-thumbnail-factory/b.png", 10, 200),
            ("xx-large/c.png", 100, 90),
            ("large/d.png", 100, 30),
            ("x-large/e.png", 100, 1),
            // None of the specification's.
            ("other/f.png", 100, 400),
        ];
        let set = || all.iter().for_each(|(name, size, days)| file(&cache.join(name), *size, DAY * *days, now));
        let left =
            || all.iter().filter(|(name, ..)| cache.join(name).exists()).map(|(name, ..)| *name).collect::<Vec<_>>();
        set();
        assert_eq!(old_thumbnails(dir.path(), now, 1000), 2);
        assert_eq!(left(), ["xx-large/c.png", "large/d.png", "x-large/e.png", "other/f.png"]);
        assert_eq!(old_thumbnails(dir.path(), now, 1000), 0);
        assert_eq!(old_thumbnails(dir.path(), now, 299), 1);
        assert_eq!(left(), ["large/d.png", "x-large/e.png", "other/f.png"]);
        set();
        assert_eq!(old_thumbnails(dir.path(), now, 100), 4, "both at once");
        assert_eq!(left(), ["x-large/e.png", "other/f.png"]);
    }

    /// One that was made long ago and is looked at every day.
    #[test]
    fn a_thumbnail_that_is_used_stays() {
        let dir = tempfile::tempdir().unwrap();
        let (path, now) = (dir.path().join("thumbnails/normal/a.png"), SystemTime::now());
        file(&path, 1, DAY * 300, now);
        let times = FileTimes::new().set_modified(now - DAY * 300).set_accessed(now);
        fs::File::options().write(true).open(&path).unwrap().set_times(times).unwrap();
        assert_eq!(old_thumbnails(dir.path(), now, SIZE), 0);
    }

    #[test]
    fn nothing_that_a_link_leads_to_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (others, now) = (dir.path().join("others"), SystemTime::now());
        let (cache, dwerg) = (dir.path().join("thumbnails"), dir.path().join("dwerg"));
        let (picture, half) = (others.join("a.png"), others.join(".tmpAb12"));
        [&picture, &half].iter().for_each(|path| file(path, 1, DAY * 400, now));
        fs::create_dir_all(cache.join("fail")).unwrap();
        fs::create_dir(cache.join("large")).unwrap();
        symlink(&others, cache.join("normal")).unwrap();
        symlink(&others, cache.join("fail/program")).unwrap();
        fs::create_dir(&dwerg).unwrap();
        symlink(&others, dwerg.join("covers")).unwrap();
        symlink(&picture, cache.join("large/b.png")).unwrap();
        symlink(&half, dwerg.join(".tmpLink")).unwrap();
        // Either folder can be a link itself.
        let linked = dir.path().join("linked");
        fs::create_dir(&linked).unwrap();
        ["thumbnails", "dwerg"].iter().for_each(|name| symlink(&others, linked.join(name)).unwrap());
        for folder in [dir.path(), &linked] {
            assert_eq!((old_thumbnails(folder, now, 0), halves_in(folder, now)), (0, 0));
        }
        assert!(picture.exists() && half.exists());
    }

    #[test]
    fn only_files_of_ours_that_were_never_finished_go() {
        let dir = tempfile::tempdir().unwrap();
        let (dwerg, now) = (dir.path().join("dwerg"), SystemTime::now());
        let goes = [".tmpAb12", "covers/.tmpAb12", ".settings.toml.new.x1", ".last-settings.x1"];
        let stays = ["settings.toml", ".settings.toml.old.x1", "plugins/mine/.tmpAb12", "covers/a.png"];
        goes.iter().chain(&stays).for_each(|name| file(&dwerg.join(name), 1, DAY * 2, now));
        file(&dwerg.join(".tmpNew"), 1, Duration::from_secs(60), now);
        assert_eq!(halves_in(dir.path(), now), goes.len());
        assert!(stays.iter().chain(&[".tmpNew"]).all(|name| dwerg.join(name).exists()));
    }
}
