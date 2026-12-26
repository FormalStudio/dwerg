//! Virtual keyboard, pointer and touchpad through uinput, so both desktops get input the way they
//! get it from hardware: through the kernel and libinput.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::{clock, ours};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;

const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
const UI_SET_PROPBIT: libc::c_ulong = 0x4004_556e;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_GET_SYSNAME_64: libc::c_ulong = 0x8040_552c;

const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_TOOL_FINGER: u16 = 0x145;
const BTN_TOOL_QUINTTAP: u16 = 0x148;
const BTN_TOUCH: u16 = 0x14a;
const BTN_TOOL_DOUBLETAP: u16 = 0x14d;
const BTN_TOOL_TRIPLETAP: u16 = 0x14e;
const BTN_TOOL_QUADTAP: u16 = 0x14f;

const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

/// How long a chord stays down. All its events at once is something no hand does, and a menu that
/// opens on the press can then lose the release.
const HOLD: Duration = Duration::from_millis(40);

/// Range of the absolute pointer on both axes.
const POINTER_MAX: i32 = 65535;
/// The touchpad is 156 mm by 100 mm, about the target machine's, at 40 units per mm.
const PAD: (i32, i32, i32) = (6240, 4000, 40);

#[repr(C)]
struct Setup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct AbsSetup {
    code: u16,
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

struct Device {
    file: File,
    /// `/dev/input/eventN`, to see whether a compositor has opened it.
    pub node: String,
}

fn ioctl<T>(file: &File, request: libc::c_ulong, arg: T) -> io::Result<i32> {
    // SAFETY: every request here is paired with the argument type its uinput definition names.
    let r = unsafe { libc::ioctl(file.as_raw_fd(), request as _, arg) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

impl Device {
    fn new(name: &str, keys: &[u16], rel: &[u16], abs: &[(u16, i32, i32)], props: &[i32]) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open("/dev/uinput")?;
        ioctl(&file, UI_SET_EVBIT, EV_KEY as i32)?;
        for k in keys {
            ioctl(&file, UI_SET_KEYBIT, *k as i32)?;
        }
        if !rel.is_empty() {
            ioctl(&file, UI_SET_EVBIT, EV_REL as i32)?;
            for r in rel {
                ioctl(&file, UI_SET_RELBIT, *r as i32)?;
            }
        }
        if !abs.is_empty() {
            ioctl(&file, UI_SET_EVBIT, EV_ABS as i32)?;
        }
        for p in props {
            ioctl(&file, UI_SET_PROPBIT, *p)?;
        }
        for &(code, maximum, resolution) in abs {
            ioctl(&file, UI_SET_ABSBIT, code as i32)?;
            let s = AbsSetup { code, value: 0, minimum: 0, maximum, fuzz: 0, flat: 0, resolution };
            ioctl(&file, UI_ABS_SETUP, &s as *const AbsSetup)?;
        }
        let mut setup =
            Setup { bustype: 3, vendor: 0x1d6b, product: 0x0104, version: 1, name: [0; 80], ff_effects_max: 0 };
        setup.name[..name.len()].copy_from_slice(name.as_bytes());
        ioctl(&file, UI_DEV_SETUP, &setup as *const Setup)?;
        ioctl(&file, UI_DEV_CREATE, 0)?;

        let mut sys = [0u8; 64];
        ioctl(&file, UI_GET_SYSNAME_64, sys.as_mut_ptr())?;
        let sys = String::from_utf8_lossy(&sys).trim_end_matches('\0').to_string();
        let node = std::fs::read_dir(format!("/sys/devices/virtual/input/{sys}"))?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .find(|n| n.starts_with("event"))
            .ok_or_else(|| io::Error::other("the new input device has no event node"))?;
        Ok(Self { file, node: format!("/dev/input/{node}") })
    }

    /// Writes one report: the events and the SYN that ends it. Never to a session that is not ours.
    fn send(&mut self, events: &[(u16, u16, i32)]) -> io::Result<()> {
        ours()?;
        let mut buf = Vec::with_capacity((events.len() + 1) * 24);
        for (kind, code, value) in events.iter().chain(&[(EV_SYN, 0, 0)]) {
            buf.extend_from_slice(&[0; 16]);
            buf.extend_from_slice(&kind.to_ne_bytes());
            buf.extend_from_slice(&code.to_ne_bytes());
            buf.extend_from_slice(&value.to_ne_bytes());
        }
        self.file.write_all(&buf)
    }
}

pub struct Input {
    keyboard: Device,
    pointer: Device,
    touchpad: Device,
    tracking: i32,
}

impl Input {
    pub fn new() -> io::Result<Self> {
        let keys: Vec<u16> = (1..=248).collect();
        let pad_keys = [
            BTN_LEFT,
            BTN_TOUCH,
            BTN_TOOL_FINGER,
            BTN_TOOL_DOUBLETAP,
            BTN_TOOL_TRIPLETAP,
            BTN_TOOL_QUADTAP,
            BTN_TOOL_QUINTTAP,
        ];
        let (w, h, res) = PAD;
        let pad_axes = [
            (ABS_X, w, res),
            (ABS_Y, h, res),
            (ABS_MT_SLOT, 4, 0),
            (ABS_MT_TRACKING_ID, 65535, 0),
            (ABS_MT_POSITION_X, w, res),
            (ABS_MT_POSITION_Y, h, res),
        ];
        Ok(Self {
            // The g815 runs padbridge, which reads every keyboard past the desktop and hands them to an iPad.
            // It leaves alone what has its name in it.
            keyboard: Device::new("dwerg-lab keyboard (padbridge: skip)", &keys, &[], &[], &[])?,
            pointer: Device::new(
                "lab pointer",
                &[BTN_LEFT, BTN_RIGHT],
                &[8],
                &[(ABS_X, POINTER_MAX, 0), (ABS_Y, POINTER_MAX, 0)],
                &[],
            )?,
            // Properties: a pointer (0) and a clickpad (2).
            touchpad: Device::new("lab touchpad", &pad_keys, &[], &pad_axes, &[0, 2])?,
            tracking: 0,
        })
    }

    /// Fails if another program keeps the keyboard's events to itself, so they would not reach the desktop.
    fn ungrabbed(&self) -> io::Result<()> {
        const EVIOCGRAB: libc::c_ulong = 0x4004_4590;
        let node = File::open(&self.keyboard.node)?;
        ioctl(&node, EVIOCGRAB, 1).map_err(|_| io::Error::other("another program has grabbed the lab's keyboard"))?;
        ioctl(&node, EVIOCGRAB, 0).map(drop)
    }

    pub fn nodes(&self) -> [&str; 3] {
        [&self.keyboard.node, &self.pointer.node, &self.touchpad.node]
    }

    /// Presses a chord such as `Super+a` and lets go. Returns the time just before the event that
    /// completes it: the last press, or the release when the chord is one modifier, because that is
    /// when a desktop knows a tapped Super from a held one.
    pub fn chord(&mut self, chord: &str) -> io::Result<u64> {
        let codes = parse_chord(chord)?;
        // padbridge's own chord, which would send the owner's keyboards to his iPad.
        if [29, 56, 23].iter().all(|k| codes.contains(k)) {
            return Err(io::Error::other("Ctrl+Alt+I is not the lab's to press"));
        }
        self.ungrabbed()?;
        let mut stamp = 0;
        for code in &codes {
            stamp = clock();
            self.keyboard.send(&[(EV_KEY, *code, 1)])?;
        }
        std::thread::sleep(HOLD);
        if codes.len() == 1 && is_modifier(codes[0]) {
            stamp = clock();
        }
        for code in codes.iter().rev() {
            self.keyboard.send(&[(EV_KEY, *code, 0)])?;
        }
        Ok(stamp)
    }

    /// Holds or releases one key.
    pub fn hold(&mut self, key: &str, down: bool) -> io::Result<u64> {
        let code = parse_chord(key)?[0];
        let stamp = clock();
        self.keyboard.send(&[(EV_KEY, code, down as i32)])?;
        Ok(stamp)
    }

    pub fn character(&mut self, c: char) -> io::Result<u64> {
        let (code, shift) = character(c).ok_or_else(|| io::Error::other(format!("no key types {c:?}")))?;
        if shift {
            self.keyboard.send(&[(EV_KEY, 42, 1)])?;
        }
        let stamp = clock();
        self.keyboard.send(&[(EV_KEY, code, 1)])?;
        self.keyboard.send(&[(EV_KEY, code, 0)])?;
        if shift {
            self.keyboard.send(&[(EV_KEY, 42, 0)])?;
        }
        Ok(stamp)
    }

    /// Moves the pointer to a place given as fractions of the whole desktop.
    pub fn point(&mut self, x: f64, y: f64) -> io::Result<u64> {
        let to = |v: f64| (v.clamp(0.0, 1.0) * POINTER_MAX as f64) as i32;
        let stamp = clock();
        self.pointer.send(&[(EV_ABS, ABS_X, to(x)), (EV_ABS, ABS_Y, to(y))])?;
        Ok(stamp)
    }

    pub fn click(&mut self) -> io::Result<u64> {
        let stamp = clock();
        self.pointer.send(&[(EV_KEY, BTN_LEFT, 1)])?;
        self.pointer.send(&[(EV_KEY, BTN_LEFT, 0)])?;
        Ok(stamp)
    }

    /// A swipe of `fingers` over (dx, dy) millimetres in `ms`, at the 120 reports a second a real
    /// touchpad sends. Returns the time of the first movement.
    pub fn swipe(&mut self, fingers: usize, dx: f64, dy: f64, ms: u64) -> io::Result<u64> {
        let (w, h, res) = PAD;
        let step = Duration::from_micros(8333);
        let steps = (ms * 1000 / 8333).max(2);
        let origin = |i: usize| {
            (
                w as f64 / 2.0 - dx * res as f64 / 2.0 + (i as f64 - (fingers - 1) as f64 / 2.0) * 18.0 * res as f64,
                h as f64 / 2.0 - dy * res as f64 / 2.0,
            )
        };
        let tool = [BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP, BTN_TOOL_TRIPLETAP, BTN_TOOL_QUADTAP][fingers.clamp(1, 4) - 1];

        let mut frame = Vec::new();
        for i in 0..fingers {
            let (x, y) = origin(i);
            self.tracking = (self.tracking + 1) % 65535;
            frame.extend([
                (EV_ABS, ABS_MT_SLOT, i as i32),
                (EV_ABS, ABS_MT_TRACKING_ID, self.tracking),
                (EV_ABS, ABS_MT_POSITION_X, x as i32),
                (EV_ABS, ABS_MT_POSITION_Y, y as i32),
            ]);
        }
        frame.extend([(EV_KEY, BTN_TOUCH, 1), (EV_KEY, tool, 1)]);
        self.touchpad.send(&frame)?;

        let start = Instant::now();
        let mut stamp = 0;
        for n in 1..=steps {
            std::thread::sleep((step * n as u32).saturating_sub(start.elapsed()));
            let t = n as f64 / steps as f64;
            let mut frame = Vec::new();
            for i in 0..fingers {
                let (x, y) = origin(i);
                frame.extend([
                    (EV_ABS, ABS_MT_SLOT, i as i32),
                    (EV_ABS, ABS_MT_POSITION_X, (x + dx * res as f64 * t) as i32),
                    (EV_ABS, ABS_MT_POSITION_Y, (y + dy * res as f64 * t) as i32),
                ]);
            }
            if n == 1 {
                stamp = clock();
            }
            self.touchpad.send(&frame)?;
        }

        let mut frame = Vec::new();
        for i in 0..fingers {
            frame.extend([(EV_ABS, ABS_MT_SLOT, i as i32), (EV_ABS, ABS_MT_TRACKING_ID, -1)]);
        }
        frame.extend([(EV_KEY, BTN_TOUCH, 0), (EV_KEY, tool, 0)]);
        self.touchpad.send(&frame)?;
        Ok(stamp)
    }
}

fn is_modifier(code: u16) -> bool {
    matches!(code, 29 | 42 | 54 | 56 | 97 | 100 | 125 | 126)
}

fn parse_chord(chord: &str) -> io::Result<Vec<u16>> {
    chord
        .split('+')
        .map(|k| {
            Ok(match k {
                "Super" => 125,
                "Ctrl" => 29,
                "Shift" => 42,
                "Alt" => 56,
                "Tab" => 15,
                "Escape" => 1,
                "Return" => 28,
                "Backspace" => 14,
                "Space" => 57,
                "Left" => 105,
                "Right" => 106,
                "Up" => 103,
                "Down" => 108,
                "Home" => 102,
                "End" => 107,
                "PageUp" => 104,
                "PageDown" => 109,
                "Delete" => 111,
                "Print" => 99,
                "Power" => 116,
                f if f.len() > 1 && f.starts_with('F') => match f[1..].parse::<u16>() {
                    Ok(n @ 1..=10) => 58 + n,
                    Ok(n @ 11..=12) => 76 + n,
                    _ => return Err(io::Error::other(format!("unknown key {f}"))),
                },
                k => match k.chars().next().filter(|_| k.chars().count() == 1).and_then(character) {
                    Some((code, _)) => code,
                    None => return Err(io::Error::other(format!("unknown key {k}"))),
                },
            })
        })
        .collect()
}

/// The key and shift state that type a character on a US layout.
fn character(c: char) -> Option<(u16, bool)> {
    const ROWS: [(&str, &str, u16); 4] = [
        ("1234567890-=", "!@#$%^&*()_+", 2),
        ("qwertyuiop[]", "QWERTYUIOP{}", 16),
        ("asdfghjkl;'`", "ASDFGHJKL:\"~", 30),
        ("\\zxcvbnm,./", "|ZXCVBNM<>?", 43),
    ];
    if c == ' ' {
        return Some((57, false));
    }
    ROWS.iter().find_map(|(plain, shifted, first)| {
        let at = |row: &str| row.chars().position(|k| k == c).map(|i| first + i as u16);
        at(plain).map(|k| (k, false)).or_else(|| at(shifted).map(|k| (k, true)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_the_kernel_codes() {
        assert_eq!(character('a'), Some((30, false)));
        assert_eq!(character('L'), Some((38, true)));
        assert_eq!(character('m'), Some((50, false)));
        assert_eq!(parse_chord("Super+PageDown").unwrap(), [125, 109]);
        assert_eq!(parse_chord("F12").unwrap(), [88]);
        assert!(parse_chord("Hyper").is_err());
    }
}
