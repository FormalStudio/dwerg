//! The side of the service: who may say what, and the files that are kept.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, BufReader, Read},
    ops::RangeInclusive,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use rustix::net::sockopt::socket_peercred;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

use crate::{
    Access, CHANGE, DESKTOP, Known, Last, Login, MOST, Order, PATIENCE, PICTURES, Talk,
    held::{Held, OURS, Side, Terminals, cards, ends},
    record::Records,
    send,
};

/// So many are heard at the same time. Anybody on the machine can connect.
const AT_ONCE: usize = 16;
/// And so many of one user, who can send files that take as long as they like to close.
const OF_ONE: usize = 8;
/// Of so many people it is known which desktop they opened last.
const PEOPLE: usize = 256;

/// The names of the files.
const LAST: &str = "last";
const ACCESS: &str = "access";

/// What the file of the last login has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    login: Login,
    /// Which start of the machine it was in.
    boot: String,
    shown: bool,
    desktops: BTreeMap<String, String>,
}

/// Knows the last login, and what the login screen is to look like.
pub struct Keeper {
    folder: PathBuf,
    /// The user that the login screen runs as. Nobody else says who logs in, or hears it.
    greeter: u32,
    boot: String,
    kept: Option<Kept>,
    access: Access,
    records: Records,
    terminals: Arc<dyn Terminals>,
    held: Arc<Mutex<Held<Arc<dyn Terminals>>>>,
    /// Who sends pictures at the moment. Each user does so once at a time, and keeps no other one from it.
    sends: Sends,
    /// Somebody at the displays has said since this began that it is seen.
    is_seen: bool,
}

/// How many each user has at the moment who is heard.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<BTreeMap<u32, usize>>>);

/// One who is heard, until this is dropped.
struct Hearing(Heard, u32);

impl Heard {
    /// None where there are too many already.
    fn hear(&self, user: u32) -> Option<Hearing> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.values().sum::<usize>() >= AT_ONCE || all.get(&user).is_some_and(|count| *count >= OF_ONE) {
            return None;
        }
        *all.entry(user).or_default() += 1;
        Some(Hearing(self.clone(), user))
    }
}

impl Drop for Hearing {
    fn drop(&mut self) {
        let mut all = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = all.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                all.remove(&self.1);
            }
        }
    }
}

type Sends = Arc<Mutex<BTreeSet<u32>>>;

/// A user who sends pictures, until this is dropped.
struct Sending(Sends, u32);

impl Sending {
    fn new(all: Sends, user: u32) -> io::Result<Self> {
        let is_new = all.lock().unwrap_or_else(PoisonError::into_inner).insert(user);
        if is_new { Ok(Self(all, user)) } else { Err(io::ErrorKind::ResourceBusy.into()) }
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.1);
    }
}

/// What an earlier one has left. A file that cannot be read is as if there were none.
fn read<T: DeserializeOwned>(folder: &Path, name: &str) -> Option<T> {
    let read = fs::read(folder.join(name)).and_then(|text| Ok(serde_json::from_slice(&text)?));
    match read {
        Ok(read) => Some(read),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(%error, name, "what was kept cannot be read");
            None
        }
    }
}

impl Keeper {
    /// With what an earlier one has left in its folder. Only `people` have a look of their own.
    pub fn new(
        folder: PathBuf,
        greeter: u32,
        people: RangeInclusive<u32>,
        boot: String,
        terminals: impl Terminals + 'static,
    ) -> Self {
        let (kept, access) = (read(&folder, LAST), read(&folder, ACCESS).unwrap_or_default());
        let records = Records::new(folder.clone(), people);
        let terminals: Arc<dyn Terminals> = Arc::new(terminals);
        let mut held = Held::new(terminals.clone());
        // The service before this one has ended in the middle of a login. Any other time a session of before, which may never
        // have said that it was shown, would take the displays from the login screen.
        let is_between = terminals.active().is_ok_and(|terminal| terminal == OURS);
        if is_between && kept.as_ref().is_some_and(|kept: &Kept| kept.boot == boot && !kept.shown) {
            held.expect();
        }
        let held = Arc::new(Mutex::new(held));
        Self { folder, greeter, boot, kept, access, records, terminals, held, sends: Sends::default(), is_seen: false }
    }

    fn opens(&mut self, from: u32, login: Login) -> io::Result<()> {
        self.only_greeter(from)?;
        let mut desktops = self.kept.take().map(|kept| kept.desktops).unwrap_or_default();
        if desktops.len() < PEOPLE || desktops.contains_key(&login.name) {
            desktops.insert(login.name.clone(), login.desktop.clone());
        }
        self.held.lock().unwrap_or_else(PoisonError::into_inner).expect();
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

    fn known(&self, from: u32) -> io::Result<Known> {
        self.only_greeter(from)?;
        let last = |kept: &Kept| Last {
            login: kept.login.clone(),
            is_unseen: !kept.shown && kept.boot == self.boot,
            desktops: kept.desktops.clone(),
        };
        let is_boot = !self.is_seen && self.kept.as_ref().is_none_or(|kept| kept.boot != self.boot);
        Ok(Known { last: self.kept.as_ref().map(last), access: self.access, is_boot })
    }

    fn looks(&mut self, from: u32, access: Access) -> io::Result<()> {
        self.only_greeter(from)?;
        self.access = access;
        self.write(ACCESS, &access)
    }

    /// Who has the displays at a login: the login screen, and whoever it has let in last. Nobody else has a say in them.
    fn side(&self, from: u32) -> io::Result<Side> {
        if from == self.greeter {
            return Ok(Side::Greeter);
        }
        let last = self.kept.as_ref().filter(|kept| kept.boot == self.boot);
        let is_theirs = last.is_some_and(|kept| kept.login.id == Some(from));
        if is_theirs { Ok(Side::Session) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    fn only_greeter(&self, from: u32) -> io::Result<()> {
        if from == self.greeter { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    /// Also where the file cannot be written: then it is known until this process ends.
    fn keep(&mut self, kept: Kept) -> io::Result<()> {
        self.kept = Some(kept);
        self.write(LAST, &self.kept)
    }

    fn write(&self, name: &str, what: &impl Serialize) -> io::Result<()> {
        let mut file = NamedTempFile::new_in(&self.folder)?;
        io::Write::write_all(&mut file, &serde_json::to_vec(what)?)?;
        file.persist(self.folder.join(name))?;
        Ok(())
    }
}

/// Answers whoever connects. Does not return while the socket works.
pub fn serve(listener: &UnixListener, keeper: Keeper) -> io::Result<()> {
    let (keeper, all) = (Arc::new(Mutex::new(keeper)), Heard::default());
    for stream in listener.incoming() {
        let stream = stream?;
        let Ok(from) = socket_peercred(&stream).map(|peer| peer.uid.as_raw()) else { continue };
        let Some(hearing) = all.hear(from) else { continue };
        let keeper = keeper.clone();
        let heard = std::thread::Builder::new().spawn(move || {
            let _hearing = hearing;
            if let Err(error) = answer(stream, from, &keeper) {
                tracing::debug!(%error, "somebody was not answered");
            }
        });
        if let Err(error) = heard {
            tracing::warn!(%error, "no thread to answer on");
        }
    }
    Ok(())
}

fn answer(stream: UnixStream, from: u32, keeper: &Mutex<Keeper>) -> io::Result<()> {
    let mut stream = Talk::new(stream, PATIENCE);
    stream.files = keeper.lock().unwrap_or_else(PoisonError::into_inner).side(from).ok().map(|_| Vec::new());
    let mut stream = BufReader::new(stream);
    let mut order = Vec::new();
    (&mut stream).take(MOST).read_until(b'\n', &mut order)?;
    let order: Order = serde_json::from_slice(&order)?;
    let mut keeper = keeper.lock().unwrap_or_else(PoisonError::into_inner);
    match order {
        Order::Opens(login) => keeper.opens(from, login)?,
        Order::Shown => keeper.shown(from)?,
        Order::Access(access) => keeper.looks(from, access)?,
        Order::Hold | Order::Show | Order::Seen => {
            let (side, terminals, held) = (keeper.side(from)?, keeper.terminals.clone(), keeper.held.clone());
            keeper.is_seen |= order == Order::Seen;
            let is_ours = keeper.kept.as_ref().is_none_or(|kept| kept.login.desktop == DESKTOP);
            drop(keeper);
            let files = stream.get_mut().files.take().unwrap_or_default();
            let files = if order == Order::Hold { cards(&terminals, files)? } else { Vec::new() };
            stream.get_mut().until = Instant::now() + CHANGE;
            let mut now = held.lock().unwrap_or_else(PoisonError::into_inner);
            match order {
                Order::Hold => {
                    ends(&held, now.hold(side, files)?);
                    if side == Side::Greeter && !is_ours {
                        // Another desktop waits for its terminal, and asks nobody for it.
                        now.show(Side::Session)?;
                    }
                }
                Order::Show => now.show(side)?,
                _ => now.seen(side)?,
            }
            drop(now);
            return send(stream.get_mut(), &());
        }
        Order::Known => {
            let known = keeper.known(from)?;
            drop(keeper);
            return send(stream.get_mut(), &known);
        }
        Order::Has(mark) => {
            let records = keeper.records.clone();
            drop(keeper);
            return send(stream.get_mut(), &records.has(from, mark));
        }
        Order::Looks => {
            let (records, sends) = (keeper.records.clone(), keeper.sends.clone());
            drop(keeper);
            let _sending = Sending::new(sends, from)?;
            stream.get_mut().until = Instant::now() + PICTURES;
            records.keep(from, &mut stream)?;
            return send(stream.get_mut(), &());
        }
        Order::Look(user, part) => {
            keeper.only_greeter(from)?;
            let records = keeper.records.clone();
            drop(keeper);
            stream.get_mut().until = Instant::now() + PICTURES;
            return records.send(user, part, stream.get_mut());
        }
    }
    drop(keeper);
    send(stream.get_mut(), &())
}

#[cfg(test)]
mod tests {
    use std::{io::Write, time::Duration};

    use super::*;
    use crate::{Look, Nowhere, Paper, Part, held::tests::at};

    const GREETER: u32 = 900;

    fn login(id: Option<u32>) -> Login {
        Login { name: "leo".into(), id, desktop: "dwerg".into() }
    }

    fn keeper(folder: &Path, boot: &str) -> Keeper {
        Keeper::new(folder.into(), GREETER, 1000..=60_000, boot.into(), Nowhere)
    }

    fn last(keeper: &Keeper) -> Option<Last> {
        keeper.known(GREETER).unwrap().last
    }

    fn is_unseen(keeper: &Keeper) -> bool {
        last(keeper).unwrap().is_unseen
    }

    #[test]
    fn a_desktop_is_unseen_until_its_own_user_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut keeper = keeper(dir.path(), "a");
        assert_eq!(last(&keeper), None);
        keeper.opens(GREETER, login(Some(1000))).unwrap();
        for other in [1001, GREETER] {
            keeper.shown(other).unwrap();
            assert!(is_unseen(&keeper), "{other}");
        }
        keeper.shown(1000).unwrap();
        assert!(!is_unseen(&keeper));
        assert!(!keeper.known(GREETER).unwrap().is_boot, "a session was seen");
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
        assert!(keeper.looks(1000, Access { large_text: true, ..Access::default() }).is_err());
        assert_eq!(keeper.known(GREETER).unwrap(), Known { is_boot: true, ..Known::default() });
        assert!(keeper.known(1000).is_err());
    }

    #[test]
    fn it_is_known_after_a_crash_and_a_start_but_not_as_a_failure_of_before() {
        let dir = tempfile::tempdir().unwrap();
        keeper(dir.path(), "a").opens(GREETER, login(Some(1000))).unwrap();
        assert!(is_unseen(&keeper(dir.path(), "a")));
        let access = Access { high_contrast: true, ..Access::default() };
        keeper(dir.path(), "a").looks(GREETER, access).unwrap();
        assert_eq!(keeper(dir.path(), "b").known(GREETER).unwrap().access, access);
        let mut next = keeper(dir.path(), "b");
        let desktops = BTreeMap::from([("leo".to_owned(), "dwerg".to_owned())]);
        assert_eq!(last(&next), Some(Last { login: login(Some(1000)), is_unseen: false, desktops }));
        next.shown(1000).unwrap();
        let other = Login { name: "ada".into(), id: Some(1001), desktop: "gnome".into() };
        next.opens(GREETER, other).unwrap();
        let known = last(&keeper(dir.path(), "b")).unwrap().desktops;
        assert_eq!((known.len(), &known["leo"], &known["ada"]), (2, &"dwerg".to_owned(), &"gnome".to_owned()));
        for text in ["", "{}", "[1", "\0\0"] {
            fs::write(dir.path().join("last"), text).unwrap();
            assert_eq!(last(&keeper(dir.path(), "a")), None, "{text:?}");
        }
    }

    /// Both sides over a socket, where this test is the login screen.
    #[test]
    fn it_answers_while_others_say_nothing_or_too_much() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let me = rustix::process::getuid().as_raw();
        let keeper = Keeper::new(dir.path().into(), me, me..=me, "a".into(), Nowhere);
        std::thread::spawn(move || serve(&listener, keeper));
        let _silent: Vec<_> = (0..4).map(|_| UnixStream::connect(&socket).unwrap()).collect();
        let mut loud = UnixStream::connect(&socket).unwrap();
        // It hangs up in the middle of it.
        _ = loud.write_all(&vec![b'['; 1 << 20]);
        crate::tell(&socket, &Order::Opens(login(None))).unwrap();
        let access = Access { large_text: true, ..Access::default() };
        crate::tell(&socket, &Order::Access(access)).unwrap();
        let known = crate::known(&socket).unwrap();
        let last = known.last.unwrap();
        assert!(last.login == login(None) && last.is_unseen && known.access == access);
    }

    #[test]
    fn one_that_does_not_answer_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        assert!(crate::known(&socket).is_err(), "there is none");
        let _listener = UnixListener::bind(&socket).unwrap();
        let begin = Instant::now();
        assert!(crate::known(&socket).is_err());
        assert!(begin.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn only_who_was_let_in_has_a_say_in_the_displays() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = keeper(dir.path(), "a");
        assert_eq!(first.side(GREETER).unwrap(), Side::Greeter);
        assert!(first.side(1000).is_err());
        first.opens(GREETER, login(Some(1000))).unwrap();
        assert_eq!(first.side(1000).unwrap(), Side::Session);
        assert!(first.side(1001).is_err());
        first.opens(GREETER, login(None)).unwrap();
        assert!(first.side(1000).is_err(), "nobody knows who that is");
        first.opens(GREETER, login(Some(1000))).unwrap();
        assert!(keeper(dir.path(), "b").side(1000).is_err(), "that was before the machine was started again");
    }

    #[test]
    fn the_files_of_the_cards_come_over_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let me = rustix::process::getuid().as_raw();
        let terminals = at(7);
        let keeper = Keeper::new(dir.path().into(), me, me..=me, "a".into(), terminals.clone());
        let held = keeper.held.clone();
        std::thread::spawn(move || serve(&listener, keeper));
        let count = || held.lock().unwrap().count();
        let (kept, gone) = rustix::pipe::pipe().unwrap();
        crate::hold(&socket, vec![gone.try_clone().unwrap(), gone]).unwrap();
        assert_eq!((terminals.active().unwrap(), count()), (9, 2));
        crate::show(&socket).unwrap();
        assert_eq!((terminals.active().unwrap(), count()), (7, 2));
        let is_boot = || crate::known(&socket).unwrap().is_boot;
        assert!(is_boot());
        crate::tell(&socket, &Order::Seen).unwrap();
        assert!(!is_boot());
        assert_eq!(rustix::io::read(&kept, &mut [0; 1]), Ok(0), "nobody has the other end any more");
        assert!(crate::tell(&socket, &Order::Hold).is_err(), "there is nothing to hold");
        let other = Login { desktop: "gnome".into(), ..login(Some(1000)) };
        crate::tell(&socket, &Order::Opens(other)).unwrap();
        crate::hold(&socket, vec![kept]).unwrap();
        assert_eq!(terminals.active().unwrap(), 8, "it does not ask for that");
    }

    #[test]
    fn nobody_keeps_all_others_from_being_heard() {
        let all = Heard::default();
        let mut first: Vec<_> = (0..OF_ONE).map(|_| all.hear(1000).unwrap()).collect();
        assert!(all.hear(1000).is_none());
        let greeter = all.hear(GREETER).unwrap();
        first.pop();
        assert!(all.hear(1000).is_some(), "one of theirs has ended");
        let _others: Vec<_> = (1..OF_ONE as u32 + 1).map(|user| all.hear(user).unwrap()).collect();
        assert!(all.hear(2000).is_none(), "there are too many in all");
        drop(greeter);
        assert!(all.hear(2000).is_some());
    }

    #[test]
    fn one_that_starts_again_expects_a_session_only_in_the_middle_of_a_login() {
        let dir = tempfile::tempdir().unwrap();
        keeper(dir.path(), "a").opens(GREETER, login(Some(1000))).unwrap();
        for (terminal, boot, expected) in [(9, "a", true), (7, "a", false), (8, "a", false), (9, "b", false)] {
            let terminals = at(terminal);
            let next = Keeper::new(dir.path().into(), GREETER, 1000..=60_000, boot.into(), terminals.clone());
            let shows = next.held.lock().unwrap().show(Side::Session);
            assert_eq!(shows.is_ok(), expected, "{terminal} {boot}");
            assert_eq!(terminals.active().unwrap(), if expected { 8 } else { terminal });
        }
    }

    #[test]
    fn who_sends_pictures_keeps_only_themselves_from_it() {
        let all = Sends::default();
        let first = Sending::new(all.clone(), 1000).unwrap();
        assert!(Sending::new(all.clone(), 1000).is_err());
        assert!(Sending::new(all.clone(), 1001).is_ok());
        drop(first);
        assert!(Sending::new(all, 1000).is_ok());
    }

    #[test]
    fn a_look_goes_to_the_login_screen_with_its_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let me = rustix::process::getuid().as_raw();
        let keeper = Keeper::new(dir.path().into(), me, me..=me, "a".into(), Nowhere);
        std::thread::spawn(move || serve(&listener, keeper));
        let look = Look {
            mark: 5,
            papers: [(1920, 1080), (8, 2)].map(|size| Paper { size, at: None }).into(),
            ..Look::default()
        };
        let pictures = vec![vec![7; 1920 * 1080 * 3], vec![9; 48]];
        assert!(!crate::has(&socket, 5).unwrap());
        crate::looks(&socket, &look, pictures.clone()).unwrap();
        assert!(crate::has(&socket, 5).unwrap());
        for (at, pixels) in pictures.into_iter().enumerate() {
            assert!(crate::look(&socket, me, Some(Part::Paper(at))).unwrap() == (look.clone(), pixels), "{at}");
        }
        assert_eq!(crate::look(&socket, me, None).unwrap(), (look, Vec::new()));
        assert!(crate::look(&socket, me + 1, None).is_err());
    }
}
