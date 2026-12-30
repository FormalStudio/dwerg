//! The file that a session is kept in. It is replaced in one step, so that there is always a whole one. A disk can take its
//! time, so after the login only a thread touches it, which does one thing after the other. The compositor waits for that
//! thread at its own end and at no other time.

use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{SendError, Sender, channel},
    thread::JoinHandle,
};

use dwerg_protocol::saved::server::dwerg_forgetting_v1::DwergForgettingV1;
use smithay::reexports::calloop;

use super::{MOST_NAMES, MOST_SESSIONS, Saved, VERSION};

/// No session is as large.
const MOST: u64 = 16 << 20;

/// What the thread is to do.
enum Work {
    Write(Vec<u8>),
    /// With whoever wants to hear of it.
    Remove(Option<DwergForgettingV1>),
}

/// What it has done.
pub(super) enum Done {
    /// Or tried to.
    Written,
    Removed {
        asked: Option<DwergForgettingV1>,
        is_gone: bool,
    },
}

pub(super) struct File {
    /// None at the end, which ends the thread.
    work: Option<Sender<Work>>,
    worker: Option<JoinHandle<()>>,
    /// How many writes are not done.
    writes: usize,
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    fs::File::open(path)?.take(MOST).read_to_end(&mut all)?;
    Ok(all)
}

fn has_each_once<T: Ord>(all: impl Iterator<Item = T>) -> bool {
    let mut seen = BTreeSet::new();
    all.into_iter().all(|one| seen.insert(one))
}

impl Saved {
    /// Whether each window of the desktop is one that can be recognised, and nothing else is.
    fn is_sound(&self) -> bool {
        let named = self.windows.iter().filter_map(|known| known.tag.as_ref());
        self.desktop.is_sound()
            && has_each_once(self.windows.iter().map(|known| known.window))
            && self.desktop.windows().collect::<BTreeSet<_>>()
                == self.windows.iter().map(|known| known.window).collect()
            && has_each_once(named.map(|tag| (&tag.session, &tag.name)))
            && has_each_once(self.sessions.iter().map(|session| &session.id))
            && has_each_once(self.outputs.iter().map(|(id, _)| *id))
    }
}

fn understand(all: &[u8]) -> Result<Saved, String> {
    let saved: Saved = serde_json::from_slice(all).map_err(|error| error.to_string())?;
    match saved.version {
        VERSION if saved.is_sound() => Ok(saved),
        VERSION => Err("it contradicts itself".into()),
        other => Err(format!("its form is {other} and not {VERSION}")),
    }
}

/// Where one goes that cannot be understood, so that somebody can look at it.
fn aside(path: &Path) -> PathBuf {
    path.with_extension("json.corrupt")
}

/// The session in a file, and what the file says. This waits for the disk, for the first frame needs it.
pub(super) fn recall(path: &Path) -> Option<(Saved, Vec<u8>)> {
    let all = match read(path) {
        Ok(all) => all,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "the last session cannot be read");
            return None;
        }
    };
    match understand(&all) {
        Ok(mut saved) => {
            // The ones used last are at the end.
            saved.sessions.drain(..saved.sessions.len().saturating_sub(MOST_SESSIONS));
            saved.sessions.retain(|session| session.names.len() <= MOST_NAMES);
            Some((saved, all))
        }
        Err(error) => {
            let other = aside(path);
            tracing::warn!(%error, path = %other.display(), "the last session is not one, and is kept there");
            if let Err(error) = fs::rename(path, &other) {
                tracing::warn!(%error, "it could not be renamed");
            }
            None
        }
    }
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("/"))
}

fn write(path: &Path, all: &[u8]) -> io::Result<()> {
    let folder = folder(path);
    fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(all)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    fs::File::open(folder)?.sync_all()
}

fn remove(path: &Path) -> io::Result<()> {
    let mut was_there = false;
    for path in [path, &aside(path)] {
        match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            removed => {
                removed?;
                was_there = true;
            }
        }
    }
    if was_there { fs::File::open(folder(path))?.sync_all() } else { Ok(()) }
}

/// What the thread has.
struct Disk {
    path: PathBuf,
    /// What is in the file.
    last: Vec<u8>,
}

impl Disk {
    fn does(&mut self, work: Work) -> Done {
        #[cfg(feature = "test-control")]
        self.wait_for_test();
        match work {
            Work::Write(all) => {
                self.write(all);
                Done::Written
            }
            Work::Remove(asked) => {
                self.last.clear();
                let removed = remove(&self.path);
                if let Err(error) = &removed {
                    tracing::warn!(%error, path = %self.path.display(), "the last session is still there");
                }
                Done::Removed { asked, is_gone: removed.is_ok() }
            }
        }
    }

    fn write(&mut self, all: Vec<u8>) {
        if self.last == all && self.path.exists() {
            return;
        }
        match write(&self.path, &all) {
            Ok(()) => self.last = all,
            Err(error) => {
                self.last.clear();
                tracing::warn!(%error, path = %self.path.display(), "the session was not written");
            }
        }
    }

    /// A pipe that a test puts beside the file is a slow disk: nothing goes on until the test opens it too.
    #[cfg(feature = "test-control")]
    fn wait_for_test(&self) {
        fs::read(self.path.with_extension("gate")).ok();
    }
}

impl File {
    /// `last` is what is in the file. What is done is told to `tell`.
    pub fn start(path: PathBuf, last: Vec<u8>, tell: calloop::channel::Sender<Done>) -> io::Result<Self> {
        let (work, does) = channel();
        let mut disk = Disk { path, last };
        let run = move || {
            for work in does {
                // At the end nobody listens, and what was asked for is done all the same.
                tell.send(disk.does(work)).ok();
            }
        };
        let worker = std::thread::Builder::new().name("session".into()).spawn(run)?;
        Ok(Self { work: Some(work), worker: Some(worker), writes: 0 })
    }

    fn ask(&self, work: Work) -> Result<(), Work> {
        match &self.work {
            Some(to) => to.send(work).map_err(|SendError(work)| work),
            None => Err(work),
        }
    }

    /// Writes it, or says that another one is still being written.
    pub fn write(&mut self, all: Vec<u8>) -> bool {
        let is_free = self.writes == 0;
        if is_free {
            self.write_last(all);
        }
        is_free
    }

    /// The same after what is being written.
    pub fn write_last(&mut self, all: Vec<u8>) {
        if self.ask(Work::Write(all)).is_ok() {
            self.writes += 1;
        }
    }

    pub fn was_written(&mut self) {
        self.writes = self.writes.saturating_sub(1);
    }

    /// Takes it away after what is being written. Gives back who asked for that if it cannot be done.
    pub fn remove(&self, asked: Option<DwergForgettingV1>) -> Option<DwergForgettingV1> {
        match self.ask(Work::Remove(asked)) {
            Err(Work::Remove(asked)) => asked,
            _ => None,
        }
    }
}

/// The compositor ends with a whole file.
impl Drop for File {
    fn drop(&mut self) {
        self.work = None;
        if let Some(worker) = self.worker.take() {
            worker.join().ok();
        }
    }
}
