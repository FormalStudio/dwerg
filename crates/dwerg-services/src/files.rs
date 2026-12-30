//! The user's files by their names. Nothing is kept of them: each search walks through the home folder once more, which the
//! kernel has in its memory after the first, and ends as soon as nobody waits for it.

use std::{
    collections::VecDeque,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How many entries one search looks at.
const MOST: usize = 200_000;
/// How long it goes on at most.
const LIMIT: Duration = Duration::from_secs(2);
/// Folders full of what no user has named.
const MADE: [&str; 3] = ["node_modules", "__pycache__", "lost+found"];
/// The file that marks a folder with what can be made again.
const CACHE: &str = "CACHEDIR.TAG";

/// A file or a folder that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Where it is.
    pub path: PathBuf,
    /// Its name.
    pub name: String,
}

/// Ends a search when it is dropped.
#[derive(Debug, Default)]
pub struct Wait(Arc<AtomicBool>);

impl Wait {
    /// What the search looks at.
    pub fn ends(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The `best` files below a folder by what `rank` says of their names, where of two alike the one that is less deep comes
/// first. Hidden ones, other file systems and what is behind a link are left out. This belongs on a thread that may wait.
pub fn find(home: &Path, best: usize, rank: impl Fn(&str) -> Option<i32>, ends: &AtomicBool) -> Vec<File> {
    let began = Instant::now();
    let device = |folder: &Path| fs::symlink_metadata(folder).ok().map(|about| about.dev());
    let own = device(home);
    let mut found: Vec<(i32, usize, File)> = Vec::new();
    let mut left = MOST;
    let mut folders = VecDeque::from([(0, home.to_owned())]);
    while let Some((depth, folder)) = folders.pop_front() {
        if ends.load(Ordering::Relaxed) || left == 0 || began.elapsed() > LIMIT {
            break;
        }
        // A share that does not answer is another one, and its entries would hold this up.
        if device(&folder) != own {
            continue;
        }
        let entries: Vec<_> = fs::read_dir(&folder).into_iter().flatten().flatten().take(left).collect();
        left -= entries.len();
        if entries.iter().any(|entry| entry.file_name() == CACHE) {
            continue;
        }
        for entry in entries {
            let (name, Ok(kind)) = (entry.file_name(), entry.file_type()) else { continue };
            let Some(name) = name.to_str().filter(|name| !name.starts_with('.') && !MADE.contains(name)) else {
                continue;
            };
            if let Some(rank) = rank(name) {
                let file = File { path: entry.path(), name: name.to_owned() };
                found.push((-rank, depth, file));
                // Not for each one, which would sort a whole home folder again and again.
                if found.len() >= best.max(1) * 16 {
                    keep(&mut found, best);
                }
            }
            if kind.is_dir() {
                folders.push_back((depth + 1, entry.path()));
            }
        }
    }
    keep(&mut found, best);
    found.into_iter().map(|(_, _, file)| file).collect()
}

fn keep(found: &mut Vec<(i32, usize, File)>, best: usize) {
    found.sort_by(|a, b| (a.0, a.1, &a.2.name, &a.2.path).cmp(&(b.0, b.1, &b.2.name, &b.2.path)));
    found.truncate(best);
}
