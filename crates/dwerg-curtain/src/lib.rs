//! What outlives a change between the login screen and a session: who logged in last, into which desktop, whether that ever
//! showed anything, and how the login screen is to look. A small service keeps it under a user of its own (`docs/research/greeter.md`), and both sides ask it by
//! [`tell`] and [`known`]. Without it a login works as well, and nobody is remembered.

use std::{
    collections::BTreeMap,
    io::{self, BufReader, BufWriter, IoSlice, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    net::Shutdown,
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use held::MOST_CARDS;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags,
    recvmsg, sendmsg,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

mod held;
mod keeper;
mod record;

pub use held::{Kernel, Nowhere, SESSION, Terminals};
pub use keeper::{Keeper, serve};
pub use record::{FACE, Look, PAPERS, Paper, Part};

/// The name of our own desktop's file, without its ending. Only this one says when it is to be seen.
pub const DESKTOP: &str = "dwerg";
/// Where the service listens.
pub const SOCKET: &str = "/run/dwerg/curtain";
/// Names another one, for tests.
const ELSEWHERE: &str = "DWERG_CURTAIN";
/// What the compositor ends with as a login screen whose program never works. Another start of it would do no better.
pub const NO_GREETER: u8 = 69;
/// More is from nobody that means well.
const MOST: u64 = 16 * 1024;
/// No side waits longer for the other: neither the login screen nor a desktop may stand still for this.
const PATIENCE: Duration = Duration::from_millis(500);
/// So long the kernel may take to change the terminal.
const CHANGE: Duration = Duration::from_secs(3);
/// So long one that comes tries to be seen, and how often. After that a login screen of another kind is of more use.
const COMES: Duration = Duration::from_secs(3);
const AGAIN: Duration = Duration::from_millis(50);
/// Pictures take longer, and nobody stands still for them.
const PICTURES: Duration = Duration::from_secs(10);
/// The login screen has the usual wallpaper until this one comes.
const PAPER: Duration = Duration::from_secs(3);

/// What is said to it, one on each connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Order {
    /// The login screen has let somebody in, and this is started now.
    Opens(Login),
    /// The session of whoever says it has shown its first picture.
    Shown,
    /// The login screen asks for all of it.
    Known,
    /// How the login screen is to look from now on.
    Access(Access),
    /// What is to be seen of whoever says it before they log in. A [`Look`] and the pixels of its pictures follow.
    Looks,
    /// Whether the last one of whoever says it has this mark.
    Has(u64),
    /// The login screen asks for the [`Look`] of this user, and for one of its pictures.
    Look(u32, Option<Part>),
    /// Whoever says it goes, and its last picture is to stay on the displays. The files of its cards come with it.
    Hold,
    /// Whoever says it comes. Its terminal has no text any more, and is to be the one that is seen.
    Show,
    /// It has a picture on each display.
    Seen,
}

/// Somebody who was let in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// What they log in as.
    pub name: String,
    /// Their number, where the login screen knows it.
    pub id: Option<u32>,
    /// The name of the desktop's file, without its ending.
    pub desktop: String,
}

/// All that it knows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    /// None before the first login.
    pub last: Option<Last>,
    pub access: Access,
    /// Nothing was seen since the machine started but what it shows meanwhile.
    pub is_boot: bool,
}

/// What somebody needs to use the login screen. It is the same for all, since nobody has logged in there yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    pub large_text: bool,
    pub high_contrast: bool,
    pub reduced_motion: bool,
}

/// The last login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub login: Login,
    /// It was since the machine was started, and its desktop has not said that it showed anything. Only Dwerg's says so.
    pub is_unseen: bool,
    /// Which desktop each one who logged in has opened last.
    pub desktops: BTreeMap<String, String>,
}

/// Where to find it.
pub fn socket() -> PathBuf {
    std::env::var_os(ELSEWHERE).map_or_else(|| SOCKET.into(), Into::into)
}

/// Says something that needs no answer.
pub fn tell(socket: &Path, order: &Order) -> io::Result<()> {
    ask::<()>(socket, order)
}

/// What there is to know before anybody logs in.
pub fn known(socket: &Path) -> io::Result<Known> {
    ask(socket, &Order::Known)
}

/// Has this user's own look and pictures kept in place of those of before: the picture of the user where it has one, and then
/// its wallpapers, red, green and blue of each pixel.
pub fn looks(
    socket: &Path,
    look: &Look,
    pictures: impl IntoIterator<Item = Vec<u8>> + Send + 'static,
) -> io::Result<()> {
    let look = look.clone();
    apart(socket, PICTURES, move |stream| {
        let mut stream = BufWriter::new(stream);
        serde_json::to_writer(&mut stream, &Order::Looks)?;
        stream.write_all(b"\n")?;
        look.write(&mut stream)?;
        pictures.into_iter().try_for_each(|picture| stream.write_all(&picture))?;
        let mut stream = stream.into_inner()?;
        stream.ends()?;
        receive(&mut stream)
    })
}

/// Whether what is kept of this user has this mark, so that nothing has to be sent.
pub fn has(socket: &Path, mark: u64) -> io::Result<bool> {
    ask(socket, &Order::Has(mark))
}

/// How a user's desktop looks, and the pixels of a picture where it has that.
pub fn look(socket: &Path, user: u32, part: Option<Part>) -> io::Result<(Look, Vec<u8>)> {
    let patience = if matches!(part, Some(Part::Paper(_))) { PAPER } else { PATIENCE };
    apart(socket, patience, move |mut stream| {
        send(&mut stream, &Order::Look(user, part))?;
        record::receive(&mut BufReader::new(stream), part)
    })
}

/// Leaves what is on the displays of these cards, until somebody else has a picture for them. When this returns the caller can end
/// without a black moment.
pub fn hold(socket: &Path, cards: Vec<OwnedFd>) -> io::Result<()> {
    apart(socket, CHANGE, move |mut stream| {
        let cards: Vec<_> = cards.iter().map(AsFd::as_fd).collect();
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST_CARDS))];
        let mut with = SendAncillaryBuffer::new(&mut space);
        if !with.push(SendAncillaryMessage::ScmRights(&cards)) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "so many cards cannot be held"));
        }
        // They go with the first byte, which the other side reads by itself.
        sendmsg(&stream.stream, &[IoSlice::new(b" ")], &mut with, SendFlags::NOSIGNAL)?;
        send(&mut stream, &Order::Hold)?;
        receive(&mut stream)
    })
}

/// Whether this process has a terminal beside those that the service changes between: it is another login screen, for a second
/// user, or the session after one. greetd has it be seen then.
pub fn is_beside() -> bool {
    std::env::var("XDG_VTNR").is_ok_and(|terminal| is_another(&terminal))
}

fn is_another(terminal: &str) -> bool {
    terminal.parse().is_ok_and(|terminal| !held::is_of_a_login(terminal))
}

/// Has this side be seen, in place of the one that has gone.
pub fn show(socket: &Path) -> io::Result<()> {
    apart(socket, CHANGE, move |mut stream| {
        send(&mut stream, &Order::Show)?;
        receive(&mut stream)
    })
}

/// The same, for as long as the service or the terminals can take. `first` is the login screen's. A session that somebody has
/// left for another terminal meanwhile is seen when they come back, and one that is started by somebody else has its terminal
/// from them. A service that has died comes back within that time.
pub fn come(socket: &Path, first: bool) -> io::Result<()> {
    if is_beside() {
        return Ok(());
    }
    come_from(socket, first, COMES, held::active)
}

fn come_from(socket: &Path, first: bool, patience: Duration, active: impl Fn() -> io::Result<u32>) -> io::Result<()> {
    let until = Instant::now() + patience;
    loop {
        let Err(error) = show(socket) else { return Ok(()) };
        let is_left = || active().is_ok_and(|now| !held::is_of_a_login(now));
        if !first && is_left() {
            return Ok(());
        }
        if Instant::now() > until {
            return Err(error);
        }
        std::thread::sleep(AGAIN);
    }
}

fn ask<T: DeserializeOwned + Send + 'static>(socket: &Path, order: &Order) -> io::Result<T> {
    let order = order.clone();
    apart(socket, PATIENCE, move |mut stream| {
        send(&mut stream, &order)?;
        receive(&mut stream)
    })
}

/// On a thread of its own: a service that hangs can hold up the connection itself, which takes no time limit.
fn apart<T: Send + 'static>(
    socket: &Path,
    patience: Duration,
    talk: impl FnOnce(Talk) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let socket = socket.to_owned();
    let (tell, hear) = mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let answer = UnixStream::connect(socket).and_then(|stream| talk(Talk::new(stream, patience)));
        // Nobody waits for it any more when it comes too late.
        drop(tell.send(answer));
    })?;
    hear.recv_timeout(2 * patience).unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// A connection that ends at some time, however slowly the other side says something.
struct Talk {
    stream: UnixStream,
    until: Instant,
    /// Files that came with what was read, if any may come. To close one can take as long as whoever made it likes.
    files: Option<Vec<OwnedFd>>,
}

impl Talk {
    fn new(stream: UnixStream, patience: Duration) -> Self {
        Self { stream, until: Instant::now() + patience, files: None }
    }

    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(Some(left)) }
    }

    /// The end of what is sent is the end of this side.
    fn ends(&mut self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Write)
    }
}

impl Read for Talk {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        let Some(files) = &mut self.files else { return self.stream.read(into) };
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST_CARDS))];
        let mut with = RecvAncillaryBuffer::new(&mut space);
        let read = recvmsg(&self.stream, &mut [IoSliceMut::new(into)], &mut with, RecvFlags::CMSG_CLOEXEC)?.bytes;
        for message in with.drain() {
            if let RecvAncillaryMessage::ScmRights(came) = message {
                let room = MOST_CARDS.saturating_sub(files.len());
                files.extend(came.take(room));
            }
        }
        Ok(read)
    }
}

impl Write for Talk {
    fn write(&mut self, from: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        self.stream.write(from)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn send(stream: &mut Talk, what: &impl Serialize) -> io::Result<()> {
    stream.write_all(&serde_json::to_vec(what)?)?;
    stream.ends()
}

/// All that comes until the end.
fn receive<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let mut all = Vec::new();
    stream.take(MOST + 1).read_to_end(&mut all)?;
    if all.len() as u64 > MOST {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "it says too much"));
    }
    Ok(serde_json::from_slice(&all)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::{held::OURS, *};

    #[test]
    fn a_login_screen_for_a_second_user_has_another_terminal() {
        assert_eq!(["2", "7", "8", "9", "", "x"].map(is_another), [true, false, false, false, false, false]);
    }

    /// It can have died with the picture of the login screen, whose terminal nobody else leaves for the session.
    #[test]
    fn a_session_waits_for_a_service_that_is_away_unless_it_was_started_by_somebody_else() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("socket");
        let comes = |terminal| come_from(&socket, false, 2 * AGAIN, || Ok(terminal));
        assert_eq!(comes(OURS).unwrap_err().kind(), io::ErrorKind::NotFound);
        comes(2).unwrap();
        let comes_back = std::thread::spawn({
            let socket = socket.clone();
            move || {
                std::thread::sleep(2 * AGAIN);
                let (mut stream, _) = std::os::unix::net::UnixListener::bind(socket).unwrap().accept().unwrap();
                stream.read_to_end(&mut Vec::new()).unwrap();
                stream.write_all(&serde_json::to_vec(&()).unwrap()).unwrap();
            }
        });
        come_from(&socket, false, COMES, || Ok(OURS)).unwrap();
        comes_back.join().unwrap();
    }
}
