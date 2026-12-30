//! The model of the dialog that runs a command: what was run before, what a line can be completed to, and what it starts. It
//! starts it as any app is started ([`crate::apps`]), in a unit of its own.

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

use crate::apps::{App, Apps};

/// How many lines are kept.
const MOST: usize = 100;
/// How many completions are offered.
const OFFERED: usize = 8;

/// What a line can be completed to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completion {
    /// A line that was run before.
    Before(String),
    /// A program in `PATH`.
    Program(String),
    /// An installed app.
    App {
        /// Its desktop file without the ending.
        id: String,
        /// Its name, which is what the line becomes.
        name: String,
    },
}

impl Completion {
    /// The line that it makes.
    pub fn line(&self) -> &str {
        match self {
            Self::Before(line) | Self::Program(line) | Self::App { name: line, .. } => line,
        }
    }
}

/// Why a line starts nothing.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Mistake {
    /// There is nothing in it.
    #[error("nothing is written")]
    Empty,
    /// A quote in it has no end.
    #[error("a quote is not closed")]
    OpenQuote,
    /// It begins with something that is not there.
    #[error("there is no program {0}")]
    NoProgram(String),
}

/// What the dialog knows.
#[derive(Debug, Default)]
pub struct Runner {
    /// Where the lines are kept.
    file: Option<PathBuf>,
    /// The last one is the newest.
    history: Vec<String>,
    programs: BTreeSet<String>,
    /// Which line of the history is looked at, and what was written before that.
    at: Option<usize>,
    draft: String,
}

impl Runner {
    /// Reads the lines from a file and the programs in the folders of `path`. This belongs on a thread that may wait.
    pub fn read(file: Option<PathBuf>, path: Option<&OsStr>) -> Self {
        let text = file.as_ref().and_then(|file| fs::read_to_string(file).ok()).unwrap_or_default();
        let mut runner = Self { file, programs: programs(path), ..Self::default() };
        text.lines().for_each(|line| runner.add(line));
        runner
    }

    /// Reads which programs there are once more, on a thread that may wait.
    pub fn programs(path: Option<&OsStr>) -> BTreeSet<String> {
        programs(path)
    }

    /// Knows these programs from now on.
    pub fn set_programs(&mut self, programs: BTreeSet<String>) {
        self.programs = programs;
    }

    fn add(&mut self, line: &str) {
        self.history.retain(|before| before != line);
        self.history.push(line.to_owned());
        let old = self.history.len().saturating_sub(MOST);
        self.history.drain(..old);
    }

    /// Remembers a line that was run, and returns what writes that down, on a thread that may wait. One that begins with a
    /// space is not remembered, as in a shell.
    pub fn note(&mut self, line: &str) -> impl FnOnce() -> io::Result<()> + Send + use<> {
        (self.at, self.draft) = (None, String::new());
        let keeps = !line.starts_with(' ') && !line.trim().is_empty() && !line.contains('\n');
        if keeps {
            self.add(line.trim());
        }
        let file = self.file.clone().filter(|_| keeps);
        let text = self.history.iter().flat_map(|line| [line, "\n"]).collect::<String>();
        move || file.map_or(Ok(()), |file| write(&file, &text))
    }

    /// The line before the one that is shown, when `written` is what is in the entry.
    pub fn older(&mut self, written: &str) -> Option<&str> {
        let at = match self.at {
            Some(at) => at.checked_sub(1)?,
            None => {
                let last = self.history.len().checked_sub(1)?;
                self.draft = written.to_owned();
                last
            }
        };
        self.at = Some(at);
        self.history.get(at).map(String::as_str)
    }

    /// The one after it, which is at last what the user had written.
    pub fn newer(&mut self) -> Option<&str> {
        let at = self.at? + 1;
        self.at = (at < self.history.len()).then_some(at);
        Some(self.at.map_or(&self.draft, |at| &self.history[at]))
    }

    /// Something else is in the entry. When that is not a line of the history, the next look at that begins at its end.
    pub fn typed(&mut self, written: &str) {
        self.at = self.at.filter(|at| self.history.get(*at).is_some_and(|line| line == written));
    }

    /// What the line can become: the lines from before first, then programs, then apps.
    pub fn complete(&self, written: &str, apps: &Apps) -> Vec<Completion> {
        let written = written.trim_start();
        if written.is_empty() {
            return Vec::new();
        }
        let is_longer = |line: &&String| line.starts_with(written) && **line != written;
        let before = self.history.iter().rev().filter(is_longer).take(OFFERED / 2);
        let before: Vec<_> = before.cloned().map(Completion::Before).collect();
        let is_there = |name: &str| before.iter().any(|completion| completion.line() == name);
        let programs = self.starting_with(written).filter(|name| *name != written && !is_there(name));
        let programs = programs.map(|name| Completion::Program(name.to_owned()));
        let wanted = written.to_lowercase();
        let has_word = |name: &str| {
            let name = name.to_lowercase();
            name.starts_with(&wanted) || name.match_indices(' ').any(|(at, _)| name[at + 1..].starts_with(&wanted))
        };
        let apps: Vec<_> = apps.iter().filter(|app| app.shown && has_word(&app.name)).take(OFFERED / 4).collect();
        let room = OFFERED - before.len() - apps.len();
        let programs: Vec<_> = programs.take(room).collect();
        let app = |app: &App| Completion::App { id: app.id.clone(), name: app.name.clone() };
        before.into_iter().chain(programs).chain(apps.into_iter().map(app)).collect()
    }

    /// The line with as much more of a program's name as all that begin like this have, as a shell has it with Tab.
    pub fn extend(&self, written: &str) -> Option<String> {
        if written.is_empty() || written.contains(char::is_whitespace) {
            return None;
        }
        let mut names = self.starting_with(written);
        let first = names.next()?;
        let same =
            |a: &str, b: &str| a.chars().zip(b.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        let common = names.fold(first.len(), |length: usize, name| length.min(same(first, name)));
        (common > written.len()).then(|| first[..common].to_owned())
    }

    fn starting_with<'a>(&'a self, start: &'a str) -> impl Iterator<Item = &'a str> {
        self.programs.range(start.to_owned()..).map(String::as_str).take_while(move |name| name.starts_with(start))
    }

    /// The app that a line starts: a program with its arguments, a line for the shell where it has something that only a shell
    /// knows, or an installed app by its name.
    pub fn app(&self, line: &str, terminal: bool, apps: &Apps) -> Result<App, Mistake> {
        let line = line.trim();
        let words = shlex::split(line).ok_or(Mistake::OpenQuote);
        let first = match &words {
            Ok(words) => words.first().ok_or(Mistake::Empty)?.clone(),
            Err(_) => line.split_whitespace().next().unwrap_or_default().to_owned(),
        };
        let made = |exec: Vec<String>| {
            let id = first.rsplit('/').next().unwrap_or_default().to_owned();
            App { id, name: line.to_owned(), exec, terminal, ..App::default() }
        };
        let is_there = if first.starts_with('/') { is_program(&first) } else { self.programs.contains(&first) };
        if !is_there {
            let named = |app: &&App| app.shown && app.name.to_lowercase() == line.to_lowercase();
            if let Some(app) = apps.iter().find(named) {
                return Ok(App { terminal: terminal || app.terminal, ..app.clone() });
            }
        }
        let words = words?;
        if is_for_a_shell(line, &words) {
            return Ok(made(vec!["sh".into(), "-c".into(), line.into()]));
        }
        if is_there { Ok(made(words)) } else { Err(Mistake::NoProgram(first)) }
    }
}

/// Whether a line has more in it than a program and its arguments. A `?` or a `&` alone is part of many addresses.
fn is_for_a_shell(line: &str, words: &[String]) -> bool {
    line.contains(['|', ';', '<', '>', '$', '`', '*'])
        || line.contains("&&")
        || words.iter().any(|word| word.starts_with('~'))
        || words.first().is_some_and(|word| word.contains('=') && !word.contains('/'))
}

fn is_program(path: impl AsRef<std::path::Path>) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

fn programs(path: Option<&OsStr>) -> BTreeSet<String> {
    let folders = path.map(|path| std::env::split_paths(path).collect::<Vec<_>>()).unwrap_or_default();
    let files = folders.iter().filter(|folder| folder.is_absolute()).filter_map(|folder| fs::read_dir(folder).ok());
    let files = files.flatten().flatten().filter(|file| is_program(file.path()));
    files.filter_map(|file| file.file_name().into_string().ok()).collect()
}

/// Whole or not at all. What is run can have a secret in it, so nobody else reads it.
fn write(file: &std::path::Path, text: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("new");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600).open(&new)?.write_all(text.as_bytes())?;
    fs::rename(new, file)
}
