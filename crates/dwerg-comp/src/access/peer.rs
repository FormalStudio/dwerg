//! Which program is at the other end of a connection. Everything is read through `/proc` while a pidfd of the peer shows
//! that it still runs, so it cannot be read of another process that got its number.

use std::{
    collections::VecDeque,
    ffi::{OsStr, OsString},
    fs,
    io::Read,
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, net::UnixStream},
    },
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::Program;

/// How much of a file in `/proc` is read, whose length the process decides.
const MOST: u64 = 1 << 20;

/// How many links there can be on the way to a file, which is what the kernel follows.
const MOST_LINKS: usize = 40;

/// The programs that Wine and Proton run Windows ones in.
const WINES: [&str; 4] = ["wine", "wine64", "wine-preloader", "wine64-preloader"];

/// The programs that run one for another kind of processor. The file of that process is theirs. QEMU has one for each kind.
const EMULATORS: [&str; 4] = ["FEX", "FEXInterpreter", "box64", "box86"];

/// How much of what a program was started with is read, and how long that is waited for.
const STARTED_WITH: u64 = 1 << 13;
const PATIENCE: Duration = Duration::from_millis(100);

/// Somebody is still being asked what they were started with.
static ASKING: AtomicBool = AtomicBool::new(false);

/// What is known of the program that made a connection. Nothing when it is gone, or not all of it can be read. Its file is
/// looked at only when the path is `known`: it can be on a file system that a program of the user answers for, or does not.
pub(super) fn recognise(stream: &UnixStream, home: Option<&Path>, known: impl Fn(&Path) -> bool) -> Program {
    let Some(peer) = Peer::of(stream) else { return Program::default() };
    let program = Program { executable: peer.executable(home, known), unit: unit(&peer.dir), game: is_game(&peer.dir) };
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
}

impl Program {
    /// What a process is, for one that is known by its number alone. Another one can have got that meanwhile, so nothing is
    /// allowed for it.
    pub fn of_process(pid: u32) -> Self {
        let dir: PathBuf = format!("/proc/{pid}").into();
        Self { executable: None, unit: unit(&dir), game: is_game(&dir) }
    }
}

/// Whether the file of a process is one of a game, wherever that file is, or the one that an emulator runs in it. A program can
/// lie about it, and gains nothing that is not offered to all. Its environment is not asked: every program that a game or a
/// shell starts has the same.
fn is_game(process: &Path) -> bool {
    fs::read_link(process.join("exe")).is_ok_and(|file| {
        is_games_file(&file) || is_emulator(&file) && emulated(process).is_some_and(|it| is_games_file(&it))
    })
}

fn is_emulator(path: &Path) -> bool {
    let name = path.file_name().and_then(OsStr::to_str);
    name.is_some_and(|name| EMULATORS.contains(&name) || name.starts_with("qemu-"))
}

/// The program that an emulator runs.
fn emulated(process: &Path) -> Option<PathBuf> {
    let words = process.join("cmdline");
    let words = in_time(&ASKING, move || read(&words, STARTED_WITH))??;
    let program = program_of(&words)?;
    // A name alone was looked for in `PATH`.
    let is_from_here = program.is_relative() && program.components().nth(1).is_some();
    Some(if is_from_here { fs::read_link(process.join("cwd")).ok()?.join(program) } else { program })
}

/// What was started, of all the words it was started with. Some emulators keep their own name in front of it.
fn program_of(words: &[u8]) -> Option<PathBuf> {
    let mut words = words.split(|byte| *byte == 0).map(|word| Path::new(OsStr::from_bytes(word)));
    words.find(|word| !is_emulator(word)).filter(|word| !word.as_os_str().is_empty()).map(Into::into)
}

/// What is read from the memory of a process, unless that takes too long: it can have that wait for as long as it wants. One
/// read that hangs keeps a thread, so there is no other until it is done.
fn in_time<T: Send + 'static>(asking: &'static AtomicBool, read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    if asking.swap(true, Ordering::Acquire) {
        return None;
    }
    let (tells, told) = mpsc::channel();
    let reads = move || {
        let read = read();
        asking.store(false, Ordering::Release);
        tells.send(read).ok();
    };
    if let Err(error) = thread::Builder::new().name("program".into()).spawn(reads) {
        tracing::warn!(%error, "what an emulator runs is not known");
        asking.store(false, Ordering::Release);
        return None;
    }
    told.recv_timeout(PATIENCE).ok()
}

/// The systemd unit that the cgroup of a process belongs to.
fn unit(process: &Path) -> Option<String> {
    let groups = String::from_utf8(read(&process.join("cgroup"), MOST)?).ok()?;
    let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
    let is_unit = |name: &&str| name.ends_with(".service") || name.ends_with(".scope");
    path.rsplit('/').find(is_unit).map(Into::into)
}

/// Whether it is Wine's own, or in a library of Steam's, or GameMode, which only does what a game asks for.
fn is_games_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "gamemoded" || WINES.iter().any(|wine| name == *wine))
        || path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("steamapps"))
}

fn read(path: &Path, most: u64) -> Option<Vec<u8>> {
    let mut content = Vec::new();
    fs::File::open(path).ok()?.take(most).read_to_end(&mut content).ok()?;
    Some(content)
}

/// Whether nobody but root can write to a file or to a folder above it. A list of further users who may is counted as the
/// group, since that is where the mode shows it.
fn only_roots(path: &Path) -> bool {
    let guarded = |path: &Path| fs::symlink_metadata(path).is_ok_and(|about| is_roots(&about) && !about.is_symlink());
    path.is_absolute() && path.ancestors().all(guarded)
}

/// Whether nobody but root can change this. A link has a mode that says nothing.
fn is_roots(about: &fs::Metadata) -> bool {
    about.uid() == 0 && (about.is_symlink() || about.mode() & 0o022 == 0)
}

/// The file that a path of the settings leads to now. A link counts only while nobody but root can change it, a folder on the
/// way or the file behind it. Of any other path it is that path itself, and `/proc` names no program by a link. Nothing below
/// the first folder that is somebody else's is looked at: a file system of theirs could keep whoever asks waiting.
pub(super) fn follow(path: &Path) -> PathBuf {
    followed(path).unwrap_or_else(|| path.to_owned())
}

fn followed(path: &Path) -> Option<PathBuf> {
    let parts = |path: &Path| path.components().map(|part| part.as_os_str().to_owned()).collect::<VecDeque<OsString>>();
    let (mut file, mut rest, mut links) = (PathBuf::new(), parts(path), 0);
    if !path.is_absolute() {
        return None;
    }
    while let Some(part) = rest.pop_front() {
        if Path::new(&part).components().next() == Some(Component::ParentDir) {
            file.pop();
            continue;
        }
        // The first part is the root, which takes the place of all before it.
        let next = file.join(&part);
        let about = fs::symlink_metadata(&next).ok().filter(is_roots)?;
        if about.is_symlink() {
            links += 1;
            if links > MOST_LINKS {
                return None;
            }
            let mut to = parts(&fs::read_link(&next).ok()?);
            to.append(&mut rest);
            rest = to;
        } else {
            file = next;
        }
    }
    Some(file)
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
    use std::os::unix::process::CommandExt as _;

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

    #[test]
    fn what_an_emulator_runs_is_the_first_word_that_is_not_its_own_name() {
        for (words, program) in [
            (&b"/games/steamapps/common/A/a\0-windowed\0"[..], Some("/games/steamapps/common/A/a")),
            (b"/usr/bin/FEX\0/games/a\0/games/a\0", Some("/games/a")),
            (b"/usr/bin/qemu-x86_64\0./a\0", Some("./a")),
            // FEX puts all of it into one word, of which the end is no path. The folders in front are what counts.
            (b"/games/steamapps/common/A/a -nosteam\0", Some("/games/steamapps/common/A/a -nosteam")),
            (b"box64\0", None),
            (b"", None),
        ] {
            assert_eq!(program_of(words).as_deref(), program.map(Path::new), "{words:?}");
        }
        let emulators = ["/usr/bin/FEX", "/opt/FEXInterpreter", "/usr/bin/box64", "/usr/bin/box86", "/bin/qemu-i386"];
        assert!(emulators.map(Path::new).into_iter().all(is_emulator));
        assert!(
            !["/usr/bin/fex", "/usr/bin/box64-wrapper", "/usr/bin/qemu"].map(Path::new).into_iter().any(is_emulator)
        );
    }

    /// Whether a process is a game whose file has this name, and that says it was started as that.
    fn runs_game(file: &str, started_as: &str) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(file);
        fs::copy("/bin/sleep", &file).unwrap();
        let library = dir.path().join("steamapps");
        fs::create_dir(&library).unwrap();
        let mut command = std::process::Command::new(&file);
        command.arg0(started_as).arg("60").current_dir(&library);
        let mut process = crate::process::start(&mut command).unwrap();
        let game = Program::of_process(process.id()).game;
        process.kill().unwrap();
        process.wait().unwrap();
        game
    }

    #[test]
    fn a_game_under_an_emulator_is_known_by_what_that_runs() {
        assert!(runs_game("FEX", "/games/steamapps/common/BeamNG.drive/BinLinux/BeamNG.drive.x64"));
        assert!(runs_game("FEX", "/games/steamapps/common/BeamNG.drive/BinLinux/BeamNG.drive.x64 -nosteam -level a/b"));
        assert!(runs_game("qemu-x86_64", "./a"), "from the folder it is in");
        assert!(!runs_game("FEX", "/usr/bin/glxgears"));
        assert!(!runs_game("plain", "/games/steamapps/common/a"), "anybody can say so");
    }

    #[test]
    fn a_program_that_lets_itself_be_read_for_ever_holds_up_nobody() {
        static ASKING: AtomicBool = AtomicBool::new(false);
        assert_eq!(in_time(&ASKING, || 1), Some(1));
        let (ends, end) = mpsc::channel::<()>();
        assert_eq!(in_time(&ASKING, move || end.recv().is_ok()), None);
        assert_eq!(in_time(&ASKING, || 2), None, "one thread hangs and not one for each");
        drop(ends);
        while ASKING.load(Ordering::Acquire) {
            thread::yield_now();
        }
        assert_eq!(in_time(&ASKING, || 3), Some(3));
    }
}
