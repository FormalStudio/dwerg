//! Gamepads: whether somebody plays with one, and nothing else. libinput does not bring them. They are only listened to while
//! a game holds the displays and may not do so for ever, and what is heard is that something moved, never what.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Read,
    mem::size_of,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const SYN: u16 = 0;
const KEY: u16 = 1;
const ABS: u16 = 3;
const MSC: u16 = 4;
/// `SYN_DROPPED`: there was more than the kernel keeps.
const DROPPED: u16 = 3;
const AXES: u8 = 0x40;
/// `BTN_JOYSTICK` up to `BTN_DIGI`, of which a mouse, a tablet and a motion sensor have none.
const BUTTONS: std::ops::Range<usize> = 0x120..0x140;

/// The part of its way that an axis has to go to have moved. A stick that nobody touches is never quite still.
const MOVED: i32 = 8;

/// `_IOC(direction, 'E', number, size)`.
const fn request(direction: libc::c_ulong, number: libc::c_ulong, size: usize) -> libc::c_ulong {
    direction << 30 | (size as libc::c_ulong) << 16 | (b'E' as libc::c_ulong) << 8 | number
}

/// `struct input_mask`.
#[repr(C)]
struct Mask {
    kind: u32,
    size: u32,
    codes: u64,
}

struct Pad {
    file: File,
    /// Where each axis was when it moved last, with its number.
    axes: Vec<(u8, i32)>,
}

impl Pad {
    /// One that was plugged in, if the file is of a gamepad and the session may read it.
    fn open(path: &Path) -> Option<Self> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
        let mut keys = [0u8; 96];
        // SAFETY: `EVIOCGBIT` writes at most the size that is in the request.
        let read =
            unsafe { libc::ioctl(file.as_raw_fd(), request(2, 0x20 + KEY as libc::c_ulong, keys.len()), &mut keys) };
        if read < 0 || !BUTTONS.into_iter().any(|button| keys[button / 8] >> (button % 8) & 1 == 1) {
            return None;
        }
        // Its sticks say something a thousand times a second, and are looked at instead.
        for kind in [ABS, MSC] {
            let none = [0u8; 8];
            let mask = Mask { kind: kind.into(), size: none.len() as u32, codes: none.as_ptr() as u64 };
            // SAFETY: `EVIOCSMASK` reads the struct and the bytes that it names, and both live until it returns.
            unsafe { libc::ioctl(file.as_raw_fd(), request(1, 0x93, size_of::<Mask>()), &mask) };
        }
        let mut pad = Self { file, axes: Vec::new() };
        pad.axes = (0..AXES).filter_map(|axis| Some((axis, pad.axis(axis)?.value))).collect();
        Some(pad)
    }

    /// None for one that it does not have.
    fn axis(&self, axis: u8) -> Option<libc::input_absinfo> {
        let mut info = libc::input_absinfo { value: 0, minimum: 0, maximum: 0, fuzz: 0, flat: 0, resolution: 0 };
        let ask = request(2, 0x40 + libc::c_ulong::from(axis), size_of::<libc::input_absinfo>());
        // SAFETY: `EVIOCGABS` writes this struct.
        let read = unsafe { libc::ioctl(self.file.as_raw_fd(), ask, &mut info) };
        (read >= 0 && info.maximum > info.minimum).then_some(info)
    }

    /// Whether anything on it moved since the last time. None when it is gone.
    fn moved(&mut self) -> Option<bool> {
        let mut moved = false;
        let mut events = [0u8; 64 * size_of::<libc::input_event>()];
        loop {
            match self.file.read(&mut events) {
                Ok(0) => return None,
                Ok(length) => {
                    // The kind and the code are after the time, which has another size on another machine.
                    let at = std::mem::offset_of!(libc::input_event, type_);
                    moved |= events[..length].as_chunks::<{ size_of::<libc::input_event>() }>().0.iter().any(|event| {
                        let number = |at: usize| u16::from_ne_bytes([event[at], event[at + 1]]);
                        number(at) == KEY || (number(at), number(at + 2)) == (SYN, DROPPED)
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        for i in 0..self.axes.len() {
            let (axis, before) = self.axes[i];
            let Some(info) = self.axis(axis) else { continue };
            if info.value.abs_diff(before) > (info.maximum.abs_diff(info.minimum)) / MOVED as u32 {
                self.axes[i].1 = info.value;
                moved = true;
            }
        }
        Some(moved)
    }
}

/// Those there are, by their files. One that is no gamepad is remembered too, so that it is not opened each time.
#[derive(Default)]
pub(super) struct Pads(BTreeMap<PathBuf, Option<Pad>>);

impl Pads {
    /// Whether anything on any of them moved since the last time. Files are opened here, so it is for the worker.
    pub fn moved(&mut self) -> bool {
        let entries = fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|entry| entry.path());
        let there: Vec<_> =
            entries.filter(|path| path.file_name().is_some_and(|name| name.as_bytes().starts_with(b"event"))).collect();
        self.0.retain(|path, _| there.contains(path));
        let mut moved = false;
        for path in there {
            let pad = self.0.entry(path).or_insert_with_key(|path| Pad::open(path));
            match pad.as_mut().map(Pad::moved) {
                Some(Some(its)) => moved |= its,
                Some(None) => *pad = None,
                None => {}
            }
        }
        moved
    }
}
