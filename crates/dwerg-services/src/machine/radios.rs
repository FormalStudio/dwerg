//! Airplane mode: the switch that the kernel has for each radio of the machine.

use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use async_io::Async;

/// Where the kernel tells of the switches. Whoever is at the machine may write there, which logind sees to.
pub const SWITCHES: &str = "/dev/rfkill";

/// `struct rfkill_event` of `linux/rfkill.h`, as long as it has been since the first kernel with it. A longer one is cut by
/// the kernel to what is asked for.
const EVENT: usize = 8;

/// What an event says, and what a write asks for.
const ADD: u8 = 0;
const REMOVE: u8 = 1;
const CHANGE: u8 = 2;
const CHANGE_ALL: u8 = 3;

/// A kind of radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// All of them.
    All = 0,
    /// Bluetooth.
    Bluetooth = 2,
}

/// One switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Radio {
    number: u32,
    kind: u8,
    /// By a program.
    is_off: bool,
    /// By a switch or a key of the machine itself, which no program can undo.
    is_held_off: bool,
}

/// What is known of the radios.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Radios(Vec<Radio>);

impl Radios {
    /// Whether the machine has any.
    pub fn any(&self) -> bool {
        !self.0.is_empty()
    }

    /// Whether none of them sends.
    pub fn are_off(&self) -> bool {
        self.any() && self.0.iter().all(|radio| radio.is_off || radio.is_held_off)
    }

    /// Whether the machine's own switch is why, so that nothing here can turn them on.
    pub fn are_held_off(&self) -> bool {
        self.any() && self.0.iter().all(|radio| radio.is_held_off)
    }

    /// Takes them for off or on before the kernel says so.
    pub(super) fn expect(&mut self, off: bool) {
        self.0.iter_mut().for_each(|radio| radio.is_off = off);
    }

    /// Takes in an event. One that is not known changes nothing.
    fn hear(&mut self, event: [u8; EVENT]) {
        let [a, b, c, d, kind, what, soft, hard] = event;
        let number = u32::from_ne_bytes([a, b, c, d]);
        match what {
            ADD | CHANGE => {
                let radio = Radio { number, kind, is_off: soft != 0, is_held_off: hard != 0 };
                match self.0.iter_mut().find(|known| known.number == number) {
                    Some(known) => *known = radio,
                    None => self.0.push(radio),
                }
            }
            REMOVE => self.0.retain(|known| known.number != number),
            _ => {}
        }
    }
}

/// Tells of the radios now and each time that something about them changes. Ends with an error when the kernel has no
/// switches or does not let this user see them.
pub async fn follow(switches: &Path, mut hear: impl FnMut(Radios)) -> io::Result<()> {
    let file = OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32).open(switches)?;
    follow_file(file, &mut hear).await
}

async fn follow_file(file: File, hear: &mut impl FnMut(Radios)) -> io::Result<()> {
    let file = Async::new(file)?;
    let mut radios = Radios::default();
    let mut told = None;
    loop {
        let mut event = [0; EVENT];
        match file.get_ref().read(&mut event) {
            Ok(EVENT) => radios.hear(event),
            Ok(_) => return Err(io::ErrorKind::UnexpectedEof.into()),
            // It has said what it knows.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if told.as_ref() != Some(&radios) {
                    told = Some(radios.clone());
                    hear(radios.clone());
                }
                file.readable().await?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Turns all radios of a kind off or on.
pub fn set_off(switches: &Path, kind: Kind, off: bool) -> io::Result<()> {
    let event = [0, 0, 0, 0, kind as u8, CHANGE_ALL, off.into(), 0];
    let written = OpenOptions::new().write(true).open(switches)?.write(&event)?;
    // The kernel takes a whole event or none.
    if written == EVENT { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
}
