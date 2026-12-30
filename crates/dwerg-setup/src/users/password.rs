//! Passwords: what holds one, what the system keeps of it, and the program that lets a user change their own.

use std::{
    ffi::{CStr, c_char, c_int, c_ulong, c_void},
    fmt,
    io::{self, PipeReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    ptr,
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use zeroize::Zeroizing;

use crate::Error;

/// A password. It is wiped when it is gone, and no log has it by accident: it has no text to show.
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub(super) fn text(&self) -> &str {
        &self.0
    }

    /// An entry of one line, and a program that asks for a line, cannot have such a one.
    fn check(&self) -> Result<(), Error> {
        let is_wrong = self.0.is_empty() || self.0.len() > LONGEST || self.0.chars().any(char::is_control);
        if is_wrong { Err(Error::NotTaken(String::new())) } else { Ok(()) }
    }
}

impl From<Zeroizing<String>> for Secret {
    fn from(text: Zeroizing<String>) -> Self {
        Self(text)
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

/// The most that PAM and `crypt` take, without the zero at the end.
const LONGEST: usize = 511;
// From `crypt.h`.
const SETTING: usize = 192;
const DATA: usize = 32_768;

#[link(name = "crypt")]
unsafe extern "C" {
    fn crypt_gensalt_rn(
        prefix: *const c_char,
        count: c_ulong,
        random: *const c_char,
        random_length: c_int,
        output: *mut c_char,
        output_size: c_int,
    ) -> *mut c_char;
    fn crypt_rn(phrase: *const c_char, setting: *const c_char, data: *mut c_void, size: c_int) -> *mut c_char;
}

/// What the system keeps of a password, in the way that its own programs do.
pub(super) fn hashed(password: &Secret) -> Result<Zeroizing<String>, Error> {
    password.check()?;
    let mut setting = [0 as c_char; SETTING];
    // SAFETY: without a prefix and random bytes it takes the system's own, and it writes no more than the size.
    let made = unsafe { crypt_gensalt_rn(ptr::null(), 0, ptr::null(), 0, setting.as_mut_ptr(), SETTING as c_int) };
    if made.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    hashed_with(password, &setting)
}

fn hashed_with(password: &Secret, setting: &[c_char]) -> Result<Zeroizing<String>, Error> {
    let mut phrase = Zeroizing::new(Vec::with_capacity(password.text().len() + 1));
    phrase.extend_from_slice(password.text().as_bytes());
    phrase.push(0);
    // It works in there, so the password is in it afterwards.
    let mut data = Zeroizing::new(vec![0u8; DATA]);
    // SAFETY: both texts end with a zero, and `data` is as large as the `crypt_data` that is all zeros at first. What it
    // returns points into that, or is null.
    let hash = unsafe {
        let hash = crypt_rn(phrase.as_ptr().cast(), setting.as_ptr(), data.as_mut_ptr().cast(), DATA as c_int);
        (!hash.is_null()).then(|| CStr::from_ptr(hash))
    };
    let hash = hash.ok_or_else(io::Error::last_os_error)?;
    Ok(Zeroizing::new(hash.to_str().map_err(io::Error::other)?.to_owned()))
}

/// Where `passwd` is: NixOS has the programs with more rights in a folder of their own.
const PLACES: [&str; 2] = ["/run/wrappers/bin/passwd", "/usr/bin/passwd"];
/// How long it may be silent. PAM waits for some seconds after a wrong password, and a server can take its time.
const SILENT: Duration = Duration::from_secs(60);

/// `passwd`, by which users change their own password. PAM decides, as everywhere, but it can only write the new one in a
/// program of root's.
#[derive(Clone, Debug)]
pub struct Passwd(PathBuf);

impl Default for Passwd {
    fn default() -> Self {
        let found = PLACES.into_iter().map(PathBuf::from).find(|place| place.exists());
        Self(found.unwrap_or_else(|| PLACES[1].into()))
    }
}

/// What it said, and what it was told.
#[derive(Default)]
struct Talk {
    /// Since the last answer.
    said: Vec<u8>,
    has_old: bool,
    /// How often it was told the new one.
    news: u32,
}

impl Passwd {
    /// Another program that talks as it does.
    pub fn at(program: impl Into<PathBuf>) -> Self {
        Self(program.into())
    }

    /// Gives this process' user another password. It waits for PAM, so it belongs on a thread that may.
    pub fn change(&self, old: &Secret, new: &Secret) -> Result<(), Error> {
        old.check().map_err(|_| Error::WrongPassword)?;
        new.check()?;
        // PAM's modules write to either, and their order counts.
        let (says, theirs) = io::pipe()?;
        let mut command = Command::new(&self.0);
        // What it asks is only known in English.
        command.env("LC_ALL", "C").stdin(Stdio::piped()).stdout(theirs.try_clone()?).stderr(theirs);
        let mut program = Program(command.spawn()?);
        // It has the ends of the pipe that are written to, which would never close.
        drop(command);
        let mut talk = Talk::default();
        while listen(&says, &mut talk.said)? {
            if let Some(answer) = talk.answer(old, new)? {
                let mut stdin = program.0.stdin.as_ref().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
                stdin.write_all(answer.text().as_bytes())?;
                stdin.write_all(b"\n")?;
            }
        }
        if program.0.wait()?.success() { Ok(()) } else { Err(talk.refusal()) }
    }
}

/// Ends with this, also in the middle of a question.
struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }
}

/// Adds what comes next. False at the end.
fn listen(mut says: &PipeReader, to: &mut Vec<u8>) -> Result<bool, Error> {
    let until = Instant::now() + SILENT;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let left = Timespec { tv_sec: left.as_secs() as i64, tv_nsec: left.subsec_nanos().into() };
        match poll(&mut [PollFd::new(says, PollFlags::IN)], Some(&left)) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::TimedOut).into()),
            Ok(_) => break,
            Err(Errno::INTR) => {}
            Err(error) => return Err(io::Error::from(error).into()),
        }
    }
    let mut some = [0; 512];
    let count = says.read(&mut some)?;
    to.extend_from_slice(&some[..count]);
    Ok(count > 0)
}

impl Talk {
    /// The answer to a question, if there is one at the end of what it said.
    fn answer<'a>(&mut self, old: &'a Secret, new: &'a Secret) -> Result<Option<&'a Secret>, Error> {
        let said = String::from_utf8_lossy(&self.said).into_owned();
        let question = said.rsplit('\n').next().unwrap_or_default().trim().to_lowercase();
        if !question.ends_with(':') {
            return Ok(None);
        }
        let answer = if question.contains("new") {
            // A module that does not like it says why and asks again, and would do so for ever.
            if self.news == 2 || (self.news > 0 && self.reason().is_some()) {
                return Err(self.refusal());
            }
            self.news += 1;
            new
        } else if question.contains("password") && self.news == 0 {
            if self.has_old {
                return Err(Error::WrongPassword);
            }
            self.has_old = true;
            old
        } else {
            // A password is no answer to anything else.
            return Err(Error::NotTaken(question));
        };
        self.said.clear();
        Ok(Some(answer))
    }

    /// What a module said since the last answer. The program's own words only say that it did not work.
    fn reason(&self) -> Option<String> {
        let said = String::from_utf8_lossy(&self.said);
        let mut lines = said.lines().map(str::trim).filter(|line| !line.is_empty() && !line.ends_with(':'));
        lines
            .find(|line| !["passwd:", "Changing password"].iter().any(|own| line.starts_with(own)))
            .map(|line| line.strip_prefix("BAD PASSWORD: ").unwrap_or(line).to_owned())
    }

    fn refusal(&self) -> Error {
        match self.reason() {
            Some(reason) => Error::NotTaken(reason),
            None if self.news > 0 => Error::NotTaken(String::new()),
            None if self.has_old => Error::WrongPassword,
            None => Error::Refused,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_knows_a_password_by_what_is_kept_of_it() {
        let secret = |text: &str| Secret::from(text.to_owned());
        let hash = hashed(&secret("Pärla-41 grün")).unwrap();
        assert!(hash.starts_with('$') && !hash.contains("rla-41"));
        let setting: Vec<_> = hash.bytes().chain([0]).map(|byte| byte as c_char).collect();
        assert_eq!(*hashed_with(&secret("Pärla-41 grün"), &setting).unwrap(), *hash);
        assert_ne!(*hashed_with(&secret("Pärla-41 grun"), &setting).unwrap(), *hash);
        assert_ne!(*hashed(&secret("Pärla-41 grün")).unwrap(), *hash, "each has a salt of its own");
        for wrong in ["", "a\nb", "a\0b", &"a".repeat(LONGEST + 1)] {
            assert!(matches!(hashed(&secret(wrong)), Err(Error::NotTaken(_))));
        }
    }
}
