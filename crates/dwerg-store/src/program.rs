//! Runs a program for a transaction, reads what it says while it says it, and ends it when the user does.

use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use rustix::process::{Pid, Signal, kill_process_group};

use crate::{Error, Job, environment::tail, helper};

/// How a program is told that it should end.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// With a signal to it and to all that it started. One that is silent for too long is left alone all the same, as it can
    /// be in the middle of a change.
    Signal,
    /// The same, and one that is silent for too long is ended: it changes nothing on the machine.
    Kill,
    /// With a line on its input, as it belongs to somebody else and can not be sent a signal. It asks before the point of
    /// no return ([`helper::ASKS`]).
    Word,
}

/// How many programs are still running that nobody waits for any more.
static LEFT: AtomicUsize = AtomicUsize::new(0);

/// Whether a program that was given up on is still at work.
pub fn is_left() -> bool {
    LEFT.load(Ordering::Acquire) > 0
}

fn leave(mut child: Child) {
    LEFT.fetch_add(1, Ordering::AcqRel);
    thread::spawn(move || {
        let _ = child.wait();
        LEFT.fetch_sub(1, Ordering::AcqRel);
    });
}

/// Runs it to its end, or until it has said nothing for `silence`. It can end well after a cancel, when it was done before it
/// heard of that. `line` has each line that it says, on whichever of its two ways, and returns what it is told then. Only one
/// that ends by a word listens.
pub fn run(
    job: &Job,
    name: &str,
    mut command: Command,
    end: End,
    silence: Duration,
    mut line: impl FnMut(&str) -> Option<String>,
) -> Result<ExitStatus, Error> {
    let failed = |error: io::Error| Error::failed(name, error);
    let (says, said) = io::pipe().map_err(failed)?;
    command.stdout(said.try_clone().map_err(failed)?).stderr(said);
    if end == End::Word {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null()).process_group(0);
    }
    job.check()?;
    let mut child = command.spawn().map_err(failed)?;
    job.begun();
    // It has the ends that are written to. Nothing ever ends to be read as long as somebody else has them too.
    drop(command);
    let input: Input = Arc::new(Mutex::new(child.stdin.take()));
    let stoppable = job.on_cancel(ender(&child, end, input.clone()));
    let mut goes = false;
    let mut line = |said: &str| {
        // A cancel that was accepted has told it already.
        if end == End::Word && said == helper::ASKS && job.commit().is_ok() {
            goes = true;
            write(&input, helper::GO);
        }
        if let Some(word) = line(said) {
            write(&input, &word);
        }
    };
    let told = pieces(says);
    let mut rest = Vec::new();
    let is_late = loop {
        match told.recv_timeout(silence) {
            Ok(Ok(piece)) => {
                // A line can be long, so what had no end in it is not looked at again.
                let mut from = rest.len();
                rest.extend_from_slice(&piece);
                // A bar that is drawn over and over has no other end of its lines.
                while let Some(at) = rest[from..].iter().position(|byte| matches!(byte, b'\n' | b'\r')) {
                    let one: Vec<_> = rest.drain(..=from + at).collect();
                    line(String::from_utf8_lossy(&one[..from + at]).trim_end());
                    from = 0;
                }
            }
            Ok(Err(error)) => {
                line(&error.to_string());
                break false;
            }
            Err(RecvTimeoutError::Disconnected) => break false,
            Err(RecvTimeoutError::Timeout) => break true,
        }
    };
    if !rest.is_empty() {
        line(String::from_utf8_lossy(&rest).trim_end());
    }
    // From here on its number can become another's.
    drop(stoppable);
    let until = Instant::now() + if is_late { Duration::ZERO } else { silence };
    if let Some(status) = ended(&mut child, until).map_err(failed)? {
        return Ok(status);
    }
    match end {
        End::Kill => {
            kill(&mut child).map_err(failed)?;
            return Err(Error::TimedOut(name.into()));
        }
        // To the helper an input that ends is a no, until it was told to go.
        End::Word => drop(input.lock().unwrap_or_else(PoisonError::into_inner).take()),
        End::Signal => {}
    }
    leave(child);
    if end == End::Word && !goes {
        return Err(Error::TimedOut(name.into()));
    }
    Err(Error::Unknown(format!("{name} does not say anything any more, and may still be at work")))
}

/// What comes through a pipe. It is read to its end also when nobody listens any more, as a program that writes to nobody can
/// die of that in the middle of a change.
fn pieces(mut from: impl Read + Send + 'static) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let mut buffer = [0; 8192];
        loop {
            match from.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => drop(tell.send(Ok(buffer[..read].to_vec()))),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    let _ = tell.send(Err(error));
                    break;
                }
            }
        }
    });
    told
}

/// What one that ended has said, all of it.
pub struct Answer {
    /// What it ended with, if no signal ended it.
    pub code: Option<i32>,
    /// What it answered.
    pub stdout: String,
    /// What it said beside that.
    pub stderr: String,
}

/// Runs one that only has to answer, and returns what it says.
pub fn answer(job: Option<&Job>, name: &str, command: Command, patience: Duration) -> Result<String, Error> {
    let said = hear(job, name, command, patience)?;
    if said.code == Some(0) { Ok(said.stdout) } else { Err(Error::failed(name, tail(&said.stderr))) }
}

/// The same, also when it fails. A cancel ends it with all that it started, and so does the end of `patience`.
pub fn hear(job: Option<&Job>, name: &str, mut command: Command, patience: Duration) -> Result<Answer, Error> {
    let failed = |error: io::Error| Error::failed(name, error);
    let until = Instant::now() + patience;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    job.map_or(Ok(()), Job::check)?;
    let mut child = command.spawn().map_err(failed)?;
    let stoppable = job.map(|job| job.on_cancel(ender(&child, End::Signal, Input::default())));
    // Side by side: it waits for whichever of the two is full.
    let (stdout, stderr) = (whole(child.stdout.take()), whole(child.stderr.take()));
    let left = || until.saturating_duration_since(Instant::now());
    let said = stdout.recv_timeout(left()).and_then(|said| Ok((said, stderr.recv_timeout(left())?)));
    drop(stoppable);
    let status = ended(&mut child, if said.is_ok() { until } else { Instant::now() }).map_err(failed)?;
    if status.is_none() {
        kill(&mut child).map_err(failed)?;
    }
    job.map_or(Ok(()), Job::check)?;
    match (said, status) {
        (Ok((stdout, stderr)), Some(status)) => {
            let text = |said: Vec<u8>| String::from_utf8_lossy(&said).into_owned();
            Ok(Answer { code: status.code(), stdout: text(stdout), stderr: text(stderr) })
        }
        _ => Err(Error::TimedOut(name.into())),
    }
}

fn whole(from: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let mut said = Vec::new();
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut said);
        }
        let _ = tell.send(said);
    });
    told
}

/// How it ended, if it does until then.
fn ended(child: &mut Child, until: Instant) -> io::Result<Option<ExitStatus>> {
    loop {
        let status = child.try_wait()?;
        if status.is_some() || Instant::now() >= until {
            return Ok(status);
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Ends it with all that it started. It was not waited for yet, so its number is still its own.
fn kill(child: &mut Child) -> io::Result<()> {
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    child.wait().map(drop)
}

type Input = Arc<Mutex<Option<ChildStdin>>>;

fn write(input: &Input, word: &str) {
    if let Some(input) = input.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        // It may have ended by itself.
        let _ = input.write_all(format!("{word}\n").as_bytes()).and_then(|()| input.flush());
    }
}

fn ender(child: &Child, end: End, input: Input) -> impl FnMut() + Send + 'static {
    let group = (end != End::Word).then(|| Pid::from_child(child));
    move || match group {
        Some(group) => {
            let _ = kill_process_group(group, Signal::TERM);
        }
        None => write(&input, helper::CANCEL),
    }
}
