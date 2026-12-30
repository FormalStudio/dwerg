//! Deletes thumbnails that nobody has looked at for long or that take too much room, and what a crash has left of files
//! that Dwerg was writing.

use std::{
    ffi::{OsStr, OsString},
    fs::Metadata,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    time::{Duration, SystemTime},
};

use zbus::Connection;

use super::folder::{Folder, Top, Unused};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// GNOME's limits for thumbnails.
const AGE: Duration = Duration::from_secs(180 * 24 * 60 * 60);
const SIZE: u64 = 512 << 20;

/// The folders that the thumbnail specification has. In the last one each program has a folder of its own.
const SIZES: [&str; 4] = ["normal", "large", "x-large", "xx-large"];
const FAILED: &str = "fail";

/// Where Dwerg writes files under a name that is another one each time, so that a crash leaves one more, and how those names
/// begin: `tempfile`'s own beginning for the session, the pins of the clipboard, what GNOME had, and kept wallpapers. The
/// settings file is not here, since whoever reads it sees to what is left beside it (`dwerg-settings`, `write.rs`).
/// Whoever writes one has to keep it open until it has its last name: that is what tells it from one that was left.
const IN_STATE: (&[&str], &[&str]) = (&["dwerg"], &[".tmp", ".last-settings."]);
const IN_CACHE: (&[&str], &[&str]) = (&["dwerg", "wallpapers"], &[".tmp"]);
/// How many letters and digits `tempfile` ends a name with.
const RANDOM: usize = 6;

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
    let state = folder("XDG_STATE_HOME", ".local/state");
    let places = [(state, IN_STATE), (cache, IN_CACHE)];
    let halves: usize = places.iter().filter_map(|(top, place)| Some(halves(top.as_ref()?, *place, now))).sum();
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
    about: Metadata,
}

/// Deletes those that are too old, and then the oldest until the rest is no more than `most`. How many that were.
fn old_thumbnails(cache: &Path, now: SystemTime, most: u64) -> usize {
    let Ok(thumbnails) = Top::open(cache).and_then(|cache| cache.inside("thumbnails")) else { return 0 };
    let mut folders: Vec<_> = SIZES.iter().filter_map(|size| thumbnails.inside(size.as_ref()).ok()).collect();
    if let Ok(failed) = thumbnails.inside(FAILED.as_ref()) {
        folders.extend(failed.names().unwrap_or_default().iter().filter_map(|program| failed.inside(program).ok()));
    }
    let mut all = Vec::new();
    for folder in folders.into_iter().map(Rc::new) {
        for name in folder.names().unwrap_or_default() {
            let Some(about) = folder.about(&name).ok().filter(|about| about.is_file()) else { continue };
            let Ok(changed) = about.modified() else { continue };
            let used = changed.max(about.accessed().unwrap_or(SystemTime::UNIX_EPOCH));
            all.push(Thumbnail { used, size: about.len(), folder: folder.clone(), name, about });
        }
    }
    all.sort_by_key(|thumbnail| thumbnail.used);
    let mut left: u64 = all.iter().map(|thumbnail| thumbnail.size).sum();
    let mut deleted = 0;
    for Thumbnail { used, size, folder, name, about } in all {
        if left <= most && now.duration_since(used).unwrap_or_default() <= AGE {
            break;
        }
        if folder.delete_same(&name, &about).is_ok() {
            left -= size;
            deleted += 1;
        }
    }
    deleted
}

/// Deletes the files that Dwerg began a day ago in one of its places and never finished.
fn halves(top: &Path, (way, starts): (&[&str], &[&str]), now: SystemTime) -> usize {
    let Some((first, rest)) = way.split_first() else { return 0 };
    let first = Top::open(top).and_then(|top| top.inside(first));
    let folder = first.and_then(|first| rest.iter().try_fold(first, |folder, name| folder.inside(name.as_ref())));
    let Ok(folder) = folder else { return 0 };
    let names = folder.names().unwrap_or_default().into_iter().filter(|name| is_half(name, starts));
    names.filter(|name| left(&folder, name, now).is_some_and(|file| delete(&folder, name, &file).is_ok())).count()
}

/// The file, when nobody writes it any more and it has been there for a day.
fn left(folder: &Folder, name: &OsStr, now: SystemTime) -> Option<Unused> {
    let file = folder.unused(name).ok()?;
    let about = file.about().ok()?;
    let age = now.duration_since(about.modified().ok()?).ok()?;
    (about.mode() & 0o7777 == 0o600 && age > DAY).then_some(file)
}

fn delete(folder: &Folder, name: &OsStr, file: &Unused) -> io::Result<()> {
    folder.delete_same(name, &file.about()?)
}

fn is_half(name: &OsStr, starts: &[&str]) -> bool {
    let mut ends = starts.iter().filter_map(|start| name.as_encoded_bytes().strip_prefix(start.as_bytes()));
    ends.any(|end: &[u8]| end.len() == RANDOM && end.iter().all(u8::is_ascii_alphanumeric))
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, FileTimes},
        os::unix::fs::{PermissionsExt, symlink},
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

    /// As `tempfile` leaves one.
    fn half(path: &Path, age: Duration, now: SystemTime) {
        file(path, 1, age, now);
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn all_halves(top: &Path, now: SystemTime) -> usize {
        halves(top, IN_STATE, now) + halves(top, IN_CACHE, now)
    }

    #[test]
    fn nothing_that_a_link_leads_to_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (others, now) = (top.join("others"), SystemTime::now());
        let (cache, dwerg) = (top.join("thumbnails"), top.join("dwerg"));
        let (picture, left) = (others.join("a.png"), others.join(".tmpAb12Cd"));
        file(&picture, 1, DAY * 400, now);
        half(&left, DAY * 400, now);
        fs::create_dir_all(cache.join("fail")).unwrap();
        fs::create_dir(cache.join("large")).unwrap();
        symlink(&others, cache.join("normal")).unwrap();
        symlink(&others, cache.join("fail/program")).unwrap();
        fs::create_dir(&dwerg).unwrap();
        symlink(&others, dwerg.join("wallpapers")).unwrap();
        symlink(&picture, cache.join("large/b.png")).unwrap();
        symlink(&left, dwerg.join(".tmpLink12")).unwrap();
        // Either folder can be a link itself.
        let linked = top.join("linked");
        fs::create_dir(&linked).unwrap();
        ["thumbnails", "dwerg"].iter().for_each(|name| symlink(&others, linked.join(name)).unwrap());
        for folder in [&top, &linked] {
            assert_eq!((old_thumbnails(folder, now, 0), all_halves(folder, now)), (0, 0));
        }
        assert!(picture.exists() && left.exists());
    }

    /// The folder that the cache is in, or one above it, has a link in its place.
    #[test]
    fn nothing_is_deleted_where_a_link_is_in_the_way_there() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (cache, now) = (top.join("others/cache"), SystemTime::now());
        let (picture, left) = (cache.join("thumbnails/normal/a.png"), cache.join("dwerg/.tmpAb12Cd"));
        file(&picture, 1, DAY * 400, now);
        half(&left, DAY * 400, now);
        symlink(&cache, top.join("cache")).unwrap();
        symlink(top.join("others"), top.join("home")).unwrap();
        for folder in [top.join("cache"), top.join("home/cache")] {
            assert_eq!((old_thumbnails(&folder, now, 0), all_halves(&folder, now)), (0, 0));
        }
        assert!(picture.exists() && left.exists());
        assert_eq!((old_thumbnails(&cache, now, 0), all_halves(&cache, now)), (1, 1), "without a link they go");
    }

    #[test]
    fn only_files_of_ours_that_were_never_finished_go() {
        let dir = tempfile::tempdir().unwrap();
        let (dwerg, now) = (dir.path().join("dwerg"), SystemTime::now());
        let goes = [".tmpAb12Cd", ".last-settings.Ab12Cd", "wallpapers/.tmpAb12Cd"];
        // Names that only begin like ours, and ours where nothing of ours writes them.
        let stays = [
            ".tmp-budget",
            ".tmp",
            ".tmpAb12",
            ".tmpAb12Cd.txt",
            ".tmpAb-2Cd",
            ".last-settings.toml",
            ".last-settings.old",
            ".settings.toml.old.Ab12Cd",
            "session.json",
            "notes/.tmpAb12Cd",
            "notes/.tmp-budget",
            "covers/.tmpAb12Cd",
            "plugins/mine/.tmpAb12Cd",
            "wallpapers/.tmp-budget",
            "wallpapers/.last-settings.Ab12Cd",
            "wallpapers/mine/.tmpAb12Cd",
        ];
        goes.iter().chain(&stays).for_each(|name| half(&dwerg.join(name), DAY * 2, now));
        // `tempfile` makes none with these rights.
        let others =
            [(".tmpbudget", 0o644), (".last-settings.backup", 0o640), (".tmpSticky", 0o1600), (".tmpSetUid", 0o4600)];
        for (name, mode) in others {
            half(&dwerg.join(name), DAY * 2, now);
            fs::set_permissions(dwerg.join(name), fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(fs::metadata(dwerg.join(name)).unwrap().mode() & 0o7777, mode);
        }
        assert_eq!(all_halves(dir.path(), now), goes.len());
        assert!(stays.iter().chain(others.iter().map(|(name, _)| name)).all(|name| dwerg.join(name).exists()));
        assert!(!goes.iter().any(|name| dwerg.join(name).exists()));
    }

    #[test]
    fn a_file_goes_once_it_is_older_than_a_day() {
        let dir = tempfile::tempdir().unwrap();
        // Whole seconds, which every file system keeps.
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000);
        let path = dir.path().join("dwerg/.tmpAb12Cd");
        let second = Duration::from_secs(1);
        for (written, goes) in
            [(now + DAY, 0), (now, 0), (now - DAY + second, 0), (now - DAY, 0), (now - DAY - second, 1)]
        {
            half(&path, Duration::ZERO, written);
            assert_eq!(all_halves(dir.path(), now), goes);
            assert_eq!(path.exists(), goes == 0);
        }
    }

    /// One that was stopped for days, or that wrote before the clock was set right.
    #[test]
    fn a_file_that_somebody_still_writes_stays_and_gets_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let (dwerg, now) = (dir.path().join("dwerg"), SystemTime::now());
        fs::create_dir(&dwerg).unwrap();
        let old = FileTimes::new().set_modified(now - DAY * 3);
        for start in IN_STATE.1 {
            let new = tempfile::Builder::new().prefix(start).tempfile_in(&dwerg).unwrap();
            new.as_file().set_times(old).unwrap();
            assert_eq!(all_halves(dir.path(), now), 0);
            new.persist(dwerg.join("last")).unwrap();
            let left = tempfile::Builder::new().prefix(start).tempfile_in(&dwerg).unwrap();
            left.as_file().set_times(old).unwrap();
            let (_, path) = left.keep().unwrap();
            assert_eq!(all_halves(dir.path(), now), 1, "without its writer it goes");
            assert!(!path.exists());
        }
    }

    #[test]
    fn what_has_the_name_by_then_stays() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (path, now) = (top.join("dwerg/.tmpAb12Cd"), SystemTime::now());
        let name = path.file_name().unwrap();
        half(&path, DAY * 2, now);
        let folder = Top::open(&top).unwrap().inside("dwerg").unwrap();
        let file = left(&folder, name, now).unwrap();
        fs::rename(&path, top.join("dwerg/last")).unwrap();
        half(&path, Duration::ZERO, now);
        assert!(delete(&folder, name, &file).is_err());
        assert!(path.exists() && top.join("dwerg/last").exists());
        drop(file);
        half(&path, DAY * 2, now);
        let file = left(&folder, name, now).unwrap();
        delete(&folder, name, &file).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn the_names_are_those_that_the_writers_make() {
        let dir = tempfile::tempdir().unwrap();
        for start in IN_STATE.1.iter().chain(IN_CACHE.1) {
            let made = tempfile::Builder::new().prefix(start).tempfile_in(dir.path()).unwrap();
            assert!(is_half(made.path().file_name().unwrap(), &[start]));
            assert_eq!(made.as_file().metadata().unwrap().mode() & 0o777, 0o600);
        }
        let plain = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        assert!(is_half(plain.path().file_name().unwrap(), IN_CACHE.1));
    }
}
