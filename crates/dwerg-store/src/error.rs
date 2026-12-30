//! Why something did not work, in the kinds that the user can do something about.

use std::path::PathBuf;

/// Why a source could not be read, or a transaction came to nothing.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The user ended it, or said no to a question.
    #[error("cancelled")]
    Cancelled,
    /// The user did not give a password, or may not change this machine.
    #[error("not authorized to change the system")]
    Denied,
    /// A server could not be reached.
    #[error("no connection: {0}")]
    Offline(String),
    /// The repositories have moved on since the machine last looked. The system has to be updated first.
    #[error("the package lists are out of date, update the system first")]
    Stale,
    /// Another program is changing packages.
    #[error("another program is installing or removing software")]
    Busy,
    /// There is no such app or package any more.
    #[error("{0} was not found")]
    NotFound(String),
    /// It can not be there together with something else, or something else needs it.
    #[error("{0}")]
    Conflict(String),
    /// There is too little room on the disk.
    #[error("not enough disk space")]
    NoSpace,
    /// A package from the AUR did not build.
    #[error("{package} did not build")]
    Build {
        /// Which.
        package: String,
        /// Everything that the build said.
        log: PathBuf,
    },
    /// FormalSpec refused. It says why.
    #[error("{0}")]
    Spec(String),
    /// The FormalSpec of this machine is older than what the store asks of it. Nothing is changed with it, and nothing goes
    /// past it.
    #[error("the installed FormalSpec is too old for the store, update it first")]
    OldFormalSpec,
    /// The scripts of a package of the AUR, or what was built with them, are not those that were said yes to, or nobody was
    /// asked.
    #[error("{0}")]
    Unapproved(String),
    /// A program that only had to answer did not. What it began can still go on.
    #[error("{0} did not answer in time")]
    TimedOut(String),
    /// Nobody can say whether a change was made: what made it was not heard of again, or the machine could not be read after
    /// it. It can still go on. The machine has to be read before the same is asked for once more.
    #[error("it is not known whether the change was made: {0}")]
    Unknown(String),
    /// A program that this needs is not installed.
    #[error("{0} is not installed")]
    Missing(String),
    /// This can not be done, and it says why.
    #[error("{0}")]
    Unsupported(String),
    /// It did not go to its end, and what it had done until then stays.
    #[error("{error} ({} already changed)", done.join(", "))]
    Partly {
        /// The apps and packages that are not as they were.
        done: Vec<String>,
        /// Why it stopped.
        error: Box<Error>,
    },
    /// Anything else: the program, and the end of what it said.
    #[error("{program} failed: {said}")]
    Failed {
        /// Its name.
        program: String,
        /// Its last lines.
        said: String,
    },
}

impl Error {
    /// Of a program or a file, for what has no kind of its own.
    pub(crate) fn failed(program: impl Into<String>, said: impl ToString) -> Self {
        Self::Failed { program: program.into(), said: said.to_string() }
    }
}
