//! Reads the user's file again whenever it is another one, on a thread that sleeps until the kernel tells it so.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fs::File,
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, eventfd, poll},
    fs::{
        fstatfs,
        inotify::{self, CreateFlags, ReadFlags, WatchFlags},
    },
    io::Errno,
};

use crate::{
    Mistake, Origin, Settings,
    parse::parse,
    read::{self, Unread, keep, read_settings, text},
    write::tidy,
};

/// How long nothing has to happen before the file is read, since many programs write in steps, and how long at most.
const QUIET: Duration = Duration::from_millis(50);
const LONGEST: Duration = Duration::from_secs(1);
/// How long a file has to be away or empty before the settings are the defaults: some editors take it away first. While
/// somebody has it open to write it does not count, since a busy disk can hold them up for longer.
pub(crate) const GONE: Duration = Duration::from_millis(300);
/// How long an empty file is waited for that somebody has open to write. Some programs never close it.
const EMPTY: Duration = Duration::from_secs(10);
/// How often in that time it is looked at again, and one that is no TOML any more too: it may be half written.
const LOOKS: u32 = 3;
/// How long after an error it is tried again, which is twice as long after each one up to the longest.
const AGAIN: Duration = Duration::from_millis(250);
const LAST_AGAIN: Duration = Duration::from_secs(60);
/// The same number on all that Dwerg runs on, and missing in `libc`.
const F_SETSIG: libc::c_int = 10;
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
    /// A value that is wrong stays as it was, as [`Settings::from_layers`] has it. At a login that is what it was before
    /// that: `kept` is the file of [`kept_file`](crate::kept_file), and the thread writes it. A file that is not there is
    /// one that says nothing. The file may be a link, or in a folder that is one, and need not be there yet, nor its
    /// folder. While it can not be read or watched that is tried again, at longer and longer steps up to a minute. The
    /// error is that of the thread, without which nothing is told. A [`write`](fn@crate::write) that a crash cut off is
    /// tidied up here.
    pub fn start(
        file: &Path,
        kept: Option<PathBuf>,
        mut changed: impl FnMut(Settings, Vec<Mistake>) + Send + 'static,
    ) -> (Settings, Vec<Mistake>, io::Result<Self>) {
        Self::follow(file, kept, false, move |_, settings, mistakes| changed(settings, mistakes))
    }

    /// A writer can have seen an intermediate value, even if a later read matches the last notification.
    /// Report every read and when it started, since parsing can outlast the next write.
    pub fn start_timed(
        file: &Path,
        kept: Option<PathBuf>,
        changed: impl FnMut(Instant, Settings, Vec<Mistake>) + Send + 'static,
    ) -> (Settings, Vec<Mistake>, io::Result<Self>) {
        Self::follow(file, kept, true, changed)
    }

    fn follow(
        file: &Path,
        kept: Option<PathBuf>,
        every_read: bool,
        mut changed: impl FnMut(Instant, Settings, Vec<Mistake>) + Send + 'static,
    ) -> (Settings, Vec<Mistake>, io::Result<Self>) {
        let found = tidy(file).unwrap_or_else(|error| {
            tracing::warn!("{}: {error}", file.display());
            Vec::new()
        });
        // The file is watched first and read then, so that no change is between the two.
        let files = Files::new(file);
        let (settings, mut mistakes) = read_settings(file, kept.as_deref());
        let mut told = (settings.clone(), mistakes.clone());
        let start = || {
            let mut files = files?;
            let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?);
            let watch = Self { stop: stop.clone() };
            let run = move || {
                let keep = |settings: &Settings| {
                    if let Some(Err(error)) = kept.as_deref().map(|kept| keep(kept, settings)) {
                        tracing::warn!("the settings are not kept: {error}");
                    }
                };
                keep(&told.0);
                while let Some((started, text)) = files.next(&stop, is_written) {
                    let new = read::layered(&files.file, text, &told.0);
                    let different = new != told;
                    if different {
                        told = new.clone();
                        keep(&new.0);
                    }
                    if different || every_read {
                        changed(started, new.0, new.1);
                    }
                }
            };
            thread::Builder::new().name("settings".into()).spawn(run)?;
            Ok(watch)
        };
        let watch = start();
        mistakes.extend(found.into_iter().map(|found| Mistake {
            origin: Origin::User,
            key: String::new(),
            line: None,
            error: format!("a crash cut off a change, and what another program had saved is in {}", found.display()),
        }));
        (settings, mistakes, watch)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // It fails only when the number in it is as high as it goes, and then the thread is awake.
        let _ = rustix::io::write(&*self.stop, &1_u64.to_ne_bytes());
    }
}

enum Woken {
    Changed,
    Stopped,
    Late,
}

struct Files {
    file: PathBuf,
    /// Nothing when it was not to be had, or is broken.
    inotify: Option<OwnedFd>,
    /// The names in each watched folder that matter.
    names: BTreeMap<i32, BTreeSet<OsString>>,
    /// Whether the file said something when it was read last.
    said: bool,
    /// Whether it was a text that can be read, then.
    whole: bool,
    /// How long it is until the next try, while something is in the way that no event tells the end of.
    again: Option<Duration>,
}

impl Files {
    fn new(file: &Path) -> io::Result<Self> {
        let file = std::path::absolute(file)?;
        // It may be that nobody could read it, so until it was read here it is taken for one that said something.
        let mut files = Self { file, inotify: None, names: BTreeMap::new(), said: true, whole: true, again: None };
        let followed = files.follow();
        files.tried(followed.err());
        Ok(files)
    }

    /// Has the next try later than the last one after an error, and none without one.
    fn tried(&mut self, error: Option<io::Error>) {
        self.again = error.map(|error| match self.again {
            None => {
                tracing::error!("{}: {error}, which is tried again", self.file.display());
                AGAIN
            }
            Some(last) => LAST_AGAIN.min(last * 2),
        });
    }

    fn follow(&mut self) -> io::Result<()> {
        self.follow_from(folders(&self.file))
    }

    /// Watches what decides which file it is, as that is now. `folders` are those that did a moment ago.
    fn follow_from(&mut self, mut folders: BTreeMap<PathBuf, BTreeSet<OsString>>) -> io::Result<()> {
        let inotify = match &self.inotify {
            Some(inotify) => inotify,
            None => {
                self.names.clear();
                self.inotify.insert(inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?)
            }
        };
        let mut failed = None;
        for _ in 0..LINKS {
            let mut names = BTreeMap::new();
            failed = None;
            for (folder, inside) in &folders {
                let flags = if inside.is_empty() { SELF } else { SELF | INSIDE };
                match inotify::add_watch(inotify, folder, flags) {
                    Ok(watch) => drop(names.insert(watch, inside.clone())),
                    Err(Errno::NOENT | Errno::NOTDIR) => {}
                    // One that is only on the way can be closed to us.
                    Err(Errno::ACCESS) if inside.is_empty() => {}
                    Err(error) => failed = Some(error.into()),
                }
            }
            for old in self.names.keys().filter(|old| !names.contains_key(old)) {
                // The watch of a folder that is gone is gone too.
                let _ = inotify::remove_watch(inotify, *old);
            }
            self.names = names;
            // What came in between was seen by nobody.
            let now = self::folders(&self.file);
            if now == folders {
                break;
            }
            folders = now;
        }
        failed.map_or(Ok(()), Err)
    }

    /// Sleeps until the file may be another one, and returns what it says. Nothing when that is over.
    fn next(
        &mut self,
        stop: &Arc<OwnedFd>,
        is_written: impl Fn(&Path) -> bool,
    ) -> Option<(Instant, Result<String, Unread>)> {
        let again = self.again.map(|again| Instant::now() + again);
        if let Woken::Stopped = self.wait(stop, again) {
            return None;
        }
        let end = Instant::now() + LONGEST;
        let mut looks = 0;
        let mut since = None;
        loop {
            loop {
                match self.wait(stop, Some(Instant::now() + QUIET)) {
                    Woken::Changed if Instant::now() < end => {}
                    Woken::Stopped => return None,
                    _ => break,
                }
            }
            let followed = self.follow();
            let started = Instant::now();
            let text = text(&self.file);
            let says = text.as_ref().map_or(true, |text| !text.trim().is_empty());
            let whole = match &text {
                Ok(text) => parse(text).is_ok(),
                // The end can be in the middle of a letter.
                Err(unread) => unread.error.kind() != io::ErrorKind::InvalidData,
            };
            // Also after the longest time: who writes without a pause may just have emptied it.
            let since = *since.get_or_insert_with(Instant::now);
            // A mistake that is told leaves the settings as they are, and an empty file takes them all away.
            let left = if whole { EMPTY } else { LONGEST }.saturating_sub(since.elapsed());
            let doubt = (self.said && !says || self.whole && !whole) && !left.is_zero();
            if doubt {
                // Who writes through another name of it ends without an event here, so that is not waited for alone. One that
                // ended since the file was read has left an event.
                let written = is_written(&self.file);
                match self.wait(stop, Some(Instant::now() + if written { left.min(LONGEST) } else { Duration::ZERO })) {
                    Woken::Stopped => return None,
                    Woken::Changed => continue,
                    Woken::Late if written => continue,
                    Woken::Late => {}
                }
            }
            if doubt && looks < LOOKS {
                looks += 1;
                let next = Instant::now() + GONE / LOOKS;
                loop {
                    match self.wait(stop, Some(next)) {
                        Woken::Changed => {}
                        Woken::Stopped => return None,
                        Woken::Late => break,
                    }
                }
                continue;
            }
            (self.said, self.whole) = (says, whole);
            // The system's own errors can pass without an event, unlike what is wrong with the file.
            let system = |unread: &Unread| unread.error.raw_os_error().map(io::Error::from_raw_os_error);
            self.tried(followed.err().or_else(|| system(text.as_ref().err()?)));
            return Some((started, text));
        }
    }

    fn wait(&mut self, stop: &Arc<OwnedFd>, until: Option<Instant>) -> Woken {
        match self.try_wait(stop, until) {
            Ok(woken) => woken,
            Err(error) => {
                // It is made anew by the next `follow`, and what it had to tell may be lost.
                self.inotify = None;
                self.tried(Some(error));
                thread::sleep(self.again.unwrap_or(AGAIN));
                // Without a poll that works this is how the end is seen.
                if Arc::strong_count(stop) == 1 { Woken::Stopped } else { Woken::Late }
            }
        }
    }

    fn try_wait(&mut self, stop: &OwnedFd, until: Option<Instant>) -> io::Result<Woken> {
        loop {
            let left = until.map(|until| until.saturating_duration_since(Instant::now()));
            let left = left.map(|left| left.try_into().map_err(io::Error::other)).transpose()?;
            let mut ready = vec![PollFd::new(stop, PollFlags::IN)];
            ready.extend(self.inotify.as_ref().map(|inotify| PollFd::new(inotify, PollFlags::IN)));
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
        let Some(inotify) = &self.inotify else { return Ok(false) };
        let mut space = [MaybeUninit::uninit(); 4096];
        let mut events = inotify::Reader::new(inotify, &mut space);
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
    let mut all = one_path(file);
    for (_, path) in read::declarations(file) {
        for (dir, names) in one_path(&path) {
            all.entry(dir).or_default().extend(names);
        }
    }
    all
}

fn one_path(file: &Path) -> BTreeMap<PathBuf, BTreeSet<OsString>> {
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

/// Whether somebody has the file open to write. An event would come too late: the kernel sends it when the file has been
/// emptied, and on a busy disk that can take long. What it does tell at once is that nobody can be promised a file that
/// stays as it is. It tells that only to the owner, so of the files of others this knows nothing.
fn is_written(file: &Path) -> bool {
    read::open(file).is_ok_and(|file| has_writer(&file))
}

fn has_writer(file: &File) -> bool {
    if !fstatfs(file).is_ok_and(|on| promises(on.f_type as u32)) {
        return false;
    }
    let asked = lease(file, libc::F_RDLCK);
    if asked.is_ok() {
        // A program that another thread starts at this moment has the file as well, so the end of ours is not the promise's.
        let _ = lease(file, libc::F_UNLCK);
    }
    asked.is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
}

/// Whether a file system, by its number, refuses the promise only for a writer. The clients of NFS and SMB also do when their
/// server has not given them the file, and with FUSE it is for the program behind it.
fn promises(system: u32) -> bool {
    const NFS: u32 = 0x6969;
    const SMB: [u32; 3] = [0x517b, 0xff53_4d42, 0xfe53_4d42];
    const FUSE: u32 = 0x6573_5546;
    system != NFS && system != FUSE && !SMB.contains(&system)
}

/// Asks to be told before somebody changes the file, or takes that back.
fn lease(file: &File, kind: libc::c_int) -> io::Result<()> {
    let ask = |what, value: libc::c_int| {
        // SAFETY: neither of the two requests takes a pointer, and the descriptor is that of an open file.
        match unsafe { libc::fcntl(file.as_raw_fd(), what, value) } {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    };
    // Who opens it to write in the meantime makes the kernel send a signal, and the usual one ends the process.
    ask(F_SETSIG, libc::SIGURG)?;
    ask(libc::F_SETLEASE, kind)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
        sync::{
            atomic::{AtomicI32, Ordering},
            mpsc::{Receiver, RecvTimeoutError, channel},
        },
    };

    use super::*;

    type Told = Receiver<(Settings, Vec<Mistake>)>;

    fn start(file: &Path) -> (Settings, Told, Watch) {
        let (send, told) = channel();
        let (settings, _, watch) =
            Watch::start(file, None, move |settings, mistakes| drop(send.send((settings, mistakes))));
        (settings, told, watch.unwrap())
    }

    #[test]
    fn a_writer_hears_the_value_put_back_between_notifications() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.4)).unwrap();
        let (send, told) = channel();
        let (before, _, watch) = Watch::start_timed(&file, None, move |_, settings, mistakes| {
            let _ = send.send((settings, mistakes));
        });
        let _watch = watch.unwrap();
        // Only the final close reaches the watch, as when two writes are coalesced.
        let mut writer = File::create(&file).unwrap();
        writer.write_all(blur(0.8).as_bytes()).unwrap();
        assert_eq!(read_settings(&file, None).0.appearance.blur, 0.8);
        use std::io::Seek;
        writer.rewind().unwrap();
        writer.write_all(blur(0.4).as_bytes()).unwrap();
        drop(writer);
        assert_eq!(next(&told), (before.appearance.blur, vec![]));
    }

    /// Also tells the number of the watch's thread. Tests of one process are threads as well.
    fn start_with_thread(file: &Path) -> (Told, Arc<AtomicI32>, Watch) {
        let ((send, told), thread) = (channel(), Arc::new(AtomicI32::new(0)));
        let own = thread.clone();
        let (_, _, watch) = Watch::start(file, None, move |settings, mistakes| {
            own.store(rustix::thread::gettid().as_raw_nonzero().get(), Ordering::Release);
            let _ = send.send((settings, mistakes));
        });
        (told, thread, watch.unwrap())
    }

    /// Waits until the thread sleeps, which has told something, and sees that it goes on with that.
    fn sleeps(thread: &AtomicI32) {
        let status = format!("/proc/self/task/{}/status", thread.load(Ordering::Acquire));
        let switches = || -> Vec<String> {
            let status = fs::read_to_string(&status).unwrap();
            status.lines().filter(|line| line.contains("ctxt")).map(str::to_owned).collect()
        };
        let mut before = switches();
        for _ in 0..100 {
            thread::sleep(Duration::from_millis(200));
            let last = std::mem::replace(&mut before, switches());
            if last == before {
                break;
            }
        }
        assert_eq!(before.len(), 2);
        thread::sleep(Duration::from_secs(3));
        assert_eq!(switches(), before);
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
        let mut values = (20..40).map(|value| f64::from(value) / 100.);
        // One that was away for too long, as on a busy computer, says nothing.
        let was_in_time = values.any(|value| {
            let gone = Instant::now();
            fs::remove_file(&file).unwrap();
            thread::sleep(QUIET * 2);
            fs::write(&file, blur(value)).unwrap();
            if gone.elapsed() < GONE {
                assert_eq!(next(&told).0, value);
                return true;
            }
            while next(&told).0 != value {}
            false
        });
        assert!(was_in_time, "nothing here is ever in time");
        fs::remove_file(&file).unwrap();
        assert_eq!(next(&told).0, 1.);
        fs::write(&file, blur(0.5)).unwrap();
        assert_eq!(next(&told).0, 0.5);
        // The folder as a whole.
        fs::rename(&folder, dir.path().join("away")).unwrap();
        assert_eq!(next(&told).0, 1.);
        fs::rename(dir.path().join("away"), &folder).unwrap();
        assert_eq!(next(&told).0, 0.5);
        fs::write(&file, blur(0.6)).unwrap();
        assert_eq!(next(&told).0, 0.6);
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
        assert_eq!((value, mistakes[0].line, &*mistakes[0].key), (0.1, Some(3), ""), "all of it stays");
        fs::write(&file, blur(0.2)).unwrap();
        assert_eq!(next(&told), (0.2, vec![]));
    }

    /// Runs as somebody whom the mode of a file stops, which it does not do with the administrator, as whom the tests run
    /// in their container.
    fn as_a_user<T: Send>(run: impl FnOnce() -> T + Send) -> T {
        thread::scope(|scope| {
            let run = || {
                if rustix::process::geteuid().is_root() {
                    rustix::thread::set_thread_uid(rustix::fs::Uid::from_raw(65534)).unwrap();
                }
                run()
            };
            scope.spawn(run).join().unwrap()
        })
    }

    /// A folder that everybody may use.
    fn open_folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        mode(dir.path(), 0o777);
        dir
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_file_that_can_not_be_read_for_a_while_is_followed_when_it_can() {
        let dir = open_folder();
        let folder = dir.path().join("dwerg");
        let file = folder.join("settings.toml");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, blur(0.1)).unwrap();
        mode(&folder, 0o755);
        let (settings, told, _watch) = as_a_user(|| start(&file));
        assert_eq!(settings.appearance.blur, 0.1);
        // The file, whose mode is an event.
        mode(&file, 0);
        let (value, mistakes) = next(&told);
        assert_eq!((value, mistakes.len()), (0.1, 1));
        fs::write(&file, blur(0.2)).unwrap();
        mode(&file, 0o644);
        assert_eq!(next(&told), (0.2, vec![]));
        // Its folder, whose mode is none.
        mode(&folder, 0);
        fs::write(&file, blur(0.3)).unwrap();
        let (value, mistakes) = next(&told);
        assert_eq!((value, mistakes.len()), (0.2, 1));
        mode(&folder, 0o755);
        assert_eq!(next(&told), (0.3, vec![]));
        fs::write(&file, blur(0.4)).unwrap();
        assert_eq!(next(&told).0, 0.4);
    }

    #[test]
    fn another_mode_alone_is_a_change() {
        let dir = open_folder();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        mode(&file, 0);
        let (settings, told, _watch) = as_a_user(|| start(&file));
        assert_eq!(settings.appearance.blur, 1.);
        // Nothing is tried again before the first event, so only this one can have it read.
        mode(&file, 0o644);
        assert_eq!(next(&told), (0.1, vec![]));
    }

    #[test]
    fn tries_come_later_and_later_and_end_with_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Files::new(&dir.path().join("settings.toml")).unwrap();
        assert_eq!(files.again, None);
        let mut steps = Vec::new();
        for _ in 0..11 {
            files.tried(Some(io::ErrorKind::Other.into()));
            steps.extend(files.again.map(|again| again.as_millis()));
        }
        assert_eq!((steps[..3].to_vec(), steps[10]), (vec![250, 500, 1000], 60_000));
        files.tried(None);
        assert_eq!(files.again, None);
    }

    /// The kernel's queue is gone, as with too many open files at the start.
    #[test]
    fn a_watch_that_breaks_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let mut files = Files::new(&file).unwrap();
        files.inotify = Some(fs::File::open(dir.path()).unwrap().into());
        fs::write(&file, blur(0.1)).unwrap();
        let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC).unwrap());
        let _watch = Watch { stop: stop.clone() };
        assert_eq!(files.next(&stop, is_written).unwrap().1.unwrap(), blur(0.1));
        fs::write(&file, blur(0.2)).unwrap();
        assert_eq!(files.next(&stop, is_written).unwrap().1.unwrap(), blur(0.2));
    }

    #[test]
    fn a_link_that_changes_while_it_is_followed_is_followed_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        for name in ["one", "two"] {
            fs::create_dir(path(name)).unwrap();
        }
        symlink("one", path("dwerg")).unwrap();
        let file = path("dwerg/settings.toml");
        let before = folders(&file);
        let mut files = Files::new(&file).unwrap();
        fs::remove_file(path("dwerg")).unwrap();
        symlink("two", path("dwerg")).unwrap();
        files.follow_from(before).unwrap();
        assert!(files.matters().unwrap(), "the link is another one");
        fs::write(path("two/settings.toml"), blur(0.1)).unwrap();
        assert!(files.matters().unwrap(), "and what is in the other folder counts");
    }

    #[test]
    fn a_file_that_is_written_in_two_steps_is_told_once_and_one_that_stays_half_is_too() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.9)).unwrap();
        let (_, told, _watch) = start(&file);
        let mut values = (10..90).map(|value| f64::from(value) / 100.);
        for half in [&b""[..], b"[appearance]\nblur = ", b"# ma\xc3"] {
            // On a busy computer the second step can be too late.
            let was_in_time = values.by_ref().take(20).any(|value| {
                let begun = Instant::now();
                fs::write(&file, half).unwrap();
                thread::sleep(QUIET * 3);
                fs::write(&file, blur(value)).unwrap();
                if begun.elapsed() < GONE {
                    assert_eq!(next(&told), (value, vec![]), "{half:?}");
                    return true;
                }
                while next(&told).0 != value {}
                false
            });
            assert!(was_in_time, "nothing here is ever in time");
            fs::write(&file, half).unwrap();
            let (value, mistakes) = next(&told);
            assert_eq!((value == 1., mistakes.is_empty()), (half.is_empty(), half.is_empty()), "{half:?}");
            fs::write(&file, blur(0.9)).unwrap();
            assert_eq!(next(&told), (0.9, vec![]));
        }
    }

    /// As on a busy disk, between the two steps of an editor that writes in place.
    #[test]
    fn a_file_that_somebody_empties_is_waited_for_until_it_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let (_, told, _watch) = start(&file);
        let mut writer = File::create(&file).unwrap();
        // Wakes it, and says nothing about the writer.
        mode(&file, 0o600);
        assert_eq!(told.recv_timeout(LONGEST + GONE * 3).unwrap_err(), RecvTimeoutError::Timeout);
        writer.write_all(blur(0.2).as_bytes()).unwrap();
        drop(writer);
        assert_eq!(next(&told), (0.2, vec![]));
        // Whoever closes it as it is means it.
        drop(File::create(&file).unwrap());
        assert_eq!(next(&told).0, 1.);
    }

    #[test]
    fn a_program_that_never_closes_the_file_is_not_waited_for_without_an_end() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let (told, thread, _watch) = start_with_thread(&file);
        let _editor = File::options().append(true).open(&file).unwrap();
        for (text, value, least) in [("[appearance]\nblur = ", 0.1, LONGEST), ("", 1., EMPTY)] {
            let begin = Instant::now();
            fs::write(&file, text).unwrap();
            let (now, mistakes) = next(&told);
            assert_eq!((now, mistakes.len()), (value, usize::from(!text.is_empty())), "{text:?}");
            assert!(begin.elapsed() >= least, "{text:?}: {:?}", begin.elapsed());
            sleeps(&thread);
        }
    }

    /// The writer ends just when it was asked for, after the file was empty as often as it is looked at.
    #[test]
    fn a_writer_that_ends_after_the_file_was_read_is_heard_of() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let mut files = Files::new(&file).unwrap();
        let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC).unwrap());
        fs::write(&file, "").unwrap();
        let asked = std::cell::Cell::new(0);
        let ends = |file: &Path| {
            asked.set(asked.get() + 1);
            if asked.get() == LOOKS + 1 {
                fs::write(file, blur(0.2)).unwrap();
            }
            false
        };
        assert_eq!(files.next(&stop, ends).unwrap().1.unwrap(), blur(0.2));
        assert_eq!(asked.get(), LOOKS + 1);
    }

    #[test]
    fn a_writer_is_known_from_everything_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::write(path("file"), "").unwrap();
        assert!(!is_written(&path("file")));
        let writer = File::options().append(true).open(path("file")).unwrap();
        assert!(is_written(&path("file")));
        drop(writer);
        assert!(!is_written(&path("file")));
        // What has no such promise has an error too, and what is not there or never ends to open.
        rustix::fs::mknodat(rustix::fs::CWD, path("pipe"), rustix::fs::FileType::Fifo, 0o600.into(), 0).unwrap();
        for other in [Path::new("/dev/null"), &path("none"), &path("pipe")] {
            assert!(!is_written(other), "{}", other.display());
        }
        // Ext4, Btrfs, XFS and tmpfs, then NFS, SMB in its three versions and FUSE.
        assert!([0xef53, 0x9123_683e, 0x5846_5342, 0x0102_1994].into_iter().all(promises));
        assert!(![0x6969, 0x517b, 0xff53_4d42, 0xfe53_4d42, 0x6573_5546].into_iter().any(promises));
    }

    /// The kernel sends the signal here, and it would end the process.
    #[test]
    fn whoever_opens_the_file_while_it_is_asked_about_is_no_harm() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, "").unwrap();
        let write = || {
            let flags = rustix::fs::OFlags::NONBLOCK.bits().cast_signed();
            File::options().append(true).custom_flags(flags).open(&path)
        };
        let file = read::open(&path).unwrap();
        lease(&file, libc::F_RDLCK).unwrap();
        assert_eq!(write().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        lease(&file, libc::F_UNLCK).unwrap();
        // A child that was started in between still has it open.
        assert!(!has_writer(&file));
        write().unwrap();
    }

    #[test]
    fn a_file_that_is_written_all_the_time_is_read_after_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let (_, told, _watch) = start(&file);
        let end = Instant::now() + Duration::from_secs(20);
        let mut first = None;
        while Instant::now() < end && first.is_none() {
            fs::write(&file, blur(0.2)).unwrap();
            thread::sleep(QUIET / 10);
            first = told.try_recv().ok();
        }
        assert_eq!(first.map(|(settings, _)| settings.appearance.blur), Some(0.2));
    }

    #[test]
    fn more_events_than_the_kernel_keeps_are_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Files::new(&dir.path().join("settings.toml")).unwrap();
        let others = ["a", "b"].map(|name| dir.path().join(name));
        others.iter().for_each(|other| fs::write(other, "").unwrap());
        assert!(!files.matters().unwrap(), "others are none of ours");
        let most: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap().trim().parse().unwrap();
        for number in 0..=most {
            mode(&others[number % 2], 0o600);
        }
        assert!(files.matters().unwrap());
    }

    #[test]
    fn it_sleeps_while_nothing_happens() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, blur(0.1)).unwrap();
        let (told, thread, _watch) = start_with_thread(&file);
        fs::write(&file, blur(0.2)).unwrap();
        next(&told);
        sleeps(&thread);
    }
}

#[test]
fn managers_reload_without_owning_the_users_overrides() {
    use std::{fs, os::unix::fs::symlink, sync::mpsc};
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("settings.toml");
    let fspec = dir.path().join("fspec.toml");
    let hm = dir.path().join("home-manager.toml");
    fs::write(&fspec, "workspaces.names=['Code']\nwindows.pointer-follows-focus=true").unwrap();
    let (tx, rx) = mpsc::channel();
    let (initial, errors, _watch) = Watch::start(&user, None, move |s, e| tx.send((s, e)).unwrap());
    assert!(errors.is_empty());
    assert_eq!(initial.origin("workspaces.names"), &Origin::Managed("fspec"));
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap().0;
    let store = dir.path().join("store");
    fs::write(&store, "workspaces.names=['Web']").unwrap();
    symlink(&store, &hm).unwrap();
    assert_eq!(next().origin("workspaces.names"), &Origin::Managed("Home Manager"));
    crate::write(&user, "workspaces.names", |old| {
        assert_eq!(old.unwrap().as_array().unwrap()[0].as_str(), Some("Web"));
        Some(vec!["Mine"].into())
    })
    .unwrap();
    assert_eq!(next().origin("workspaces.names"), &Origin::User);
    crate::write(&user, "workspaces.names", |_| None).unwrap();
    assert_eq!(next().origin("workspaces.names"), &Origin::Managed("Home Manager"));
    fs::remove_file(hm).unwrap();
    let restored = next();
    assert!(restored.windows.pointer_follows_focus);
    assert_eq!(restored.origin("workspaces.names"), &Origin::Managed("fspec"));
    assert_eq!(fs::read_to_string(store).unwrap(), "workspaces.names=['Web']");
}
