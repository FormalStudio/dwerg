//! The lock that KDE's and Qt's own programs take before they write in a settings file.
//!
//! It is a file beside the other one with `.lock` after its name, which is there for as long as somebody writes. KConfig and
//! `QSettings` make it, read the settings again, put their own keys among them and take the lock away. In it are lines with
//! the number and the name of the process, the host, the machine and the start of it. Whoever has it also has it locked for
//! the kernel.
//!
//! One that another program has left stays, however old it is: between a look at it and its removal somebody else can have
//! made a new one with the same name. KDE's and Qt's programs clear it before they next write.

use std::{
    fs::{self, File, Metadata, TryLockError},
    io::{self, ErrorKind, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use super::{LETTERS, unused};

/// How long somebody else may have what Dwerg needs, all files of one turn together.
pub(super) const WAIT: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(10);

/// Tries it until then, and at least once. Returns whether the lock is had.
pub(super) fn locked(until: Instant, attempt: impl Fn() -> Result<(), TryLockError>) -> io::Result<bool> {
    loop {
        match attempt() {
            Err(TryLockError::WouldBlock) if Instant::now() >= until => return Ok(false),
            Err(TryLockError::WouldBlock) => thread::sleep(PAUSE),
            done => return done.map(|()| true).map_err(Into::into),
        }
    }
}

pub(super) fn late(what: &Path) -> io::Error {
    io::Error::new(ErrorKind::TimedOut, format!("another program has {}", what.display()))
}

/// Nobody else writes in the file for as long as this lives.
#[derive(Debug)]
pub(super) struct Lock {
    path: PathBuf,
    held: File,
}

impl Lock {
    /// Waits until then for whoever has it now.
    pub(super) fn take(file: &Path, until: Instant) -> io::Result<Self> {
        let mut path = file.as_os_str().to_owned();
        path.push(".lock");
        let path = PathBuf::from(path);
        // It gets its name only once it is locked and written, so that nobody ever sees one of Dwerg's that is not.
        let mut new = unused(&path, LETTERS)?;
        new.as_file().try_lock()?;
        new.write_all(owner().as_bytes())?;
        loop {
            match new.persist_noclobber(&path) {
                Ok(held) => return Ok(Self { path, held }),
                Err(error) if error.error.kind() != ErrorKind::AlreadyExists => return Err(error.error),
                Err(error) => new = error.file,
            }
            // One that cannot be looked at is somebody's.
            if let Ok(Some(left)) = open(&path).and_then(|there| Self::left(&path, there)) {
                return Ok(left);
            }
            if Instant::now() >= until {
                return Err(late(&path));
            }
            thread::sleep(PAUSE);
        }
    }

    /// Goes on with `there` if a Dwerg that was killed has left it, since on a system without KDE nobody else ever would clear
    /// that. It is not made anew: nobody who respects the kernel's lock can take the name away between that and the look at it.
    /// The process that is named in it has ended, but to remove it for that takes the kernel's lock as well.
    fn left(path: &Path, there: File) -> io::Result<Option<Self>> {
        if !there.metadata()?.is_file() || there.try_lock().is_err() {
            return Ok(None);
        }
        let is_ours = io::read_to_string(&there)?.lines().nth(1).is_some_and(|program| program.starts_with("dwerg"));
        Ok((is_ours && is_at(path, &there)?).then(|| Self { path: path.to_owned(), held: there }))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // The kernel's lock goes after the name, so that nobody takes this for one that was left.
        if is_at(&self.path, &self.held).unwrap_or(false) {
            fs::remove_file(&self.path).ok();
        }
    }
}

/// Whether the path itself still names this file, which a link to it does not.
fn is_at(path: &Path, held: &File) -> io::Result<bool> {
    let number = |file: Metadata| (file.dev(), file.ino());
    Ok(number(fs::symlink_metadata(path)?) == number(held.metadata()?))
}

/// Linux waits for the other end of a pipe only if it is opened for one of the two.
fn open(path: &Path) -> io::Result<File> {
    File::options().read(true).write(true).open(path)
}

/// What is written in it. The name of the program is the one that Qt compares.
fn owner() -> String {
    let line = |file: &str| fs::read_to_string(file).unwrap_or_default().trim().to_owned();
    let program = fs::read_link("/proc/self/exe").unwrap_or_default();
    let program = program.file_name().unwrap_or_default().to_string_lossy();
    // The kernel says so of a program that an update has replaced.
    let program = program.strip_suffix(" (deleted)").unwrap_or(&program);
    let [host, machine, boot] =
        ["/proc/sys/kernel/hostname", "/etc/machine-id", "/proc/sys/kernel/random/boot_id"].map(line);
    format!("{}\n{program}\n{host}\n{machine}\n{boot}\n", std::process::id())
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::fs::symlink,
        sync::mpsc::{TryRecvError, channel},
        time::SystemTime,
    };

    use super::*;

    const OF_KATE: &str = "1\nkate\n\n\n\n";
    const OF_DWERG: &str = "1\ndwerg-shell\n\n\n\n";

    fn soon() -> Instant {
        Instant::now() + Duration::from_millis(200)
    }

    /// Tries to have it in a thread of its own, since that may never end. Returns nothing then.
    fn take(file: &Path) -> Option<Result<(), ErrorKind>> {
        let (to, from) = channel();
        let file = file.to_owned();
        thread::spawn(move || to.send(Lock::take(&file, soon()).map(drop).map_err(|error| error.kind())).ok());
        from.recv_timeout(WAIT).ok()
    }

    fn paths(folder: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        (folder.path().join("kdeglobals"), folder.path().join("kdeglobals.lock"))
    }

    #[test]
    fn it_is_written_and_locked_when_it_gets_its_name_and_gone_afterwards() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (file, path) = paths(&folder);
        let lock = Lock::take(&file, soon())?;
        let text = fs::read_to_string(&path)?;
        let lines: Vec<_> = text.lines().collect();
        assert_eq!((lines.len(), lines[0]), (5, &*std::process::id().to_string()));
        assert!(std::env::current_exe()?.ends_with(lines[1]));
        assert!(matches!(File::open(&path)?.try_lock(), Err(TryLockError::WouldBlock)));
        assert_eq!(take(&file), Some(Err(ErrorKind::TimedOut)));
        assert_eq!(fs::read_to_string(&path)?, text);
        drop(lock);
        assert_eq!(fs::read_dir(folder.path())?.count(), 0);
        Ok(())
    }

    /// Its owner has ended long ago, and while Dwerg waits a cleaner takes it away and an app makes its own.
    #[test]
    fn one_of_another_program_stays_and_so_does_the_one_that_follows_it() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (file, path) = paths(&folder);
        for text in [OF_KATE, ""] {
            fs::write(&path, text)?;
            File::options().write(true).open(&path)?.set_modified(SystemTime::UNIX_EPOCH)?;
            let first = File::open(&path)?;
            assert_eq!(take(&file), Some(Err(ErrorKind::TimedOut)));
            assert!(is_at(&path, &first)?, "{text:?} stays");
            let waits = thread::spawn({
                let file = file.clone();
                move || Lock::take(&file, soon()).map(drop).map_err(|error| error.kind())
            });
            thread::sleep(PAUSE * 3);
            // From one name to the other in a single step, as Dwerg could have it in between.
            let next = folder.path().join("next");
            fs::write(&next, OF_KATE)?;
            let second = File::open(&next)?;
            second.try_lock()?;
            fs::rename(&next, &path)?;
            assert!(matches!(waits.join(), Ok(Err(ErrorKind::TimedOut))));
            assert!(is_at(&path, &second)?, "the one after {text:?} stays");
            fs::remove_file(&path)?;
        }
        Ok(())
    }

    #[test]
    fn one_that_a_dwerg_has_left_is_gone_on_with() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (file, path) = paths(&folder);
        fs::write(&path, OF_DWERG)?;
        let left = File::open(&path)?;
        left.try_lock()?;
        assert_eq!(take(&file), Some(Err(ErrorKind::TimedOut)), "that one still runs");
        assert!(is_at(&path, &left)?);
        left.unlock()?;
        let lock = Lock::take(&file, soon())?;
        assert!(is_at(&path, &left)?, "the name was never free");
        assert!(matches!(left.try_lock(), Err(TryLockError::WouldBlock)));
        drop(lock);
        assert_eq!(fs::read_dir(folder.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn one_that_was_made_after_dwergs_was_opened_stays() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (_, path) = paths(&folder);
        fs::write(&path, OF_DWERG)?;
        let left = open(&path)?;
        fs::remove_file(&path)?;
        fs::write(&path, OF_KATE)?;
        let theirs = File::open(&path)?;
        assert!(Lock::left(&path, left)?.is_none());
        assert!(is_at(&path, &theirs)?);
        assert!(theirs.try_lock().is_ok(), "its owner can lock it");
        Ok(())
    }

    #[test]
    fn neither_a_link_nor_a_pipe_in_its_place_is_followed_or_waited_for() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (file, path) = paths(&folder);
        let [other, pipe] = ["other", "pipe"].map(|name| folder.path().join(name));
        fs::write(&other, OF_DWERG)?;
        rustix::fs::mknodat(rustix::fs::CWD, &pipe, rustix::fs::FileType::Fifo, 0o600.into(), 0)?;
        for to in [&other, &pipe] {
            symlink(to, &path)?;
            assert_eq!(take(&file), Some(Err(ErrorKind::TimedOut)));
            assert_eq!(&fs::read_link(&path)?, to);
            fs::remove_file(&path)?;
        }
        assert_eq!(fs::read_to_string(&other)?, OF_DWERG);
        fs::rename(&pipe, &path)?;
        assert_eq!(take(&file), Some(Err(ErrorKind::TimedOut)));
        assert!(path.exists());
        Ok(())
    }

    #[test]
    fn one_that_others_make_again_and_again_ends_in_time() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (file, path) = paths(&folder);
        let (stop, stopped) = channel::<()>();
        let others = thread::spawn(move || {
            let mut count = 0;
            while stopped.try_recv() == Err(TryRecvError::Empty) {
                if let Ok(lock) = File::create_new(&path) {
                    lock.try_lock().ok();
                    count += 1;
                    fs::remove_file(&path).ok();
                }
            }
            count
        });
        for _ in 0..20 {
            let done = take(&file);
            assert!(matches!(done, Some(Ok(()) | Err(ErrorKind::TimedOut))), "{done:?}");
        }
        drop(stop);
        assert!(others.join().is_ok_and(|count| count > 20));
        Ok(())
    }
}
