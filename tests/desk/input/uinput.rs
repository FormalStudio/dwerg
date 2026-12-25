//! Devices that the kernel takes for real ones: `/dev/uinput`.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::fd::AsRawFd as _,
    time::Duration,
};

use rustix::time::{ClockId, clock_gettime};

const SYN: u16 = 0;
pub const KEY: u16 = 1;
pub const REL: u16 = 2;
pub const ABS: u16 = 3;
/// The kind of a switch, of which the lid is the first.
pub const SW: u16 = 5;

const SLOT: u16 = 0x2f;
const X: u16 = 0x35;
const Y: u16 = 0x36;
const ID: u16 = 0x39;
/// The tip of a pen as well.
pub const TOUCH: u16 = 0x14a;
pub const PRESSURE: u16 = 0x18;
/// `BTN_TOOL_PEN` and `BTN_STYLUS`.
pub const PEN: u16 = 0x140;
pub const STYLUS: u16 = 0x14b;
/// `BTN_TOOL_FINGER` and those for two to five.
const TOOLS: [u16; 5] = [0x145, 0x14d, 0x14e, 0x14f, 0x148];
/// Units for a millimetre.
pub const FINE: i32 = 40;

const SET_EV: libc::c_ulong = 0x4004_5564;
const SET_KEY: libc::c_ulong = 0x4004_5565;
const SET_REL: libc::c_ulong = 0x4004_5566;
const SET_ABS: libc::c_ulong = 0x4004_5567;
const SET_SW: libc::c_ulong = 0x4004_556d;
const SET_PROP: libc::c_ulong = 0x4004_556e;
const SETUP: libc::c_ulong = 0x405c_5503;
const ABS_SETUP: libc::c_ulong = 0x401c_5504;
const CREATE: libc::c_ulong = 0x5501;

/// One of them. It is pulled out when this is dropped.
pub struct Device {
    file: File,
    /// The time of the next event, by the clock that libinput reads.
    now: Duration,
    contacts: i32,
}

impl Device {
    fn new(name: &str, product: u16, set: &[(libc::c_ulong, &[u16])], axes: &[(u16, i32)]) -> Self {
        let file = OpenOptions::new().write(true).open("/dev/uinput").expect("uinput");
        // SAFETY: each request gets what `linux/uinput.h` says, which it reads before it returns.
        let ask = |request, value: libc::c_int| unsafe {
            assert_eq!(libc::ioctl(file.as_raw_fd(), request, value), 0, "{}", std::io::Error::last_os_error());
        };
        set.iter().for_each(|(request, codes)| codes.iter().for_each(|code| ask(*request, (*code).into())));
        for (code, most) in axes {
            let resolution = if [SLOT, ID, PRESSURE].contains(code) { 0 } else { FINE };
            let info = libc::input_absinfo { value: 0, minimum: 0, maximum: *most, fuzz: 0, flat: 0, resolution };
            let setup = libc::uinput_abs_setup { code: *code, absinfo: info };
            // SAFETY: as above.
            assert_eq!(unsafe { libc::ioctl(file.as_raw_fd(), ABS_SETUP, &setup) }, 0);
        }
        let mut setup = libc::uinput_setup {
            id: libc::input_id { bustype: 3, vendor: 0x1234, product, version: 1 },
            name: [0; libc::UINPUT_MAX_NAME_SIZE],
            ff_effects_max: 0,
        };
        setup.name.iter_mut().zip(name.bytes()).for_each(|(to, from)| *to = from as libc::c_char);
        // SAFETY: as above.
        assert_eq!(unsafe { libc::ioctl(file.as_raw_fd(), SETUP, &setup) }, 0);
        ask(CREATE, 0);
        Self { file, now: Duration::ZERO, contacts: 0 }
    }

    /// A touchpad of 100 by 60 mm that is one button, as in a laptop.
    pub fn touchpad(name: &str) -> Self {
        let keys = [&TOOLS[..], &[TOUCH, 0x110]].concat();
        let size = [(0, 100 * FINE), (1, 60 * FINE), (SLOT, 4), (X, 100 * FINE), (Y, 60 * FINE), (ID, 65535)];
        let codes = size.map(|(code, _)| code);
        // `INPUT_PROP_POINTER` and `INPUT_PROP_BUTTONPAD`.
        let set: [(_, &[u16]); 4] = [(SET_EV, &[KEY, ABS]), (SET_KEY, &keys), (SET_ABS, &codes), (SET_PROP, &[0, 2])];
        Self::new(name, 1, &set, &size)
    }

    /// A screen of 100 by 60 mm that feels fingers.
    pub fn screen(name: &str) -> Self {
        let size = [(0, 100 * FINE), (1, 60 * FINE), (SLOT, 4), (X, 100 * FINE), (Y, 60 * FINE), (ID, 65535)];
        let codes = size.map(|(code, _)| code);
        // `INPUT_PROP_DIRECT`.
        let set: [(_, &[u16]); 4] = [(SET_EV, &[KEY, ABS]), (SET_KEY, &[TOUCH]), (SET_ABS, &codes), (SET_PROP, &[1])];
        Self::new(name, 4, &set, &size)
    }

    /// A drawing tablet of 100 by 60 mm.
    pub fn tablet(name: &str) -> Self {
        Self::pen(name, &[])
    }

    /// The same as a display that one draws on.
    pub fn pen_display(name: &str) -> Self {
        // `INPUT_PROP_DIRECT`.
        Self::pen(name, &[1])
    }

    fn pen(name: &str, is: &[u16]) -> Self {
        let size = [(0, 100 * FINE), (1, 60 * FINE), (PRESSURE, 1000)];
        let codes = size.map(|(code, _)| code);
        let set: [(_, &[u16]); 4] =
            [(SET_EV, &[KEY, ABS]), (SET_KEY, &[PEN, TOUCH, STYLUS]), (SET_ABS, &codes), (SET_PROP, is)];
        Self::new(name, 5, &set, &size)
    }

    /// A mouse with a wheel that tells of eighths of a click.
    pub fn mouse(name: &str) -> Self {
        let set: [(_, &[u16]); 3] =
            [(SET_EV, &[KEY, REL]), (SET_KEY, &[0x110, 0x111, 0x112]), (SET_REL, &[0, 1, 8, 11])];
        Self::new(name, 2, &set, &[])
    }

    /// The lid of a laptop, which is open.
    pub fn lid(name: &str) -> Self {
        Self::new(name, 5, &[(SET_EV, &[SW]), (SET_SW, &[0])], &[])
    }

    /// A gamepad with its buttons and one stick.
    pub fn gamepad(name: &str) -> Self {
        let keys: Vec<u16> = (0x130..=0x13e).collect();
        let set: [(_, &[u16]); 3] = [(SET_EV, &[KEY, ABS]), (SET_KEY, &keys), (SET_ABS, &[0, 1])];
        Self::new(name, 6, &set, &[(0, 255), (1, 255)])
    }

    pub fn keyboard(name: &str) -> Self {
        let keys: Vec<u16> = (1..=127).collect();
        Self::new(name, 3, &[(SET_EV, &[KEY]), (SET_KEY, &keys)], &[])
    }

    /// The hands begin now.
    pub fn begin(&mut self) {
        self.now = monotonic();
    }

    /// What happens at one moment, and how long it is to the next one. It is told of when it is due, since libinput has
    /// timers, and with its exact time however late a slow machine gets to it.
    pub fn say(&mut self, events: &[(u16, u16, i32)], next: Duration) {
        std::thread::sleep(self.now.saturating_sub(monotonic()));
        let time = libc::timeval { tv_sec: self.now.as_secs() as i64, tv_usec: self.now.subsec_micros().into() };
        for (type_, code, value) in events.iter().chain([&(SYN, 0, 0)]) {
            let event = libc::input_event { time, type_: *type_, code: *code, value: *value };
            // SAFETY: the struct has no gaps on a machine with 64 bits.
            let bytes = unsafe { std::slice::from_raw_parts((&raw const event).cast(), size_of_val(&event)) };
            self.file.write_all(bytes).unwrap();
        }
        self.now += next;
    }

    /// Puts fingers down beside each other and moves them, both in millimetres. They stay there.
    pub fn fingers(&mut self, count: usize, from: (f64, f64), by: (f64, f64), steps: u32) {
        let place = |i: usize, part: f64| {
            let unit = |at: f64| (at * f64::from(FINE)).round() as i32;
            [(X, unit(from.0 + 18. * i as f64 + by.0 * part)), (Y, unit(from.1 + by.1 * part))]
        };
        let mut down = vec![(KEY, TOUCH, 1), (KEY, TOOLS[count - 1], 1)];
        for i in 0..count {
            self.contacts += 1;
            down.extend([(ABS, SLOT, i as i32), (ABS, ID, self.contacts)]);
            down.extend(place(i, 0.).map(|(code, at)| (ABS, code, at)));
        }
        down.extend([(ABS, 0, place(0, 0.)[0].1), (ABS, 1, place(0, 0.)[1].1)]);
        self.say(&down, STEP);
        for step in 1..=steps {
            let part = f64::from(step) / f64::from(steps);
            let mut all = Vec::new();
            for i in 0..count {
                all.push((ABS, SLOT, i as i32));
                all.extend(place(i, part).map(|(code, at)| (ABS, code, at)));
            }
            all.extend([(ABS, 0, place(0, part)[0].1), (ABS, 1, place(0, part)[1].1)]);
            self.say(&all, STEP);
        }
    }

    pub fn lift(&mut self, count: usize) {
        let mut up = vec![(KEY, TOUCH, 0), (KEY, TOOLS[count - 1], 0)];
        up.extend((0..count).flat_map(|i| [(ABS, SLOT, i as i32), (ABS, ID, -1)]));
        self.say(&up, STEP);
    }
}

fn monotonic() -> Duration {
    let now = clock_gettime(ClockId::Monotonic);
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

/// Between two reports of a touchpad.
pub const STEP: Duration = Duration::from_millis(8);
