//! The layouts that programs type by. Each is compiled by a process of its own, so that nothing here waits for one.
//!
//! A program decides how long that takes: a layout can have xkbcommon read a file with every few bytes of it, and also one that
//! never ends. Only a process can be ended then, so it has a time to be ready in, and a program whose layout is not is ended
//! as well.

use std::{
    collections::VecDeque,
    ffi::OsStr,
    io::{self, Read as _, Write as _},
    os::fd::AsFd as _,
    process::{Command, Stdio},
    sync::{Arc, Weak},
    thread,
    time::Duration,
};

use smithay::{
    input::keyboard::KeymapFile,
    reexports::calloop::{
        channel::{Event, Sender, channel},
        ping::{Ping, make_ping},
    },
    wayland::virtual_keyboard::{ClientKeymap, PendingKeymap, WaitingRequests},
};

use super::layout_text;
use crate::{
    State, TimerId,
    process::{Process, Reap},
};

const HELPER: &str = "--dwerg-layout";

/// The four largest layouts of xkeyboard-config in one take less than 10 ms.
const TIME: Duration = Duration::from_secs(2);

/// How many are compiled at a time. A program has one at most, so it takes this many to hold up another one.
const MOST: usize = 4;

/// The most bytes of a layout as xkbcommon writes it.
const LONGEST: u64 = 16 << 20;

/// How many requests that have waited are done before everybody else has a turn.
const AT_A_TIME: usize = 256;

/// What came of the layout with this number.
type Compiled = (u64, Option<KeymapFile>);

#[derive(Default)]
pub(super) struct Keymaps {
    waiting: VecDeque<(PendingKeymap, ClientKeymap)>,
    now: Vec<Compiles>,
    /// The number of the last one that was begun.
    number: u64,
    /// Those of the programs that wait no more, who take turns.
    due: VecDeque<WaitingRequests>,
    tell: Option<(Sender<Compiled>, Ping)>,
    /// Counts what had the keyboard.
    pub(super) focus: u64,
}

struct Compiles {
    number: u64,
    /// None once it is too late. Its process has not ended before it is gone from the list.
    pending: Option<PendingKeymap>,
    late: TimerId,
    process: Weak<Process>,
}

impl State {
    pub(super) fn compile_in_turn(&mut self, pending: PendingKeymap, layout: ClientKeymap) {
        self.seats.typed.keymaps.waiting.push_back((pending, layout));
        self.next_keymaps();
    }

    fn next_keymaps(&mut self) {
        while self.seats.typed.keymaps.now.len() < MOST
            && let Some((pending, layout)) = self.seats.typed.keymaps.waiting.pop_front()
        {
            if !pending.is_wanted() {
                continue;
            }
            match self.begin_keymap(layout) {
                Ok(mut compiles) => {
                    compiles.pending = Some(pending);
                    self.seats.typed.keymaps.now.push(compiles);
                }
                Err(error) => {
                    tracing::error!(%error, "no layout of a program is compiled");
                    pending.compiled(self, None);
                }
            }
        }
    }

    fn begin_keymap(&mut self, layout: ClientKeymap) -> io::Result<Compiles> {
        let (tell, _) = self.hears_of_keymaps()?;
        let (file, size) = layout.into_parts();
        let mut command = Command::new("/proc/self/exe");
        command.arg(HELPER).arg(size.to_string()).stdin(file).stdout(Stdio::piped()).stderr(Stdio::null());
        let owner = Reap::new(crate::process::start(&mut command)?);
        let process = Arc::downgrade(&owner.process);
        self.seats.typed.keymaps.number += 1;
        let number = self.seats.typed.keymaps.number;
        thread::Builder::new().name("keymap".into()).spawn(move || {
            let layout = read(owner);
            // Nobody listens any more when the desktop ends.
            let _ = tell.send((number, layout.map_err(|error| tracing::warn!(%error, "a program has no layout")).ok()));
        })?;
        let late = self.after(TIME, move |state| state.keymap_is_late(number));
        Ok(Compiles { number, pending: None, late, process })
    }

    fn hears_of_keymaps(&mut self) -> io::Result<(Sender<Compiled>, Ping)> {
        if let Some(tell) = &self.seats.typed.keymaps.tell {
            return Ok(tell.clone());
        }
        let (tell, told) = channel();
        let source = self.handle.insert_source(told, |event, (), state| {
            if let Event::Msg((number, layout)) = event {
                state.keymap_is_compiled(number, layout);
            }
        });
        source.map_err(|error| io::Error::other(error.error))?;
        let (ping, pinged) = make_ping()?;
        let source = self.handle.insert_source(pinged, |(), (), state| state.next_requests());
        source.map_err(|error| io::Error::other(error.error))?;
        Ok(self.seats.typed.keymaps.tell.insert((tell, ping)).clone())
    }

    fn keymap_is_compiled(&mut self, number: u64, layout: Option<KeymapFile>) {
        let now = &mut self.seats.typed.keymaps.now;
        let Some(at) = now.iter().position(|one| one.number == number) else { return };
        let compiled = now.swap_remove(at);
        self.cancel(compiled.late);
        if let Some(pending) = compiled.pending {
            pending.compiled(self, layout);
        }
        self.next_keymaps();
    }

    fn keymap_is_late(&mut self, number: u64) {
        let late = self.seats.typed.keymaps.now.iter_mut().find(|one| one.number == number);
        let Some((pending, process)) = late.and_then(|one| Some((one.pending.take()?, one.process.upgrade()))) else {
            return;
        };
        if let Some(process) = process {
            process.stop();
        }
        tracing::warn!("a program is ended, since its layout takes too long to compile");
        pending.refuse(self, "the keymap takes too long to compile.");
    }

    pub(super) fn replay_in_turn(&mut self, requests: WaitingRequests) {
        match self.hears_of_keymaps() {
            Ok((_, ping)) => {
                self.seats.typed.keymaps.due.push_back(requests);
                ping.ping();
            }
            // It was there for the layout they waited for, or that was none.
            Err(_) => requests.replay(self, usize::MAX),
        }
    }

    fn next_requests(&mut self) {
        let Some(requests) = self.seats.typed.keymaps.due.pop_front() else { return };
        requests.replay(self, AT_A_TIME);
        if let Some((_, ping)) = &self.seats.typed.keymaps.tell
            && !self.seats.typed.keymaps.due.is_empty()
        {
            ping.ping();
        }
    }
}

/// What the process writes, once it has ended.
fn read(process: Reap) -> io::Result<KeymapFile> {
    let mut text = String::new();
    process.output()?.take(LONGEST).read_to_string(&mut text)?;
    if !process.wait()?.success() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    KeymapFile::from_text(text)
}

/// Compiles one layout, when this process was started for that: the file is its input, and it writes the layout as every app
/// can read it.
pub fn layout_process() -> io::Result<bool> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().as_deref() != Some(OsStr::new(HELPER)) {
        return Ok(false);
    }
    crate::process::end_with_parent()?;
    let size = arguments.next().and_then(|size| size.to_str()?.parse().ok()).ok_or(io::ErrorKind::InvalidInput)?;
    let layout = ClientKeymap::new(io::stdin().as_fd().try_clone_to_owned()?, size);
    let layout = layout.and_then(ClientKeymap::compile).ok_or(io::ErrorKind::InvalidData)?;
    io::stdout().write_all(layout_text::text(&layout).as_bytes())?;
    Ok(true)
}
