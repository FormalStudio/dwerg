//! The last picture of who leaves, until who comes has one of their own. A framebuffer goes with the file it was made on, and
//! the kernel draws its console over it as soon as a terminal that shows text is the one that is seen. So this has both: a copy
//! of the file, and a terminal without text.

use std::{
    fs, io,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::FileTypeExt,
    },
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use rustix::fs::{fstat, major};

/// The terminal of the login screen, as `packaging/system/greeter-env.conf` has it.
const GREETER: u32 = 7;
/// That of the sessions it starts.
pub const SESSION: u32 = 8;
/// Ours, as `packaging/system/dwerg-curtain.service` has it.
pub const OURS: u32 = 9;
/// Where systems have a login in text.
const FIRST: u32 = 1;

/// Nobody has anything for the displays after so long, and the old picture would only seem to hang.
pub const HOLDS: Duration = Duration::from_secs(10);
/// How long the kernel may take to change the terminal. Who has it is asked first.
const CHANGES: Duration = Duration::from_secs(2);
/// The kernel's number for graphics cards.
const CARDS: u32 = 226;
/// So many cards at most have displays.
pub const MOST_CARDS: usize = 8;

/// Who asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Greeter,
    Session,
}

impl Side {
    fn terminal(self) -> u32 {
        match self {
            Self::Greeter => GREETER,
            Self::Session => SESSION,
        }
    }
}

/// The terminals of the machine.
pub trait Terminals: Send + Sync {
    fn active(&self) -> io::Result<u32>;
    fn activate(&self, terminal: u32) -> io::Result<()>;

    /// Whether this is the file of a graphics card. Somebody else has opened it, so this can take as long as they like.
    fn is_card(&self, file: &OwnedFd) -> bool {
        let link = format!("/proc/self/fd/{}", file.as_raw_fd());
        fs::metadata(link).is_ok_and(|is| is.file_type().is_char_device())
            && fstat(file).is_ok_and(|is| major(is.st_rdev) == CARDS)
    }
}

/// The pictures that are held, as the files of the cards that show them.
pub struct Held<T> {
    terminals: T,
    files: Vec<OwnedFd>,
    /// Somebody was let in whose session has not come yet. It is good for one.
    is_expected: bool,
    /// Counts what was held, so that the end of one is not that of the next.
    number: u64,
}

impl<T: Terminals> Held<T> {
    pub fn new(terminals: T) -> Self {
        Self { terminals, files: Vec::new(), is_expected: false, number: 0 }
    }

    /// The login screen has let somebody in.
    pub fn expect(&mut self) {
        self.is_expected = true;
    }

    /// Keeps what is on the displays of these [`cards`], whose owner goes. Returns once it can go. Says which one this is.
    pub fn hold(&mut self, from: Side, files: Vec<OwnedFd>) -> io::Result<u64> {
        // Who is not seen has no picture to leave.
        self.only_at(&[from.terminal()])?;
        self.files = files;
        self.number += 1;
        self.change(OURS).inspect_err(|_| self.files.clear())?;
        Ok(self.number)
    }

    /// Has the terminal of who comes be seen. What is held stays on the displays.
    pub fn show(&mut self, from: Side) -> io::Result<()> {
        // A session comes once after each login, and takes the displays from nobody but the login screen.
        if from == Side::Session && !(self.is_expected && is_of_a_login(self.terminals.active()?)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.change(from.terminal())?;
        self.is_expected = false;
        Ok(())
    }

    /// Who comes has a picture on each display.
    pub fn seen(&mut self, from: Side) -> io::Result<()> {
        self.only_at(&[from.terminal()])?;
        self.files.clear();
        Ok(())
    }

    /// Nobody has come.
    pub fn expire(&mut self, which: u64) {
        if self.number == which && !self.files.is_empty() {
            tracing::warn!("nobody has taken the displays, so the last picture goes");
            self.files.clear();
            // Nothing is ever on ours.
            if self.only_at(&[OURS]).is_ok()
                && let Err(error) = self.change(FIRST)
            {
                tracing::error!(%error, "the displays stay black");
            }
        }
    }

    /// How many cards are held.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.files.len()
    }

    fn only_at(&self, terminals: &[u32]) -> io::Result<()> {
        if terminals.contains(&self.terminals.active()?) { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    fn change(&self, to: u32) -> io::Result<()> {
        let begin = Instant::now();
        if self.terminals.active()? != to {
            self.terminals.activate(to)?;
        }
        while self.terminals.active()? != to {
            if begin.elapsed() > CHANGES {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }
}

/// These files, if they are such that can be held. Nothing is locked meanwhile.
pub fn cards(terminals: &impl Terminals, files: Vec<OwnedFd>) -> io::Result<Vec<OwnedFd>> {
    if files.is_empty() || !files.iter().all(|file| terminals.is_card(file)) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "that is no graphics card"));
    }
    Ok(files)
}

/// The terminal that is seen.
pub fn active() -> io::Result<u32> {
    let name = fs::read_to_string("/sys/class/tty/tty0/active")?;
    let number = name.trim().strip_prefix("tty").and_then(|number| number.parse().ok());
    number.ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// Whether it is one of those that a login goes through.
pub fn is_of_a_login(terminal: u32) -> bool {
    [GREETER, SESSION, OURS].contains(&terminal)
}

/// The kernel's terminals, by the one that systemd has given to this process.
pub struct Kernel(());

impl Terminals for Kernel {
    fn active(&self) -> io::Result<u32> {
        active()
    }

    fn activate(&self, terminal: u32) -> io::Result<()> {
        ioctl(VT_ACTIVATE, terminal.into())
    }
}

// From `linux/vt.h` and `linux/kd.h`.
const KDSETMODE: libc::Ioctl = 0x4b3a;
const KD_GRAPHICS: libc::c_ulong = 1;
const VT_SETMODE: libc::Ioctl = 0x5602;
const VT_RELDISP: libc::Ioctl = 0x5605;
const VT_ACTIVATE: libc::Ioctl = 0x5606;
const VT_PROCESS: libc::c_char = 1;
const VT_ACKACQ: libc::c_ulong = 2;

#[repr(C)]
struct Mode {
    mode: libc::c_char,
    waits: libc::c_char,
    leaves: libc::c_short,
    comes: libc::c_short,
    unused: libc::c_short,
}

fn ioctl(request: libc::Ioctl, with: libc::c_ulong) -> io::Result<()> {
    // SAFETY: each of these requests takes a number, and none of them an address.
    let result = unsafe { libc::ioctl(0, request, with) };
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The kernel only leaves a terminal in graphics mode when its owner says yes to that. A signal handler can do so.
extern "C" fn leaves(_: libc::c_int) {
    // SAFETY: `ioctl` is a system call and nothing more, and the request takes a number.
    unsafe { libc::ioctl(0, VT_RELDISP, 1 as libc::c_ulong) };
}

extern "C" fn comes(_: libc::c_int) {
    // SAFETY: the same.
    unsafe { libc::ioctl(0, VT_RELDISP, VT_ACKACQ) };
}

impl Kernel {
    /// Has the kernel draw nothing on the terminal that is this process's input. Without one the login works too.
    pub fn new() -> io::Result<Self> {
        for (signal, act) in [(libc::SIGUSR1, leaves as *const ()), (libc::SIGUSR2, comes as *const ())] {
            // SAFETY: neither handler does more than a system call.
            if unsafe { libc::signal(signal, act as libc::sighandler_t) } == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        let mode = Mode {
            mode: VT_PROCESS,
            waits: 0,
            leaves: libc::SIGUSR1 as libc::c_short,
            comes: libc::SIGUSR2 as libc::c_short,
            unused: 0,
        };
        // SAFETY: the kernel reads one `vt_mode` from there, and this has its layout.
        if unsafe { libc::ioctl(0, VT_SETMODE, &raw const mode) } < 0 {
            return Err(io::Error::last_os_error());
        }
        ioctl(KDSETMODE, KD_GRAPHICS)?;
        Ok(Self(()))
    }
}

/// None of the terminals are ours.
pub struct Nowhere;

impl Terminals for Nowhere {
    fn active(&self) -> io::Result<u32> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn activate(&self, _: u32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Terminals for Arc<dyn Terminals> {
    fn active(&self) -> io::Result<u32> {
        (**self).active()
    }

    fn activate(&self, terminal: u32) -> io::Result<()> {
        (**self).activate(terminal)
    }

    fn is_card(&self, file: &OwnedFd) -> bool {
        (**self).is_card(file)
    }
}

/// Lets go of a picture when its time is over.
pub fn ends<T: Terminals + 'static>(held: &Arc<Mutex<Held<T>>>, which: u64) {
    let held = held.clone();
    let waits = std::thread::Builder::new().name("ends".into()).spawn(move || {
        std::thread::sleep(HOLDS);
        held.lock().unwrap_or_else(PoisonError::into_inner).expire(which);
    });
    if let Err(error) = waits {
        tracing::warn!(%error, "the last picture stays until somebody comes");
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// Terminals that change at once, and take any file for a card.
    #[derive(Clone, Default)]
    pub struct Fake(pub Arc<AtomicU32>);

    impl Terminals for Fake {
        fn active(&self) -> io::Result<u32> {
            Ok(self.0.load(Ordering::Relaxed))
        }

        fn activate(&self, terminal: u32) -> io::Result<()> {
            self.0.store(terminal, Ordering::Relaxed);
            Ok(())
        }

        fn is_card(&self, _: &OwnedFd) -> bool {
            true
        }
    }

    pub fn at(terminal: u32) -> Fake {
        Fake(Arc::new(AtomicU32::new(terminal)))
    }

    fn file() -> OwnedFd {
        fs::File::open("/dev/null").unwrap().into()
    }

    #[test]
    fn a_picture_is_held_from_the_login_screen_to_the_session_and_back() {
        let terminals = at(1);
        let mut held = Held::new(terminals.clone());
        held.show(Side::Greeter).unwrap();
        assert_eq!(terminals.active().unwrap(), GREETER);
        held.expect();
        for (goes, comes) in [(Side::Greeter, Side::Session), (Side::Session, Side::Greeter)] {
            held.hold(goes, vec![file(), file()]).unwrap();
            assert_eq!((terminals.active().unwrap(), held.files.len()), (OURS, 2));
            held.show(comes).unwrap();
            assert_eq!((terminals.active().unwrap(), held.files.len()), (comes.terminal(), 2), "it has no picture yet");
            held.seen(comes).unwrap();
            assert!(held.files.is_empty());
        }
    }

    #[test]
    fn nobody_takes_the_displays_from_a_terminal_that_is_not_theirs() {
        let terminals = at(3);
        let mut held = Held::new(terminals.clone());
        assert!(held.show(Side::Session).is_err());
        assert!(held.hold(Side::Session, vec![file()]).is_err());
        assert!(held.hold(Side::Greeter, vec![file()]).is_err());
        assert_eq!((terminals.active().unwrap(), held.files.len()), (3, 0));
        held.show(Side::Greeter).unwrap();
        assert!(held.show(Side::Session).is_err(), "nobody was let in");
        held.expect();
        held.show(Side::Session).unwrap();
        assert!(held.seen(Side::Greeter).is_err());
        held.show(Side::Greeter).unwrap();
        assert!(held.show(Side::Session).is_err(), "that session was there already");
        assert_eq!(terminals.active().unwrap(), GREETER);
    }

    #[test]
    fn a_picture_goes_after_a_while_and_not_the_next_one_with_it() {
        let terminals = at(GREETER);
        let mut held = Held::new(terminals.clone());
        let first = held.hold(Side::Greeter, vec![file()]).unwrap();
        held.expect();
        held.show(Side::Session).unwrap();
        let second = held.hold(Side::Session, vec![file()]).unwrap();
        held.expire(first);
        assert_eq!(held.files.len(), 1);
        held.expire(second);
        assert!(held.files.is_empty());
        assert_eq!(terminals.active().unwrap(), FIRST, "nobody is left in front of a black display");
    }

    #[test]
    fn only_the_files_of_cards_are_held() {
        assert!(cards(&Nowhere, vec![file()]).is_err());
        assert!(cards(&at(GREETER), Vec::new()).is_err());
        assert_eq!(cards(&at(GREETER), vec![file()]).unwrap().len(), 1);
    }
}
