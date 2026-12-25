//! The number of the X11 display, with its lock file and its sockets. Taken when the desktop starts and held until it ends,
//! so that `DISPLAY` is known before the first X11 app, and stays what it is over every end of Xwayland.

use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::{self, ErrorKind, Read as _, Write as _},
    os::{
        fd::{BorrowedFd, OwnedFd},
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

use rustix::{
    fd::AsFd,
    fs::OFlags,
    io::Errno,
    net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, bind, listen, socket_with},
    process::{Pid, geteuid, getpid, test_kill_process},
};

/// The last number that is tried.
const LAST: u32 = 99;
/// The length of a lock file.
const LOCK: u64 = 11;
/// How many clients can wait until Xwayland runs. As many as for an X server.
pub(super) const WAITING: i32 = 128;

/// A display that is this process's.
#[derive(Debug)]
pub(super) struct Display {
    number: u32,
    lock: PathBuf,
    path: PathBuf,
    socket: OwnedFd,
    /// Bound to the abstract name of the display, and never listened at. It has no permissions, so every user of the machine
    /// and an app in a sandbox could connect there.
    _name: OwnedFd,
}

impl Display {
    /// Takes the first number that nobody has.
    pub fn take() -> io::Result<Self> {
        Self::take_in(Path::new("/tmp"))
    }

    fn take_in(folder: &Path) -> io::Result<Self> {
        let sockets = folder.join(".X11-unix");
        see_to(&sockets)?;
        let none = || io::Error::new(ErrorKind::AddrInUse, format!("the numbers 0 to {LAST} are all taken"));
        (0..=LAST).find_map(|number| Self::try_take(folder, &sockets, number).ok()).ok_or_else(none)
    }

    /// The abstract name comes first: the kernel gives it to one process only and takes it back when that ends, so of two
    /// sessions that find the same dead lock file one leaves it alone.
    fn try_take(folder: &Path, sockets: &Path, number: u32) -> io::Result<Self> {
        let path = sockets.join(format!("X{number}"));
        let name = path.as_os_str().as_encoded_bytes();
        let hidden = bound(&SocketAddrUnix::new_abstract_name(name)?)?;
        let lock = folder.join(format!(".X{number}-lock"));
        write_lock(&lock, &folder.join(format!(".tX{number}-{}", getpid().as_raw_nonzero())))?;
        let seen = remove(&path).and_then(|()| bound(&SocketAddrUnix::new(name)?));
        let seen = seen.inspect_err(|_| forget(&lock))?;
        let display = Self { number, lock, path, socket: seen, _name: hidden };
        // Xwayland asks nobody who they are.
        fs::set_permissions(&display.path, Permissions::from_mode(0o600))?;
        listen(&display.socket, WAITING)?;
        Ok(display)
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    pub fn socket(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        forget(&self.path);
        forget(&self.lock);
    }
}

fn forget(file: &Path) {
    if let Err(error) = remove(file) {
        tracing::warn!(%error, ?file, "a file of the X11 display stays");
    }
}

/// Removes a file that need not be there.
fn remove(file: &Path) -> io::Result<()> {
    fs::remove_file(file).or_else(|error| if error.kind() == ErrorKind::NotFound { Ok(()) } else { Err(error) })
}

/// The folder of the sockets. One that somebody else can swap files in would lead the apps to their X server.
fn see_to(folder: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o1777).create(folder) {
        // Without the bits that the umask took.
        Ok(()) => return fs::set_permissions(folder, Permissions::from_mode(0o1777)),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let found = fs::symlink_metadata(folder)?;
    let trusted = [0, geteuid().as_raw()].contains(&found.uid());
    let alone = found.mode() & 0o022 == 0 || found.mode() & 0o1000 != 0;
    if found.is_dir() && trusted && alone {
        return Ok(());
    }
    Err(io::Error::other(format!("{} is not a folder that only its owner can change", folder.display())))
}

fn bound(address: &SocketAddrUnix) -> io::Result<OwnedFd> {
    let socket =
        socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC | SocketFlags::NONBLOCK, None)?;
    bind(&socket, address)?;
    Ok(socket)
}

/// Writes a lock file as every X server does: whole from the first moment, so that nobody reads half a number.
fn write_lock(lock: &Path, draft: &Path) -> io::Result<()> {
    if is_dead(lock) {
        remove(lock)?;
    }
    remove(draft)?;
    // A new file and no other: everybody can put a link there.
    let mut file = OpenOptions::new().write(true).create_new(true).open(draft)?;
    let written = writeln!(file, "{:>10}", getpid().as_raw_nonzero())
        .and_then(|()| file.set_permissions(Permissions::from_mode(0o444)))
        .and_then(|()| fs::hard_link(draft, lock));
    remove(draft)?;
    written
}

/// Whether a lock file is of a process that has ended. One that does not say so is somebody's.
fn is_dead(lock: &Path) -> bool {
    let process = said_in(lock).ok().and_then(|text| Pid::from_raw(text.trim().parse().ok()?));
    process.is_some_and(|process| test_kill_process(process) == Err(Errno::SRCH))
}

/// What a lock file says, which can be anything that a user of the machine has put there: a pipe never ends.
fn said_in(lock: &Path) -> io::Result<String> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let file = OpenOptions::new().read(true).custom_flags(flags).open(lock)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is no file"));
    }
    let mut text = String::new();
    file.take(LOCK).read_to_string(&mut text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use std::{
        os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixStream},
        },
        process::Command,
    };

    use rustix::fs::{CWD, Mode, mkfifoat};

    use super::*;

    fn dead() -> u32 {
        #[allow(clippy::disallowed_methods, reason = "it is no program of the desktop's")]
        let mut child = Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        child.id()
    }

    fn lock(folder: &Path, number: u32, process: u32) {
        fs::write(folder.join(format!(".X{number}-lock")), format!("{process:>10}\n")).unwrap();
    }

    #[test]
    fn a_display_of_another_server_is_left_alone_and_a_dead_one_is_taken() {
        let folder = tempfile::tempdir().unwrap();
        lock(folder.path(), 0, 1);
        lock(folder.path(), 1, dead());
        see_to(&folder.path().join(".X11-unix")).unwrap();
        fs::write(folder.path().join(".X11-unix/X1"), "").unwrap();
        let display = Display::take_in(folder.path()).unwrap();
        assert_eq!(display.number(), 1);
        let text = fs::read_to_string(folder.path().join(".X1-lock")).unwrap();
        assert_eq!(text, format!("{:>10}\n", std::process::id()));
        UnixStream::connect(folder.path().join(".X11-unix/X1")).unwrap();
        drop(display);
        let left: Vec<_> = fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().file_name()).collect();
        assert!(!left.iter().any(|file| file == ".X1-lock"), "{left:?}");
        assert!(fs::read_dir(folder.path().join(".X11-unix")).unwrap().next().is_none());
        assert!(folder.path().join(".X0-lock").exists());
    }

    #[test]
    fn sessions_that_start_at_once_over_dead_locks_each_get_a_display() {
        let folder = tempfile::tempdir().unwrap();
        let dead = dead();
        (0..8).for_each(|number| lock(folder.path(), number, dead));
        let all: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|_| scope.spawn(|| Display::take_in(folder.path()).unwrap())).collect();
            threads.into_iter().map(|thread| thread.join().unwrap()).collect()
        });
        let mut numbers: Vec<_> = all.iter().map(Display::number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), 8);
        for number in numbers {
            assert!(folder.path().join(format!(".X{number}-lock")).exists());
            UnixStream::connect(folder.path().join(format!(".X11-unix/X{number}"))).unwrap();
        }
    }

    #[test]
    fn what_others_leave_in_the_folder_is_neither_waited_for_nor_written_to() {
        let folder = tempfile::tempdir().unwrap();
        let (theirs, draft) = (folder.path().join("theirs"), format!(".tX1-{}", std::process::id()));
        fs::write(&theirs, "theirs").unwrap();
        mkfifoat(CWD, folder.path().join(".X0-lock"), Mode::RWXU).unwrap();
        std::os::unix::fs::symlink(&theirs, folder.path().join(draft)).unwrap();
        let display = Display::take_in(folder.path()).unwrap();
        assert_eq!(display.number(), 1);
        assert_eq!(fs::read_to_string(theirs).unwrap(), "theirs");
        assert_eq!(fs::metadata(&display.path).unwrap().mode() & 0o777, 0o600);
        let name = SocketAddr::from_abstract_name(display.path.as_os_str().as_encoded_bytes()).unwrap();
        assert!(UnixStream::connect_addr(&name).is_err());
    }

    #[test]
    fn a_folder_that_anybody_can_change_is_not_used() {
        let folder = tempfile::tempdir().unwrap();
        let sockets = folder.path().join(".X11-unix");
        fs::create_dir(&sockets).unwrap();
        fs::set_permissions(&sockets, Permissions::from_mode(0o777)).unwrap();
        assert!(Display::take_in(folder.path()).is_err());
    }
}
