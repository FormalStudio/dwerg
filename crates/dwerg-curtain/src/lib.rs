//! What outlives a change between the login screen and a session: who logged in last, into which desktop, and whether that ever
//! showed anything. A small service keeps it under a user of its own (`docs/research/greeter.md`), and both sides ask it by
//! [`tell`] and [`last`]. Without it a login works as well, and nobody is remembered.

use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

mod keeper;

pub use keeper::{Keeper, serve};

/// Where the service listens.
pub const SOCKET: &str = "/run/dwerg/curtain";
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
    /// The login screen asks for the last login.
    Last,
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

/// The last login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub login: Login,
    /// It was since the machine was started, and its desktop has not said that it showed anything. Only Dwerg's says so.
    pub is_unseen: bool,
}

/// Says something that needs no answer.
pub fn tell(socket: &Path, order: &Order) -> io::Result<()> {
    ask::<()>(socket, order)
}

/// The last login there was.
pub fn last(socket: &Path) -> io::Result<Option<Last>> {
    ask(socket, &Order::Last)
}

fn ask<T: DeserializeOwned>(socket: &Path, order: &Order) -> io::Result<T> {
    let mut stream = UnixStream::connect(socket)?;
    send(&mut stream, order)?;
    receive(&mut stream)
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
