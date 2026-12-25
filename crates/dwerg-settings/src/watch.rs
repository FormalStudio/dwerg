//! Reads the user's file again whenever it is another one, on a thread that sleeps until the kernel tells it so.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    io::{self, ErrorKind},
    mem::MaybeUninit,
    os::{fd::OwnedFd, unix::ffi::OsStrExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, eventfd, poll},
    fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags},
    io::Errno,
};

use crate::{Mistake, Origin, Settings, write::read};

/// How long nothing has to happen before the file is read, since many programs write in steps, and how long at most.
const QUIET: Duration = Duration::from_millis(50);
const LONGEST: Duration = Duration::from_secs(1);
/// How long a file has to be away or empty before the settings are the defaults: some editors take it away first.
const GONE: Duration = Duration::from_millis(300);
/// As many links as the kernel follows.
const LINKS: usize = 40;

/// What happens to a folder itself, and to what is in it. A file counts when it is closed, not while it is written.
const SELF: WatchFlags = WatchFlags::MOVE_SELF.union(WatchFlags::DELETE_SELF).union(WatchFlags::ONLYDIR);
const INSIDE: WatchFlags = WatchFlags::CLOSE_WRITE
    .union(WatchFlags::CREATE)
    .union(WatchFlags::MOVE)
    .union(WatchFlags::DELETE)
    .union(WatchFlags::ATTRIB);

/// Watches the user's file, until it is dropped.
#[derive(Debug)]
pub struct Watch {
    stop: Arc<OwnedFd>,
}

impl Watch {
    /// Reads the settings, and calls `changed` with new ones, or with other mistakes, whenever they are not the ones
    /// before. That happens on a thread of the watch's own, so `changed` hands them on.
    ///
    /// A value that is wrong stays as it was, as [`Settings::from_layers`] has it. A file that is not there is one that
    /// says nothing. The file may be a link, or in a folder that is one, and need not be there yet, nor its folder.
    /// The settings are there also when they can not be watched.
    pub fn start(
        file: &Path,
        mut changed: impl FnMut(Settings, Vec<Mistake>) + Send + 'static,
    ) -> (Settings, Vec<Mistake>, io::Result<Self>) {
        let watched = Files::new(file);
        let text = text(file);
        let (settings, mistakes) = settings_of(&text, &Settings::default());
        let mut told = (settings.clone(), mistakes.clone());
        let mut said = text.is_ok_and(|text| !text.trim().is_empty());
        let start = || {
            let mut files = watched?;
            let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?);
            let watch = Self { stop: stop.clone() };
            let run = move || {
                loop {
                    match files.next(&stop, &mut said) {
                        Ok(Some(text)) => {
                            let new = settings_of(&text, &told.0);
                            if new != told {
                                told = new.clone();
                                changed(new.0, new.1);
                            }
                        }
                        Ok(None) => return,
                        Err(error) => return tracing::error!("the settings are no longer watched: {error}"),
                    }
                }
            };
            thread::Builder::new().name("settings".into()).spawn(run)?;
            Ok(watch)
        };
        (settings, mistakes, start())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // It fails only when the number in it is as high as it goes, and then the thread is awake.
        let _ = rustix::io::write(&*self.stop, &1_u64.to_ne_bytes());
    }
}

fn settings_of(text: &io::Result<String>, last: &Settings) -> (Settings, Vec<Mistake>) {
    match text {
        Ok(text) => Settings::from_layers([(Origin::User, text.clone())], last),
        Err(error) => {
            let mistake = Mistake { origin: Origin::User, key: String::new(), line: None, error: error.to_string() };
            (last.clone(), vec![mistake])
        }
    }
}

/// What the file says, which is nothing when it is not there.
fn text(file: &Path) -> io::Result<String> {
    match read(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if file.is_symlink() {
                return Err(io::Error::new(error.kind(), "it is a link to a file that is not there"));
            }
            Ok(String::new())
        }
        read => read,
    }
}

enum Woken {
    Changed,
    Stopped,
    Late,
}

struct Files {
    file: PathBuf,
    inotify: OwnedFd,
    /// The names in each watched folder that matter.
    names: BTreeMap<i32, BTreeSet<OsString>>,
}

impl Files {
    fn new(file: &Path) -> io::Result<Self> {
        let inotify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let mut files = Self { file: std::path::absolute(file)?, inotify, names: BTreeMap::new() };
        files.follow()?;
        Ok(files)
    }

    /// Watches what decides which file it is, as that is now.
    fn follow(&mut self) -> io::Result<()> {
        let mut folders = folders(&self.file);
        for _ in 0..LINKS {
            let mut names = BTreeMap::new();
            for (folder, inside) in &folders {
                let flags = if inside.is_empty() { SELF } else { SELF | INSIDE };
                match inotify::add_watch(&self.inotify, folder, flags) {
                    Ok(watch) => drop(names.insert(watch, inside.clone())),
                    Err(Errno::NOENT | Errno::NOTDIR) => {}
                    // One that is only on the way can be closed to us.
                    Err(Errno::ACCESS) if inside.is_empty() => {}
                    Err(error) => return Err(error.into()),
                }
            }
            for old in self.names.keys().filter(|old| !names.contains_key(old)) {
                // The watch of a folder that is gone is gone too.
                let _ = inotify::remove_watch(&self.inotify, *old);
            }
            self.names = names;
            // What came in between was seen by nobody.
            let now = self::folders(&self.file);
            if now == folders {
                break;
            }
            folders = now;
        }
        Ok(())
    }

    /// Sleeps until the file may be another one, and returns what it says. Nothing when that is over. `said` is
    /// whether it said something before.
    fn next(&mut self, stop: &OwnedFd, said: &mut bool) -> io::Result<Option<io::Result<String>>> {
        if let Woken::Stopped = self.wait(stop, None)? {
            return Ok(None);
        }
        let end = Instant::now() + LONGEST;
        loop {
            loop {
                match self.wait(stop, Some(end.min(Instant::now() + QUIET)))? {
                    Woken::Changed if Instant::now() < end => {}
                    Woken::Stopped => return Ok(None),
                    _ => break,
                }
            }
            self.follow()?;
            let text = text(&self.file);
            let says = text.as_ref().map_or(true, |text| !text.trim().is_empty());
            if *said && !says && Instant::now() < end {
                match self.wait(stop, Some(Instant::now() + GONE))? {
                    Woken::Changed => continue,
                    Woken::Stopped => return Ok(None),
                    Woken::Late => {}
                }
            }
            *said = says;
            return Ok(Some(text));
        }
    }

    fn wait(&mut self, stop: &OwnedFd, until: Option<Instant>) -> io::Result<Woken> {
        loop {
            let left = until.map(|until| until.saturating_duration_since(Instant::now()));
            let left = left.map(|left| left.try_into().map_err(io::Error::other)).transpose()?;
            let mut ready = [PollFd::new(stop, PollFlags::IN), PollFd::new(&self.inotify, PollFlags::IN)];
            match poll(&mut ready, left.as_ref()) {
                Err(Errno::INTR) => continue,
                Ok(0) => return Ok(Woken::Late),
                ready => ready?,
            };
            if !ready[0].revents().is_empty() {
                return Ok(Woken::Stopped);
            }
            if self.matters()? {
                return Ok(Woken::Changed);
            }
        }
    }

    /// Takes all that the kernel has to tell, and says whether any of it is about the file.
    fn matters(&mut self) -> io::Result<bool> {
        let mut space = [MaybeUninit::uninit(); 4096];
        let mut events = inotify::Reader::new(&self.inotify, &mut space);
        let mut matters = false;
        loop {
            match events.next() {
                Ok(event) => {
                    let name = event.file_name().map(|name| OsStr::from_bytes(name.to_bytes()));
                    let lost = event.events().contains(ReadFlags::QUEUE_OVERFLOW);
                    matters |= lost
                        || match (self.names.get(&event.wd()), name) {
                            (Some(names), Some(name)) => names.contains(name),
                            // It is about the folder. One that is no longer watched ends with an event as well.
                            (watched, None) => watched.is_some(),
                            (None, _) => false,
                        };
                }
                Err(Errno::AGAIN) => return Ok(matters),
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// The folders on the way to a file, through every link, each with the names in it that can lead elsewhere: a link, the
/// file, or the first one that is not there.
fn folders(file: &Path) -> BTreeMap<PathBuf, BTreeSet<OsString>> {
    let parts = |path: &Path| path.components().map(|part| part.as_os_str().to_owned()).collect::<VecDeque<_>>();
    let (mut folders, mut left, mut at) = (BTreeMap::<_, BTreeSet<_>>::new(), parts(file), PathBuf::from("/"));
    let mut links = 0;
    while let Some(part) = left.pop_front() {
        match Path::new(&part).components().next() {
            Some(Component::RootDir) => at = PathBuf::from("/"),
            Some(Component::ParentDir) => drop(at.pop()),
            Some(Component::Normal(name)) => {
                let path = at.join(name);
                let is = path.symlink_metadata();
                if is.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
                    folders.entry(path.clone()).or_default();
                    at = path;
                    continue;
                }
                folders.entry(at.clone()).or_default().insert(name.to_owned());
                let to = is.ok().filter(|is| is.is_symlink() && links < LINKS).and_then(|_| path.read_link().ok());
                let Some(to) = to else { break };
                links += 1;
                let mut parts = parts(&to);
                parts.append(&mut left);
                left = parts;
            }
            _ => {}
        }
    }
    folders
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::symlink,
        sync::mpsc::{Receiver, RecvTimeoutError, channel},
    };

    use super::*;

    type Told = Receiver<(Settings, Vec<Mistake>)>;

    fn start(file: &Path) -> (Settings, Told, Watch) {
        let (send, told) = channel();
        let (settings, _, watch) = Watch::start(file, move |settings, mistakes| drop(send.send((settings, mistakes))));
        (settings, told, watch.unwrap())
    }

    fn next(told: &Told) -> (f64, Vec<Mistake>) {
        let (settings, mistakes) = told.recv_timeout(Duration::from_secs(20)).unwrap();
        (settings.appearance.blur, mistakes)
    }

    fn blur(value: f64) -> String {
        format!("[appearance]\nblur = {value:?}\n")
    }

    #[test]
    fn a_change_is_told_once_however_the_file_is_written() {
        let dir = tempfile::tempdir().unwrap();
        // Neither the file nor its folder is there.
        let file = dir.path().join("config/dwerg/settings.toml");
        let (settings, told, watch) = start(&file);
        assert_eq!(*settings, crate::Values::default());
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, blur(0.1)).unwrap();
        assert_eq!(next(&told), (0.1, vec![]));
        // In place, by another file with its name, and by our own writer.
        fs::write(&file, blur(0.2)).unwrap();
        assert_eq!(next(&told).0, 0.2);
        let other = file.with_file_name("other");
        fs::write(&other, blur(0.3)).unwrap();
        fs::rename(&other, &file).unwrap();
        assert_eq!(next(&told).0, 0.3);
        crate::write(&file, "appearance.blur", |_| Some(0.4.into())).unwrap();
        assert_eq!(next(&told).0, 0.4);
        // Something else in it, or beside it, is no change.
        fs::write(&file, format!("# Mine\n{}", blur(0.4))).unwrap();
        fs::write(&other, blur(0.9)).unwrap();
        assert_eq!(told.recv_timeout(GONE * 3).unwrap_err(), RecvTimeoutError::Timeout);
        drop(watch);
        assert_eq!(told.recv_timeout(Duration::from_secs(20)).unwrap_err(), RecvTimeoutError::Disconnected);
    }

    #[test]
    fn a_file_that_goes_and_comes_back_is_never_the_defaults_and_one_that_stays_away_is() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("dwerg");
        let file = folder.join("settings.toml");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, blur(0.1)).unwrap();
        let (settings, told, _watch) = start(&file);
        assert_eq!(settings.appearance.blur, 0.1);
        fs::remove_file(&file).unwrap();
        thread::sleep(QUIET * 2);
        fs::write(&file, blur(0.2)).unwrap();
        assert_eq!(next(&told).0, 0.2);
        fs::remove_file(&file).unwrap();
        assert_eq!(next(&told).0, 1.);
        fs::write(&file, blur(0.3)).unwrap();
        assert_eq!(next(&told).0, 0.3);
        // The folder as a whole.
        fs::rename(&folder, dir.path().join("away")).unwrap();
        assert_eq!(next(&told).0, 1.);
        fs::rename(dir.path().join("away"), &folder).unwrap();
        assert_eq!(next(&told).0, 0.3);
        fs::write(&file, blur(0.4)).unwrap();
        assert_eq!(next(&told).0, 0.4);
    }

    #[test]
    fn links_are_followed_and_so_is_one_that_goes_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        for (name, value) in [("one", 0.1), ("two", 0.2)] {
            fs::create_dir(path(name)).unwrap();
            fs::write(path(name).join("mine.toml"), blur(value)).unwrap();
        }
        // The folder is a link, and the file in it is one too, by a path from there.
        symlink("one", path("dwerg")).unwrap();
        symlink("mine.toml", path("one/settings.toml")).unwrap();
        symlink("../two/mine.toml", path("two/settings.toml")).unwrap();
        let (settings, told, _watch) = start(&path("dwerg/settings.toml"));
        assert_eq!(settings.appearance.blur, 0.1);
        fs::write(path("one/mine.toml"), blur(0.3)).unwrap();
        assert_eq!(next(&told).0, 0.3);
        symlink("two", path("new")).unwrap();
        fs::rename(path("new"), path("dwerg")).unwrap();
        assert_eq!(next(&told).0, 0.2);
        fs::write(path("two/mine.toml"), blur(0.4)).unwrap();
        assert_eq!(next(&told).0, 0.4);
        // A link to nothing is a mistake, and all stays as it was.
        fs::remove_file(path("two/mine.toml")).unwrap();
        let (value, mistakes) = next(&told);
        assert_eq!((value, mistakes.len()), (0.4, 1));
    }

    #[test]
    fn a_mistake_is_told_and_leaves_what_was_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let (_, told, _watch) = start(&file);
        fs::write(&file, "[appearance]\nblur = 7\ncursor-size = 48\n").unwrap();
        let (value, mistakes) = next(&told);
        assert_eq!((value, mistakes[0].line, &*mistakes[0].key), (0.1, Some(2), "appearance.blur"));
        fs::write(&file, "[appearance]\nblur = 0.5\n[dock").unwrap();
        let (value, mistakes) = next(&told);
        assert_eq!((value, mistakes[0].line, &*mistakes[0].key), (0.1, Some(3), ""));
        fs::write(&file, blur(0.2)).unwrap();
        assert_eq!(next(&told), (0.2, vec![]));
    }

    #[test]
    fn it_sleeps_while_nothing_happens() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let (_, told, _watch) = start(&file);
        fs::write(&file, blur(0.2)).unwrap();
        next(&told);
        thread::sleep(Duration::from_millis(200));
        // Tests of one process are threads as well, so all the watches there are are counted.
        let switches = || -> Vec<String> {
            let tasks = fs::read_dir("/proc/self/task").unwrap().flatten().map(|task| task.path());
            let ours =
                tasks.filter(|task| fs::read_to_string(task.join("comm")).is_ok_and(|name| name == "settings\n"));
            ours.map(|task| fs::read_to_string(task.join("status")).unwrap())
                .flat_map(|status| {
                    status.lines().filter(|line| line.contains("ctxt")).map(str::to_owned).collect::<Vec<_>>()
                })
                .collect()
        };
        let before = switches();
        assert_eq!(before.len(), 2);
        thread::sleep(Duration::from_secs(3));
        assert_eq!(switches(), before);
    }
}
