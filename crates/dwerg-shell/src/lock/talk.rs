//! The lock's end of a PAM conversation.

use std::{
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    sync::Arc,
};

use async_io::Async;

use super::{
    pam::Proof,
    wire::{Order, Said, head},
};

/// The program that this process runs, also after an update has put another one in its place.
const OURSELVES: &str = "/proc/self/exe";

/// The process of a conversation. It ends when this is dropped, also in the middle of one, and a reader is free then.
pub struct Talk {
    process: Option<Child>,
    wire: Arc<Async<UnixStream>>,
}

impl Talk {
    /// Starts the process, which waits for the first [`Order::Begin`].
    pub fn start(proof: Proof) -> io::Result<Self> {
        let name = match proof {
            Proof::Password => "password",
            Proof::Fingerprint => "fingerprint",
        };
        Self::with(&["--authenticate", name])
    }

    /// Starts the one of the login screen, which waits for the first [`Order::User`].
    pub fn login() -> io::Result<Self> {
        Self::with(&["--login"])
    }

    fn with(arguments: &[&str]) -> io::Result<Self> {
        let (ours, theirs) = UnixStream::pair()?;
        let mut command = Command::new(OURSELVES);
        command.args(arguments).stdin(OwnedFd::from(theirs)).stdout(Stdio::null());
        let process = command.spawn()?;
        Ok(Self { process: Some(process), wire: Arc::new(Async::new(ours)?) })
    }

    /// Tells it something. The process reads one at a time, and there is always room for that.
    pub fn send(&self, order: &Order) -> io::Result<()> {
        self.wire.get_ref().write_all(&order.pack())
    }

    /// What it says from now on.
    pub fn listen(&self) -> Listener {
        Listener(self.wire.clone())
    }
}

impl Talk {
    /// Whether this is the conversation that a listener hears.
    pub fn is_heard_by(&self, listener: &Listener) -> bool {
        Arc::ptr_eq(&self.wire, &listener.0)
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        let Some(mut process) = self.process.take() else { return };
        // One that ended by itself is still there to be asked how.
        process.kill().ok();
        // A module can be in a call to a disk or a server that does not end at once.
        std::thread::spawn(move || process.wait());
    }
}

/// Hears a conversation.
pub struct Listener(Arc<Async<UnixStream>>);

impl Listener {
    /// The next thing it says, or an error when it has ended.
    pub async fn next(&self) -> io::Result<Said> {
        let mut start = [0; 3];
        self.fill(&mut start).await?;
        let (letter, length) = head(start)?;
        let mut text = vec![0; length];
        self.fill(&mut text).await?;
        Said::of(letter, &text)
    }

    async fn fill(&self, mut into: &mut [u8]) -> io::Result<()> {
        while !into.is_empty() {
            let read = self.0.read_with(|mut wire| wire.read(into)).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            into = &mut into[read..];
        }
        Ok(())
    }
}
