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
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::Program;

/// How much of a file in `/proc` is read, whose length the process decides.
const MOST: u64 = 1 << 20;

/// The programs that Wine and Proton run Windows ones in.
const WINES: [&str; 4] = ["wine", "wine64", "wine-preloader", "wine64-preloader"];

/// What is known of the program that made a connection. Nothing when it is gone, or not all of it can be read. Its file is
/// looked at only when the path is `known`: it can be on a file system that a program of the user answers for, or does not.
pub(super) fn recognise(stream: &UnixStream, home: Option<&Path>, known: impl Fn(&Path) -> bool) -> Program {
    let Some(peer) = Peer::of(stream) else { return Program::default() };
    let program = Program { executable: peer.executable(home, known), unit: unit(&peer.dir), game: peer.is_game() };
    // It ran until now, so its number was not anybody else's meanwhile.
    if peer.runs() { program } else { Program::default() }
}

/// The number of a process, while it is there.
pub(super) fn number(process: &OwnedFd) -> Option<i32> {
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", process.as_raw_fd())).ok()?;
    let pid = info.lines().find_map(|line| line.strip_prefix("Pid:"))?.trim().parse().ok()?;
    // 0 is a process that this one cannot see, and -1 one that is gone.
    (pid > 0).then_some(pid)
}

/// A process, held on to so that its number stays its own.
struct Peer {
    fd: OwnedFd,
    dir: PathBuf,
}

impl Peer {
    fn of(stream: &UnixStream) -> Option<Self> {
        let fd = pidfd(stream)?;
        let pid = number(&fd)?;
        Some(Self { fd, dir: format!("/proc/{pid}").into() })
    }

    /// A pidfd can be read once its process has ended.
    fn runs(&self) -> bool {
        let mut fds = [PollFd::from_borrowed_fd(self.fd.as_fd(), PollFlags::IN)];
        poll(&mut fds, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })) == Ok(0)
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

    /// Whether its file is one of a game, wherever that file is. A program can lie about it, and gains nothing that is not
    /// offered to all. Its environment is not asked: every program that a game or a shell starts has the same, and reading
    /// it can take as long as the program wants.
    fn is_game(&self) -> bool {
        fs::read_link(self.dir.join("exe")).is_ok_and(|path| is_games_file(&path))
    }
}

impl Program {
    /// What a process is, for one that is known by its number alone. Another one can have got that meanwhile, so nothing is
    /// allowed for it.
    pub fn of_process(pid: u32) -> Self {
        let dir: PathBuf = format!("/proc/{pid}").into();
        let game = fs::read_link(dir.join("exe")).is_ok_and(|path| is_games_file(&path));
        Self { executable: None, unit: unit(&dir), game }
    }
}

/// The systemd unit that the cgroup of a process belongs to.
fn unit(process: &Path) -> Option<String> {
    let groups = String::from_utf8(read(&process.join("cgroup"))?).ok()?;
    let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
    let is_unit = |name: &&str| name.ends_with(".service") || name.ends_with(".scope");
    path.rsplit('/').find(is_unit).map(Into::into)
}

/// Whether it is Wine's own, or in a library of Steam's, or GameMode, which only does what a game asks for.
fn is_games_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "gamemoded" || WINES.iter().any(|wine| name == *wine))
        || path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("steamapps"))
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

pub(super) fn pidfd(stream: &UnixStream) -> Option<OwnedFd> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_is_known_by_its_file() {
        let games = [
            "/usr/bin/wine",
            "/home/a/.local/share/Steam/compatibilitytools.d/GE-Proton/files/bin/wine64-preloader",
            "/home/a/.local/share/Steam/steamapps/common/Celeste/Celeste.bin.x86_64",
            "/mnt/games/SteamApps/common/Portal 2/portal2_linux",
        ];
        assert!(games.map(Path::new).into_iter().all(is_games_file));
        let others = [
            "/usr/lib/firefox/firefox",
            "/home/a/.local/share/Steam/ubuntu12_64/steamwebhelper",
            "/usr/bin/winetricks",
        ];
        assert!(!others.map(Path::new).into_iter().any(is_games_file));
    }
}
