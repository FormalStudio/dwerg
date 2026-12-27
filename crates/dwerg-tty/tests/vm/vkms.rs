//! Displays that are not there, made through configfs.

use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::fs::symlink,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    time::{Duration, Instant},
};

use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use smithay::{
    backend::allocator::Fourcc,
    reexports::drm::{self, Device as _, buffer::Buffer as _, control::Device as _},
};

/// What a plane is for, by its number in the kernel.
#[derive(Clone, Copy)]
pub enum Plane {
    Overlay = 0,
    Primary = 1,
    Cursor = 2,
}

/// A graphics card with a pipe for each display.
pub struct Card {
    dir: PathBuf,
    /// Its number in `/dev/dri`.
    pub number: u32,
}

impl Card {
    /// A card with connected displays, each with a primary plane and these besides.
    pub fn new(displays: usize, planes: &[Plane]) -> Self {
        Self::called("dwerg", displays, planes)
    }

    /// The same with a name of its own, for a machine with several.
    pub fn called(name: &str, displays: usize, planes: &[Plane]) -> Self {
        let root = Path::new("/sys/kernel/config/vkms");
        assert!(root.exists(), "vkms is not loaded, see dev/vm/run");
        let dir = root.join(name);
        if dir.exists() {
            remove(&dir);
        }
        let make = |path: String| {
            fs::create_dir(dir.join(&path)).unwrap();
            dir.join(path)
        };
        let before = cards();
        fs::create_dir(&dir).unwrap();
        for n in 0..displays {
            let pipe = make(format!("crtcs/{n}"));
            for (index, kind) in std::iter::once(&Plane::Primary).chain(planes).enumerate() {
                let plane = make(format!("planes/{n}-{index}"));
                fs::write(plane.join("type"), (*kind as u32).to_string()).unwrap();
                symlink(&pipe, plane.join("possible_crtcs/pipe")).unwrap();
            }
            let encoder = make(format!("encoders/{n}"));
            symlink(&pipe, encoder.join("possible_crtcs/pipe")).unwrap();
            symlink(&encoder, make(format!("connectors/{n}")).join("possible_encoders/encoder")).unwrap();
        }
        fs::write(dir.join("enabled"), "1").unwrap();
        let number = new_card(&before);
        Self { dir, number }
    }

    /// One with a display whose planes turn a picture only like this, as `DRM_MODE_ROTATE_*` and `DRM_MODE_REFLECT_*` have
    /// it. With none they have no such property.
    pub fn that_turns(turns: u32, planes: &[Plane]) -> Self {
        let parameter = Path::new("/sys/module/vkms/parameters/turns");
        let all = fs::read_to_string(parameter).unwrap();
        fs::write(parameter, turns.to_string()).unwrap();
        let card = Self::new(1, planes);
        fs::write(parameter, all.trim()).unwrap();
        card
    }

    pub fn path(&self) -> String {
        format!("/dev/dri/card{}", self.number)
    }

    /// For pictures in its memory.
    pub fn open(&self) -> Device {
        Device(File::options().read(true).write(true).open(self.path()).unwrap())
    }

    /// The names of its connectors, in their order.
    pub fn connectors(&self) -> Vec<String> {
        let prefix = format!("card{}-", self.number);
        let mut names: Vec<_> = fs::read_dir("/sys/class/drm")
            .unwrap()
            .filter_map(|entry| Some(entry.unwrap().file_name().to_str()?.strip_prefix(&prefix)?.to_owned()))
            .collect();
        names.sort_by_key(|name| name.rsplit('-').next().and_then(|n| n.parse::<u32>().ok()));
        names
    }

    /// Plugs the cable of a display in, or pulls it.
    pub fn plug(&self, display: usize, connected: bool) {
        let status = if connected { "1" } else { "2" };
        fs::write(self.dir.join(format!("connectors/{display}/status")), status).unwrap();
    }

    /// Takes the whole card out of the machine.
    pub fn lose(&self) {
        fs::write(self.dir.join("enabled"), "0").unwrap();
    }

    /// Puts it into the machine again. It has another number if somebody still has a file of it.
    pub fn give_back(&mut self) {
        let before = cards();
        fs::write(self.dir.join("enabled"), "1").unwrap();
        self.number = new_card(&before);
    }

    /// Whether one of its pipes is on.
    pub fn is_lit(&self) -> bool {
        self.state().lines().any(|line| line.trim() == "active=1")
    }

    /// Whether nothing but the kernel's console is on its one pipe. The kernel puts that there when nobody has the card.
    pub fn is_let_go(&self) -> bool {
        !self.is_lit() || self.state().contains("allocated by = [fbcon]")
    }

    /// What the kernel has on its pipes and planes.
    pub fn state(&self) -> String {
        fs::read_to_string(format!("/sys/kernel/debug/dri/{}/state", self.number)).unwrap()
    }

    /// How many of its planes show something.
    pub fn planes(&self) -> usize {
        let state = self.state();
        state.lines().filter_map(|line| line.trim().strip_prefix("fb=")).filter(|fb| *fb != "0").count()
    }

    /// The kernel's checksum of all that its first display shows, once that stays the same.
    pub fn checksum(&self) -> String {
        let dir = PathBuf::from(format!("/sys/kernel/debug/dri/{}/crtc-0/crc", self.number));
        fs::write(dir.join("control"), "auto").unwrap();
        // One line for each refresh, for as long as it is open.
        let mut lines = BufReader::new(File::open(dir.join("data")).unwrap()).lines();
        let (mut last, mut same) = (String::new(), 0);
        for _ in 0..600 {
            let line = lines.next().unwrap().unwrap();
            let sum = line.split_whitespace().last().unwrap().to_owned();
            same = if sum == last { same + 1 } else { 0 };
            last = sum;
            if same == 10 {
                return last;
            }
        }
        panic!("the picture does not stay the same");
    }

    /// How many framebuffers there are.
    pub fn framebuffers(&self) -> usize {
        let list = fs::read_to_string(format!("/sys/kernel/debug/dri/{}/framebuffer", self.number)).unwrap();
        list.lines().filter(|line| line.starts_with("framebuffer[")).count()
    }
}

/// The card as an app has it that draws.
pub struct Device(File);

impl AsFd for Device {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl From<OwnedFd> for Device {
    fn from(fd: OwnedFd) -> Self {
        Self(fd.into())
    }
}

impl drm::Device for Device {}
impl drm::control::Device for Device {}

impl Device {
    /// Lights each display with this colour and a white cursor, as a session does that then lets go of the card and leaves its
    /// last picture there. It is seen for as long as this file is open.
    pub fn leave_lit(&self, color: u32) {
        self.acquire_master_lock().unwrap();
        let all = self.resource_handles().unwrap();
        for (crtc, connector) in all.crtcs().iter().zip(all.connectors()) {
            let mode = self.get_connector(*connector, true).unwrap().modes()[0];
            let (width, height) = mode.size();
            let mut picture = self.create_dumb_buffer((width.into(), height.into()), Fourcc::Xrgb8888, 32).unwrap();
            for pixel in self.map_dumb_buffer(&mut picture).unwrap().as_chunks_mut().0 {
                *pixel = color.to_le_bytes();
            }
            let shown = self.add_framebuffer(&picture, 24, 32).unwrap();
            self.set_crtc(*crtc, Some(shown), (0, 0), &[*connector], Some(mode)).unwrap();
            let mut cursor = self.create_dumb_buffer((64, 64), Fourcc::Argb8888, 32).unwrap();
            self.map_dumb_buffer(&mut cursor).unwrap().fill(0xff);
            #[expect(deprecated, reason = "the new way needs a plane, and this one finds it")]
            self.set_cursor(*crtc, Some(&cursor)).unwrap();
        }
        self.release_master_lock().unwrap();
    }

    /// The colour at the middle of the upper edge of what a pipe shows now, a few pixels down, and the one at its middle.
    pub fn shown(&self, pipe: usize) -> Option<[u32; 2]> {
        self.look(pipe, |(width, height), pixel| [pixel(width / 2, 5), pixel(width / 2, height / 2)])
    }

    /// The colours of one row of what a pipe shows now.
    pub fn row(&self, pipe: usize, y: u32) -> Option<Vec<u32>> {
        self.look(pipe, |(width, _), pixel| (0..width).map(|x| pixel(x, y)).collect())
    }

    /// Looks at what a pipe shows now, by its size and the colour of each pixel.
    fn look<T>(&self, pipe: usize, look: impl FnOnce((u32, u32), &dyn Fn(u32, u32) -> u32) -> T) -> Option<T> {
        self.set_client_capability(drm::ClientCapability::UniversalPlanes, true).unwrap();
        let crtc = self.resource_handles().unwrap().crtcs()[pipe];
        let planes = self.plane_handles().unwrap().into_iter().filter_map(|plane| self.get_plane(plane).ok());
        let picture = planes.filter(|plane| plane.crtc() == Some(crtc)).find_map(|plane| plane.framebuffer())?;
        // It can be gone by now.
        let picture = self.get_planar_framebuffer(picture).ok()?;
        let (handle, (width, height), row) = (picture.buffers()[0]?, picture.size(), picture.pitches()[0]);
        let memory = self.buffer_to_prime_fd(handle, drm::CLOEXEC | drm::RDWR);
        self.close_buffer(handle).unwrap();
        let (memory, length) = (memory.ok()?, (row * height) as usize);
        // SAFETY: the mapping is new and as long as the picture, and is only read until it is unmapped.
        unsafe {
            let at = mmap(null_mut(), length, ProtFlags::READ, MapFlags::SHARED, &memory, 0).unwrap();
            let pixel = |x: u32, y: u32| {
                assert!(x < width && y < height);
                at.byte_add((y * row + x * 4) as usize).cast::<u32>().read_volatile() & 0xff_ffff
            };
            let seen = look((width, height), &pixel);
            munmap(at, length).unwrap();
            Some(seen)
        }
    }

    /// A picture with a colour for each pixel, and the bytes in a row of it.
    pub fn picture(&self, (width, height): (i32, i32), color: impl Fn(i32, i32) -> u32) -> (OwnedFd, u32) {
        let mut buffer = self.create_dumb_buffer((width as u32, height as u32), Fourcc::Xrgb8888, 32).unwrap();
        let row = buffer.pitch() as usize;
        for (y, row) in self.map_dumb_buffer(&mut buffer).unwrap().chunks_exact_mut(row).enumerate() {
            for (x, pixel) in row.as_chunks_mut().0.iter_mut().enumerate() {
                *pixel = color(x as i32, y as i32).to_le_bytes();
            }
        }
        (self.buffer_to_prime_fd(buffer.handle(), drm::CLOEXEC | drm::RDWR).unwrap(), buffer.pitch())
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        remove(&self.dir);
    }
}

fn cards() -> Vec<u32> {
    let names = fs::read_dir("/dev/dri").unwrap().map(|entry| entry.unwrap().file_name());
    names.filter_map(|name| name.to_str()?.strip_prefix("card")?.parse().ok()).collect()
}

/// The number of the card that was not there before.
fn new_card(before: &[u32]) -> u32 {
    let begin = Instant::now();
    loop {
        if let Some(new) = cards().into_iter().find(|card| !before.contains(card)) {
            return new;
        }
        assert!(begin.elapsed() < Duration::from_secs(5), "the card did not come");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// configfs lets go of a directory once its links are gone, from the inside out.
fn remove(dir: &Path) {
    let _ = fs::write(dir.join("enabled"), "0");
    let inside = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    for (group, links) in [
        ("connectors", "possible_encoders"),
        ("encoders", "possible_crtcs"),
        ("planes", "possible_crtcs"),
        ("crtcs", ""),
    ] {
        for item in inside(dir.join(group)) {
            if !links.is_empty() {
                inside(item.join(links)).for_each(|link| fs::remove_file(link).unwrap());
            }
            fs::remove_dir(item).unwrap();
        }
    }
    fs::remove_dir(dir).unwrap();
}
