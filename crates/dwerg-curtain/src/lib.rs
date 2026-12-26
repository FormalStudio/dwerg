//! What outlives a change between the login screen and a session: who logged in last, into which desktop, whether that ever
//! showed anything, and how the login screen is to look. A small service keeps it under a user of its own (`docs/research/greeter.md`), and both sides ask it by
//! [`tell`] and [`known`]. Without it a login works as well, and nobody is remembered.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

mod keeper;

pub use keeper::{Keeper, serve};

/// Where the service listens.
pub const SOCKET: &str = "/run/dwerg/curtain";
/// Names another one, for tests.
const ELSEWHERE: &str = "DWERG_CURTAIN";
/// More is from nobody that means well.
const MOST: usize = 16 * 1024;
/// No side waits longer for the other: neither the login screen nor a desktop may stand still for this.
const PATIENCE: Duration = Duration::from_millis(500);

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

/// On a thread of its own: a service that hangs can hold up the connection itself, which takes no time limit.
fn ask<T: DeserializeOwned + Send + 'static>(socket: &Path, order: &Order) -> io::Result<T> {
    let (socket, order) = (socket.to_owned(), order.clone());
    let (tell, hear) = mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let answer = UnixStream::connect(socket).and_then(|mut stream| {
            send(&mut stream, &order)?;
            receive(&mut stream)
        });
        // Nobody waits for it any more when it comes too late.
        drop(tell.send(answer));
    })?;
    hear.recv_timeout(2 * PATIENCE).unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// The end of what is sent is the end of this side.
fn send(stream: &mut UnixStream, what: &impl Serialize) -> io::Result<()> {
    stream.set_write_timeout(Some(PATIENCE))?;
    stream.write_all(&serde_json::to_vec(what)?)?;
    stream.shutdown(Shutdown::Write)
}

fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let until = Instant::now() + PATIENCE;
    let (mut all, mut part) = (Vec::new(), [0; 1024]);
    loop {
        // One that sends a byte now and then is waited for no longer than one that sends nothing.
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut part) {
            Ok(0) => return Ok(serde_json::from_slice(&all)?),
            Ok(count) => all.extend_from_slice(&part[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
        if all.len() > MOST {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it says too much"));
        }
    }
}
