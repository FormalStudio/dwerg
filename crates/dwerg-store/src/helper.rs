//! What the helper that is root can be asked, and how it does it.
//!
//! It says [`READY`] and what pacman says. Whatever has to be fetched is fetched first. Then it says [`ASKS`] and waits for
//! [`GO`], so the side that has the user's cancel decides alone, and once, whether anything changes. [`CANCEL`] and an
//! input that ends are a no until then, and nothing after it.

use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rustix::process::{Pid, Signal, kill_process_group};

use crate::{engine::direct::package_of, sources::alpm::is_name};

/// The helper has begun, so the user has been asked.
pub const READY: &str = "ready";
/// It would change the machine now.
pub const ASKS: &str = "commit?";
/// It may.
pub const GO: &str = "go";
/// It is to end.
pub const CANCEL: &str = "cancel";

/// Everything that it does, as its first argument. Each has an action of its own in
/// `packaging/store/org.dwerg.store.policy`.
pub const VERBS: [&str; 7] =
    ["install", "install-needed", "install-files", "install-needed-files", "remove", "take-back", "upgrade"];

/// Something that it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Installs packages of the repositories.
    Install {
        /// Which.
        names: Vec<String>,
        /// Whether something else needs them, so that they go when that does.
        needed: bool,
    },
    /// Installs packages from files.
    Files {
        /// Their paths, from the root on.
        files: Vec<PathBuf>,
        /// As above.
        needed: bool,
    },
    /// Removes packages, and what was installed only for them.
    Remove(Vec<String>),
    /// Removes these packages and no other.
    TakeBack(Vec<String>),
    /// Fetches the lists and updates every package. There is no way to update one: Arch supports no other state than all of
    /// one day.
    Upgrade,
}

/// Reads what it was started with, and refuses whatever is not exactly one of these.
pub fn parse(arguments: &[String]) -> Result<Change, String> {
    let (verb, things) = arguments.split_first().ok_or("nothing to do")?;
    let names = || match things.iter().find(|name| !is_name(name)) {
        _ if things.is_empty() => Err("no package".to_owned()),
        Some(name) => Err(format!("{name:?} is no package")),
        None => Ok(things.to_vec()),
    };
    let files = || {
        let is_plain =
            |file: &Path| file.components().all(|it| matches!(it, Component::RootDir | Component::Normal(_)));
        let is_file = |file: &&String| {
            let file = Path::new(file);
            file.is_absolute() && is_plain(file) && package_of(file).is_some()
        };
        match things.iter().find(|file| !is_file(file)) {
            _ if things.is_empty() => Err("no file".to_owned()),
            Some(file) => Err(format!("{file:?} is no package")),
            None => Ok(things.iter().map(PathBuf::from).collect()),
        }
    };
    match &**verb {
        "install" => Ok(Change::Install { names: names()?, needed: false }),
        "install-needed" => Ok(Change::Install { names: names()?, needed: true }),
        "install-files" => Ok(Change::Files { files: files()?, needed: false }),
        "install-needed-files" => Ok(Change::Files { files: files()?, needed: true }),
        "remove" => Ok(Change::Remove(names()?)),
        "take-back" => Ok(Change::TakeBack(names()?)),
        "upgrade" if things.is_empty() => Ok(Change::Upgrade),
        _ => Err(format!("{verb:?} is nothing that this does")),
    }
}

/// Where the helper does its work.
#[derive(Clone, Debug)]
pub struct Place {
    /// The program.
    pub pacman: PathBuf,
    /// Where pacman has its records.
    pub database: PathBuf,
    /// A folder of its own.
    pub kept: PathBuf,
    /// The user who asks, whose files it takes.
    pub asker: Option<u32>,
}

/// Does it, and returns whether pacman did.
pub fn serve(
    change: Change,
    place: &Place,
    input: impl Read + Send + 'static,
    say: &mut dyn FnMut(&str),
) -> io::Result<bool> {
    let words = Words::listen(input);
    say(READY);
    let mut kept = None;
    let mut fetch: Option<Vec<PathBuf>> = None;
    let options = |options: &[&str]| -> Vec<PathBuf> { options.iter().map(PathBuf::from).collect() };
    let (mut does, things): (_, Vec<PathBuf>) = match change {
        Change::Install { names, needed } => {
            let does = options(if needed { &["-S", "--needed", "--asdeps"] } else { &["-S", "--needed"] });
            fetch = Some([does.clone(), options(&["-w"])].concat());
            (does, names.into_iter().map(PathBuf::from).collect())
        }
        Change::Files { files, needed } => {
            let folder = kept.insert(Kept::new(place)?);
            let files = files.iter().map(|file| folder.take(file, place.asker)).collect::<io::Result<Vec<_>>>()?;
            (options(if needed { &["-U", "--asdeps"] } else { &["-U"] }), files)
        }
        Change::Remove(names) => (options(&["-Rs"]), names.into_iter().map(PathBuf::from).collect()),
        Change::TakeBack(names) => (options(&["-R"]), names.into_iter().map(PathBuf::from).collect()),
        Change::Upgrade => {
            // Into lists of its own: were pacman's newer than the packages, and this ended here, then the next package that
            // is installed would break the machine.
            let lists = kept.insert(Kept::new(place)?).lists(&place.database)?;
            fetch = Some([options(&["-Syuw", "--dbpath"]), vec![lists]].concat());
            (options(&["-Syu"]), Vec::new())
        }
    };
    let end = |mut arguments: Vec<PathBuf>| {
        if !things.is_empty() {
            arguments.push("--".into());
            arguments.extend(things.iter().cloned());
        }
        arguments
    };
    let cancelled = || io::Error::other("cancelled");
    if let Some(fetch) = fetch {
        let fetched = pacman(place, &end(fetch), say, Some(&words))?;
        if words.lock().stopped {
            return Err(cancelled());
        }
        if !fetched {
            return Ok(false);
        }
    }
    say(ASKS);
    if !words.may_go() {
        return Err(cancelled());
    }
    does = end(does);
    pacman(place, &does, say, None)
}

/// Runs pacman and passes on what it says. It is read here to the end: pacman that writes to nobody dies, and leaves its
/// lock and maybe half a package.
fn pacman(place: &Place, arguments: &[PathBuf], say: &mut dyn FnMut(&str), words: Option<&Words>) -> io::Result<bool> {
    let (says, said) = io::pipe()?;
    // To a pipe it writes only once it has 4096 bytes, which is after the download of all but the largest updates.
    // Whoever began this in the background of a shell had SIGINT ignored, which all that comes after inherits.
    let mut command = Command::new("/usr/bin/env");
    command
        .args(["--default-signal=INT", "/usr/bin/stdbuf", "--output=L"])
        .arg(&place.pacman)
        .args(["--noconfirm", "--noprogressbar", "--color=never"].map(OsStr::new))
        .args(arguments);
    command.env_clear().env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/bin").env("LC_ALL", "C.UTF-8");
    // It downloads in a process of its own, and waits for that one whatever it is told. A terminal tells both as well.
    command.process_group(0);
    command.current_dir("/").stdin(Stdio::null()).stdout(said.try_clone()?).stderr(said);
    let mut child = {
        let mut state = words.map(Words::lock);
        if state.as_ref().is_some_and(|state| state.stopped) {
            return Ok(false);
        }
        let child = command.spawn()?;
        if let Some(state) = &mut state {
            state.running = Some(Pid::from_child(&child));
        }
        child
    };
    // It has the ends that are written to.
    drop(command);
    for line in BufReader::new(says).split(b'\n') {
        say(&String::from_utf8_lossy(&line?));
    }
    // From here on its number can become another's.
    if let Some(words) = words {
        words.lock().running = None;
    }
    Ok(child.wait()?.success())
}

/// What the other side has said.
struct Words(Arc<(Mutex<Said>, Condvar)>);

#[derive(Default)]
struct Said {
    stopped: bool,
    goes: bool,
    /// What a stop ends.
    running: Option<Pid>,
}

impl Words {
    fn listen(input: impl Read + Send + 'static) -> Self {
        let words = Self(Arc::default());
        let heard = Self(words.0.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(input).lines() {
                match line.as_deref() {
                    Ok(GO) => heard.lock().goes = true,
                    Ok(CANCEL) => heard.stop(),
                    Ok(_) => {}
                    Err(_) => break,
                }
                heard.0.1.notify_all();
            }
            heard.stop();
            heard.0.1.notify_all();
        });
        words
    }

    fn lock(&self) -> MutexGuard<'_, Said> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends what may still be ended. One signal is lost on a process that is about to start another one, so it is told until it has
    /// ended: it only downloads.
    fn stop(&self) {
        loop {
            let mut said = self.lock();
            said.stopped |= !said.goes;
            let Some(pid) = said.running.filter(|_| said.stopped) else { return };
            let _ = kill_process_group(pid, Signal::INT);
            drop(said);
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn may_go(&self) -> bool {
        let said = self.0.1.wait_while(self.lock(), |said| !said.goes && !said.stopped);
        let said = said.unwrap_or_else(PoisonError::into_inner);
        said.goes && !said.stopped
    }
}

/// A folder for as long as it is needed.
struct Kept(PathBuf);

impl Kept {
    fn new(place: &Place) -> io::Result<Self> {
        let folder = place.kept.join(std::process::id().to_string());
        // Whom pacman downloads as has to get through it.
        DirBuilder::new().recursive(true).mode(0o755).create(&place.kept)?;
        // One of the same name was left by a helper that is long gone.
        let _ = fs::remove_dir_all(&folder);
        DirBuilder::new().mode(0o711).create(&folder)?;
        Ok(Self(folder))
    }

    /// Records for pacman in which the packages are those of the machine and the lists are new.
    fn lists(&self, database: &Path) -> io::Result<PathBuf> {
        let lists = self.0.join("lists");
        DirBuilder::new().mode(0o755).create(&lists)?;
        symlink(database.join("local"), lists.join("local"))?;
        Ok(lists)
    }

    /// Copies a file of the user who asks, so that they can not change it any more.
    fn take(&self, file: &Path, asker: Option<u32>) -> io::Result<PathBuf> {
        let wrong = |why: &str| io::Error::other(format!("{}: {why}", file.display()));
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        let mut from: File = OpenOptions::new().read(true).custom_flags(flags.bits() as i32).open(file)?;
        let about = from.metadata()?;
        if !about.is_file() {
            return Err(wrong("it is no file"));
        }
        // Without this it would read any file for anybody, and say something of it.
        if asker.is_some_and(|asker| asker != about.uid()) {
            return Err(wrong("it belongs to somebody else"));
        }
        let to = self.0.join(file.file_name().ok_or_else(|| wrong("it has no name"))?);
        let mut copy = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&to)?;
        io::copy(&mut from, &mut copy)?;
        Ok(to)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
