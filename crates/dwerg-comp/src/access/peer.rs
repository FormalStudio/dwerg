//! Which program is at the other end of a connection. Everything is read through `/proc` while a pidfd of the peer shows
//! that it still runs, so it cannot be read of another process that got its number.

use std::{
    ffi::OsStr,
    fs,
    io::Read,
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::reexports::calloop::ping::Ping;

use super::Program;

/// How much of a file in `/proc` is read, whose length the process decides.
const MOST: u64 = 1 << 20;

/// How many parents are looked at for Steam's.
const PARENTS: usize = 16;

/// How many programs are asked at once whether they are a game. More of them do not answer, and the next ones count as none.
const ASKED: usize = 16;

/// How many of the next programs keep whoever reads their memory waiting for good.
#[cfg(feature = "test-control")]
pub(super) static SILENT: AtomicUsize = AtomicUsize::new(0);

/// Says that nobody works on an answer any more, whether there is one or not.
pub(super) struct Answered(pub Ping);

impl Drop for Answered {
    fn drop(&mut self) {
        self.0.ping();
    }
}

/// What is known of the program that made a connection. Nothing when it is gone, or not all of it can be read. Its file is
/// looked at only when the path is `known`: it can be on a file system that a program of the user answers for, or does not.
pub(super) fn recognise(
    stream: &UnixStream,
    home: Option<&Path>,
    known: impl Fn(&Path) -> bool,
    answered: Answered,
) -> Program {
    let Some(peer) = Peer::of(stream) else { return Program::default() };
    let program = Program { executable: peer.executable(home, known), unit: peer.unit(), game: Arc::default() };
    // It ran until now, so its number was not anybody else's meanwhile.
    if !peer.runs() {
        return Program::default();
    }
    peer.ask_for_game(program.game.clone(), answered);
    program
}

/// A process, held on to so that its number stays its own.
struct Peer {
    fd: OwnedFd,
    dir: PathBuf,
}

impl Peer {
    fn of(stream: &UnixStream) -> Option<Self> {
        let fd = pidfd(stream)?;
        let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd())).ok()?;
        let pid = info.lines().find_map(|line| line.strip_prefix("Pid:"))?.trim().parse::<i32>().ok()?;
        // 0 is a process that this one cannot see, and -1 one that is gone.
        (pid > 0).then(|| Self { fd, dir: format!("/proc/{pid}").into() })
    }

    /// A pidfd can be read once its process has ended.
    fn runs(&self) -> bool {
        let mut fds = [PollFd::from_borrowed_fd(self.fd.as_fd(), PollFlags::IN)];
        poll(&mut fds, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })) == Ok(0)
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        read(&self.dir.join(name))
    }

    /// The path of its file, when that says who it is: the file is there under this name for us as well, and nobody but
    /// root can put another one there, unless it is in the user's home.
    fn executable(&self, home: Option<&Path>, known: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        // In a user namespace of its own a process may set what this link says.
        let namespace = |dir: &Path| fs::read_link(dir.join("ns/user")).ok();
        let ours = namespace(Path::new("/proc/self"))?;
        if namespace(&self.dir)? != ours {
            return None;
        }
        let link = self.dir.join("exe");
        let path = fs::read_link(&link).ok().filter(|path| known(path))?;
        // The path is what the process sees. In a mount namespace of its own that can be any file under any name.
        let (its, ours) = (fs::metadata(&link).ok()?, fs::symlink_metadata(&path).ok()?);
        let same = (its.dev(), its.ino()) == (ours.dev(), ours.ino());
        (same && (only_roots(&path) || home.is_some_and(|home| path.starts_with(home)))).then_some(path)
    }

    /// The systemd unit that its cgroup belongs to.
    fn unit(&self) -> Option<String> {
        let groups = String::from_utf8(self.read("cgroup")?).ok()?;
        let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
        let is_unit = |name: &&str| name.ends_with(".service") || name.ends_with(".scope");
        path.rsplit('/').find(is_unit).map(Into::into)
    }

    /// Finds out whether it is a game, on a thread: its environment is in its own memory, so it can keep a reader waiting.
    fn ask_for_game(self, answer: Arc<OnceLock<bool>>, answered: Answered) {
        static BUSY: AtomicUsize = AtomicUsize::new(0);
        if BUSY.fetch_add(1, Ordering::Relaxed) >= ASKED {
            BUSY.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        #[cfg(feature = "test-control")]
        let silent = SILENT.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1)).is_ok();
        let ask = move || {
            #[cfg(feature = "test-control")]
            while silent {
                thread::park();
            }
            let game = self.is_game();
            if self.runs() {
                answer.get_or_init(|| game);
            }
            BUSY.fetch_sub(1, Ordering::Relaxed);
            drop(answered);
        };
        if let Err(error) = thread::Builder::new().name("peer".into()).spawn(ask) {
            BUSY.fetch_sub(1, Ordering::Relaxed);
            tracing::warn!(%error, "it is not known whether a program is a game");
        }
    }

    /// Whether Steam or Wine started it. Any program can say so of itself, and gains nothing that is not offered to all.
    fn is_game(&self) -> bool {
        let environment = self.read("environ").unwrap_or_default();
        let named = |variable: &[u8]| variable.starts_with(b"SteamAppId=") || variable.starts_with(b"WINEPREFIX=");
        if environment.split(|byte| *byte == 0).any(named) {
            return true;
        }
        let parents = std::iter::successors(parent(&self.dir), |dir| parent(dir));
        parents.take(PARENTS).any(|dir| read(&dir.join("comm")).is_some_and(|name| name == b"reaper\n"))
    }
}

/// The directory in `/proc` of a process's parent.
fn parent(dir: &Path) -> Option<PathBuf> {
    let status = read(&dir.join("status"))?;
    let line = status.split(|byte| *byte == b'\n').find_map(|line| line.strip_prefix(b"PPid:"))?;
    let pid = str::from_utf8(line).ok()?.trim().parse::<u32>().ok().filter(|pid| *pid > 1)?;
    Some(format!("/proc/{pid}").into())
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let mut content = Vec::new();
    fs::File::open(path).ok()?.take(MOST).read_to_end(&mut content).ok()?;
    Some(content)
}

/// Whether nobody but root can write to a file or to a folder above it. A list of further users who may is counted as the
/// group, since that is where the mode shows it.
fn only_roots(path: &Path) -> bool {
    let guarded = |path: &Path| {
        fs::symlink_metadata(path)
            .is_ok_and(|about| about.uid() == 0 && about.mode() & 0o022 == 0 && !about.is_symlink())
    };
    path.is_absolute() && path.ancestors().all(guarded)
}

fn pidfd(stream: &UnixStream) -> Option<OwnedFd> {
    let mut fd: libc::c_int = -1;
    let mut length = size_of_val(&fd) as libc::socklen_t;
    // SAFETY: both pointers are to locals of the size that is named.
    let failed = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERPIDFD,
            (&raw mut fd).cast(),
            &raw mut length,
        )
    };
    // SAFETY: the kernel has just made it for this call, and nobody else knows of it.
    (failed == 0 && fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// The home folder of the user this runs as, as `/proc` shows paths in it.
pub(super) fn home() -> Option<PathBuf> {
    std::env::home_dir()
        .and_then(|home| home.canonicalize().ok())
        .filter(|home| home.as_os_str() != OsStr::from_bytes(b"/"))
}
