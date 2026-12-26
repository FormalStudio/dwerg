//! The side of the service: who may say what, and the one file that is kept.

use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use rustix::net::sockopt::socket_peercred;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{Last, Login, Order, receive, send};

/// So many are heard at the same time. Anybody on the machine can connect.
const AT_ONCE: usize = 16;
/// Of so many people it is known which desktop they opened last.
const PEOPLE: usize = 256;

/// What the file has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    login: Login,
    /// Which start of the machine it was in.
    boot: String,
    shown: bool,
    desktops: BTreeMap<String, String>,
}

/// Knows the last login.
pub struct Keeper {
    folder: PathBuf,
    /// The user that the login screen runs as. Nobody else says who logs in, or hears it.
    greeter: u32,
    boot: String,
    kept: Option<Kept>,
}

impl Keeper {
    /// With what an earlier one has left in its folder. A file that cannot be read is as if there were none.
    pub fn new(folder: PathBuf, greeter: u32, boot: String) -> Self {
        let kept = match fs::read(folder.join("last")) {
            Ok(text) => serde_json::from_slice(&text)
                .inspect_err(|error| tracing::warn!(%error, "who logged in last cannot be read"))
                .ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                tracing::warn!(%error, "who logged in last cannot be read");
                None
            }
        };
        Self { folder, greeter, boot, kept }
    }

    fn opens(&mut self, from: u32, login: Login) -> io::Result<()> {
        self.only_greeter(from)?;
        let mut desktops = self.kept.take().map(|kept| kept.desktops).unwrap_or_default();
        if desktops.len() < PEOPLE || desktops.contains_key(&login.name) {
            desktops.insert(login.name.clone(), login.desktop.clone());
        }
        self.keep(Kept { login, boot: self.boot.clone(), shown: false, desktops })
    }

    fn shown(&mut self, from: u32) -> io::Result<()> {
        let Some(kept) = self.kept.clone() else { return Ok(()) };
        let is_theirs = kept.login.id.is_none_or(|id| id == from) && from != self.greeter;
        if !is_theirs || kept.shown || kept.boot != self.boot {
            return Ok(());
        }
        self.keep(Kept { shown: true, ..kept })
    }

    fn last(&self, from: u32) -> io::Result<Option<Last>> {
        self.only_greeter(from)?;
        let last = |kept: &Kept| Last {
            login: kept.login.clone(),
            is_unseen: !kept.shown && kept.boot == self.boot,
            desktops: kept.desktops.clone(),
        };
        Ok(self.kept.as_ref().map(last))
    }

    fn only_greeter(&self, from: u32) -> io::Result<()> {
        if from == self.greeter { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    /// Also where the file cannot be written: then it is known until this process ends.
    fn keep(&mut self, kept: Kept) -> io::Result<()> {
        let text = serde_json::to_vec(&kept)?;
        self.kept = Some(kept);
        let mut file = NamedTempFile::new_in(&self.folder)?;
        io::Write::write_all(&mut file, &text)?;
        file.persist(self.folder.join("last"))?;
        Ok(())
    }
}

/// Answers whoever connects. Does not return while the socket works.
pub fn serve(listener: &UnixListener, keeper: Keeper) -> io::Result<()> {
    let keeper = Arc::new(Mutex::new(keeper));
    for stream in listener.incoming() {
        let stream = stream?;
        // This one and the one that listens have it as well.
        if Arc::strong_count(&keeper) > AT_ONCE {
            continue;
        }
        let keeper = keeper.clone();
        let heard = std::thread::Builder::new().spawn(move || {
            if let Err(error) = answer(stream, &keeper) {
                tracing::debug!(%error, "somebody was not answered");
            }
        });
        if let Err(error) = heard {
            tracing::warn!(%error, "no thread to answer on");
        }
    }
    Ok(())
}

fn answer(mut stream: UnixStream, keeper: &Mutex<Keeper>) -> io::Result<()> {
    let from = socket_peercred(&stream)?.uid.as_raw();
    let order = receive(&mut stream)?;
    let mut keeper = keeper.lock().unwrap_or_else(PoisonError::into_inner);
    match order {
        Order::Opens(login) => keeper.opens(from, login)?,
        Order::Shown => keeper.shown(from)?,
        Order::Last => {
            let last = keeper.last(from)?;
            drop(keeper);
            return send(&mut stream, &last);
        }
    }
    drop(keeper);
    send(&mut stream, &())
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        path::Path,
        time::{Duration, Instant},
    };

    use super::*;

    const GREETER: u32 = 900;

    fn login(id: Option<u32>) -> Login {
        Login { name: "leo".into(), id, desktop: "dwerg".into() }
    }

    fn keeper(folder: &Path, boot: &str) -> Keeper {
        Keeper::new(folder.into(), GREETER, boot.into())
    }

    fn is_unseen(keeper: &Keeper) -> bool {
        keeper.last(GREETER).unwrap().unwrap().is_unseen
    }

    #[test]
    fn a_desktop_is_unseen_until_its_own_user_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut keeper = keeper(dir.path(), "a");
        assert_eq!(keeper.last(GREETER).unwrap(), None);
        keeper.opens(GREETER, login(Some(1000))).unwrap();
        for other in [1001, GREETER] {
            keeper.shown(other).unwrap();
            assert!(is_unseen(&keeper), "{other}");
        }
        keeper.shown(1000).unwrap();
        assert!(!is_unseen(&keeper));
        keeper.opens(GREETER, login(Some(1000))).unwrap();
        assert!(is_unseen(&keeper), "the next login is another one");
        keeper.opens(GREETER, login(None)).unwrap();
        keeper.shown(1001).unwrap();
        assert!(!is_unseen(&keeper), "the login screen did not know who it was");
    }

    #[test]
    fn nobody_but_the_login_screen_says_or_hears_who_logs_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut keeper = keeper(dir.path(), "a");
        assert!(keeper.opens(1000, login(Some(1000))).is_err());
        assert_eq!(keeper.last(GREETER).unwrap(), None);
        assert!(keeper.last(1000).is_err());
    }

    #[test]
    fn it_is_known_after_a_crash_and_a_start_but_not_as_a_failure_of_before() {
        let dir = tempfile::tempdir().unwrap();
        keeper(dir.path(), "a").opens(GREETER, login(Some(1000))).unwrap();
        assert!(is_unseen(&keeper(dir.path(), "a")));
        let mut next = keeper(dir.path(), "b");
        let desktops = BTreeMap::from([("leo".to_owned(), "dwerg".to_owned())]);
        let last = Last { login: login(Some(1000)), is_unseen: false, desktops: desktops.clone() };
        assert_eq!(next.last(GREETER).unwrap(), Some(last));
        next.shown(1000).unwrap();
        let other = Login { name: "ada".into(), id: Some(1001), desktop: "gnome".into() };
        next.opens(GREETER, other).unwrap();
        let known = keeper(dir.path(), "b").last(GREETER).unwrap().unwrap().desktops;
        assert_eq!((known.len(), &known["leo"], &known["ada"]), (2, &"dwerg".to_owned(), &"gnome".to_owned()));
        for text in ["", "{}", "[1", "\0\0"] {
            fs::write(dir.path().join("last"), text).unwrap();
            assert_eq!(keeper(dir.path(), "a").last(GREETER).unwrap(), None, "{text:?}");
        }
    }

    /// Both sides over a socket, where this test is the login screen.
    #[test]
    fn it_answers_while_others_say_nothing_or_too_much() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let me = rustix::process::getuid().as_raw();
        let keeper = Keeper::new(dir.path().into(), me, "a".into());
        std::thread::spawn(move || serve(&listener, keeper));
        let _silent: Vec<_> = (0..4).map(|_| UnixStream::connect(&socket).unwrap()).collect();
        let mut loud = UnixStream::connect(&socket).unwrap();
        // It hangs up in the middle of it.
        _ = loud.write_all(&vec![b'['; 1 << 20]);
        crate::tell(&socket, &Order::Opens(login(None))).unwrap();
        let last = crate::last(&socket).unwrap().unwrap();
        assert!(last.login == login(None) && last.is_unseen);
    }

    #[test]
    fn one_that_does_not_answer_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        assert!(crate::last(&socket).is_err(), "there is none");
        let _listener = UnixListener::bind(&socket).unwrap();
        let begin = Instant::now();
        assert!(crate::last(&socket).is_err());
        assert!(begin.elapsed() < Duration::from_secs(5));
    }
}
