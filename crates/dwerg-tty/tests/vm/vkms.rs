//! Displays that are not there, made through configfs.

use std::{
    fs::{self, File},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::fs::symlink,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use smithay::{
    backend::allocator::Fourcc,
    reexports::drm::{self, buffer::Buffer as _, control::Device as _},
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
        let root = Path::new("/sys/kernel/config/vkms");
        assert!(root.exists(), "vkms is not loaded, see dev/vm/run");
        let dir = root.join("dwerg");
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
        let begin = Instant::now();
        let number = loop {
            if let Some(new) = cards().into_iter().find(|card| !before.contains(card)) {
                break new;
            }
            assert!(begin.elapsed() < Duration::from_secs(5), "the card did not come");
            std::thread::sleep(Duration::from_millis(10));
        };
        Self { dir, number }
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

    /// What the kernel has on its pipes and planes.
    pub fn state(&self) -> String {
        fs::read_to_string(format!("/sys/kernel/debug/dri/{}/state", self.number)).unwrap()
    }

    /// How many of its planes show something.
    pub fn planes(&self) -> usize {
        let state = self.state();
        state.lines().filter_map(|line| line.trim().strip_prefix("fb=")).filter(|fb| *fb != "0").count()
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
    /// A picture of one colour, and the bytes in a row of it.
    pub fn picture(&self, (width, height): (i32, i32), color: u32) -> (OwnedFd, u32) {
        let mut buffer = self.create_dumb_buffer((width as u32, height as u32), Fourcc::Xrgb8888, 32).unwrap();
        for pixel in self.map_dumb_buffer(&mut buffer).unwrap().as_chunks_mut().0 {
            *pixel = color.to_le_bytes();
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
