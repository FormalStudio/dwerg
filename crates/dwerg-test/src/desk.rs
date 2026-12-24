use std::{
    cell::RefCell,
    ffi::OsString,
    fs::File,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::{
    ClockKind,
    control::{self, Client, Reply, Report, Swipe, Touch},
};
use tempfile::TempDir;

use crate::{ScriptedClient, probe};

/// Pixels: red, green, blue and alpha, a byte each, the upper row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Four bytes for each pixel.
    pub pixels: Vec<u8>,
}

impl From<dwerg_render::Image> for Image {
    fn from(dwerg_render::Image { width, height, pixels }: dwerg_render::Image) -> Self {
        Self { width, height, pixels }
    }
}

impl Image {
    /// The colour of a pixel.
    pub fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let start = ((y * self.width + x) * 4) as usize;
        [0, 1, 2, 3].map(|i| self.pixels[start + i])
    }

    /// A part of it: left, top, width and height.
    pub fn part(&self, (left, top, width, height): (u32, u32, u32, u32)) -> Self {
        assert!(left + width <= self.width && top + height <= self.height, "the part is not inside the picture");
        let row = |y: u32| &self.pixels[((y * self.width + left) * 4) as usize..][..width as usize * 4];
        Self { width, height, pixels: (top..top + height).flat_map(row).copied().collect() }
    }

    /// Pictures of one height beside each other, with a gap that nothing on a desktop looks like.
    pub fn row(pictures: &[Self]) -> Self {
        const GAP: [u8; 4] = [255, 0, 255, 255];
        let height = pictures.first().map_or(0, |first| first.height);
        assert!(pictures.iter().all(|picture| picture.height == height), "the pictures are not of one height");
        let mut pixels = Vec::new();
        for y in 0..height {
            for (i, picture) in pictures.iter().enumerate() {
                if i > 0 {
                    pixels.extend(GAP.repeat(8));
                }
                let row = picture.width as usize * 4;
                pixels.extend(&picture.pixels[y as usize * row..][..row]);
            }
        }
        Self { width: (pixels.len() / 4).checked_div(height as usize).unwrap_or(0) as u32, height, pixels }
    }
}

/// How a [`Desk`] starts.
#[derive(Clone, Debug)]
pub struct DeskOptions {
    /// One output each, like `1920x1080@120*2+notch=200x32`. Their numbers are 1, 2 and so on.
    pub outputs: Vec<String>,
    /// Virtual, unless the test measures time or wakeups.
    pub clock: ClockKind,
    /// The program that the compositor starts as its shell, with its arguments, or nothing.
    pub shell: Vec<OsString>,
}

/// A compositor without a display in a process of its own. It ends with this value, and when the test fails its messages
/// are printed.
#[derive(Debug)]
pub struct Desk {
    dir: TempDir,
    child: Child,
    control: RefCell<(BufReader<UnixStream>, u32)>,
}

const SOCKET: &str = "wayland-test";
const PATIENCE: Duration = Duration::from_secs(30);

impl Desk {
    /// Starts a compositor whose clock stands still, without a shell.
    pub fn start(outputs: &[&str]) -> Self {
        Self::with(DeskOptions {
            outputs: outputs.iter().map(ToString::to_string).collect(),
            clock: ClockKind::Virtual,
            shell: Vec::new(),
        })
    }

    /// Starts a compositor.
    pub fn with(options: DeskOptions) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = File::create(dir.path().join("log")).unwrap();
        let clock = if options.clock == ClockKind::Virtual { "virtual" } else { "real" };
        let mut command = Command::new(program("dwerg-desk"));
        command.arg(dir.path().join("control")).args([SOCKET, clock]).args(&options.outputs);
        if !options.shell.is_empty() {
            command.arg("--").args(&options.shell);
        }
        let child = command
            .env("XDG_RUNTIME_DIR", dir.path())
            // llvmpipe rounds by the width of its vectors, which would be the machine's.
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .stderr(log.try_clone().unwrap())
            .stdout(log)
            .spawn()
            .unwrap();
        let mut desk = Self { control: RefCell::new((BufReader::new(UnixStream::pair().unwrap().0), 0)), dir, child };
        let begin = Instant::now();
        let stream = loop {
            if let Ok(stream) = UnixStream::connect(desk.dir.path().join("control")) {
                break stream;
            }
            let ended = desk.child.try_wait().unwrap();
            assert!(ended.is_none(), "the compositor ended: {ended:?}");
            assert!(begin.elapsed() < PATIENCE, "the compositor did not open its control socket");
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        desk.control = RefCell::new((BufReader::new(stream), 0));
        desk
    }

    /// Sends a command to the control socket, and ends the test when it fails.
    pub fn control(&self, command: &control::Command) -> Reply {
        let (stream, _) = &mut *self.control.borrow_mut();
        writeln!(stream.get_mut(), "{}", serde_json::to_string(command).unwrap()).unwrap();
        let mut line = String::new();
        let read = stream.read_line(&mut line);
        assert!(read.as_ref().is_ok_and(|n| *n > 0), "no answer to {command:?}: {read:?}");
        match serde_json::from_str(&line).unwrap() {
            Reply::Failed(error) => panic!("{command:?}: {error}"),
            reply => reply,
        }
    }

    /// Moves the clock on, and makes the frames that are due on the way.
    pub fn advance(&self, by: Duration) {
        self.control(&control::Command::Advance { nanoseconds: by.as_nanos() as u64 });
    }

    /// Moves the clock on by a sixtieth of a second and a bit, after which each output has shown what is there now.
    pub fn frame(&self) {
        self.advance(Duration::from_millis(18));
    }

    /// What an output shows, by its number from 1.
    pub fn capture(&self, output: u32) -> Image {
        let path = self.dir.path().join("picture");
        match self.control(&control::Command::Capture { output, path: path.clone() }) {
            Reply::Captured { width, height } => Image { width, height, pixels: std::fs::read(path).unwrap() },
            other => panic!("{other:?}"),
        }
    }

    /// What an output shows at some moments of one run, beside each other: a film strip. The moments are milliseconds from
    /// now, in order, and the clock is at the last one afterwards. `part` is what to show of the output, as in
    /// [`Image::part`], or all of it. A moment shows the last frame that was drawn by then.
    pub fn strip(&self, output: u32, part: Option<(u32, u32, u32, u32)>, moments: &[u64]) -> Image {
        let mut now = 0;
        let mut pictures = Vec::new();
        for moment in moments {
            self.advance(Duration::from_millis(moment.checked_sub(now).expect("the moments are not in order")));
            now = *moment;
            let picture = self.capture(output);
            pictures.push(part.map_or_else(|| picture.clone(), |part| picture.part(part)));
        }
        Image::row(&pictures)
    }

    /// Turns the wheel, in clicks: to the right and down.
    pub fn wheel(&self, x: f64, y: f64) {
        let parts = |clicks: f64| (clicks * 120.).round() as i32;
        self.control(&control::Command::Wheel { x: parts(x), y: parts(y) });
    }

    /// Does something with a finger on a screen.
    pub fn touch(&self, touch: Touch) {
        self.control(&control::Command::Touch(touch));
    }

    /// Does something with three or more fingers on the touchpad.
    pub fn swipe(&self, swipe: Swipe) {
        self.control(&control::Command::Swipe(swipe));
    }

    /// Moves the fingers of a swipe that has begun, at one speed and with an event every 8 ms like a touchpad's, while the
    /// clock runs. They stay down.
    pub fn swipe_by(&self, (x, y): (f64, f64), during: Duration) {
        let steps = (during.as_millis() / 8).max(1) as u32;
        let part = f64::from(steps).recip();
        for _ in 0..steps {
            self.advance(during / steps);
            self.swipe(Swipe::Move { x: x * part, y: y * part });
        }
    }

    /// What there is and what it has cost.
    pub fn report(&self) -> Report {
        match self.control(&control::Command::Report) {
            Reply::Report(report) => report,
            other => panic!("{other:?}"),
        }
    }

    /// Lets time pass, frame by frame, until something is so. For what another process does in its own time.
    pub fn until(&self, what: &str, mut so: impl FnMut(&Report) -> bool) -> Report {
        let begin = Instant::now();
        loop {
            let report = self.report();
            if so(&report) {
                return report;
            }
            assert!(begin.elapsed() < PATIENCE, "never so: {what}. {report:#?}");
            self.frame();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The path of the Wayland socket for ordinary apps.
    pub fn socket(&self) -> PathBuf {
        self.dir.path().join(SOCKET)
    }

    /// The directory for sockets and files of this desk, which is `XDG_RUNTIME_DIR` for what runs in it.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// A scripted client that is an ordinary app.
    pub fn connect(&self) -> ScriptedClient {
        ScriptedClient::connect(&self.socket())
    }

    /// A scripted client of a kind the compositor treats differently.
    pub fn connect_as(&self, client: Client) -> ScriptedClient {
        let number = {
            let mut control = self.control.borrow_mut();
            control.1 += 1;
            control.1
        };
        let path = self.dir.path().join(format!("socket-{number}"));
        self.control(&control::Command::Listen { path: path.clone(), client });
        ScriptedClient::connect(&path)
    }

    /// The compositor's process.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The compositor's own memory in MB.
    pub fn memory(&self) -> f64 {
        probe::memory(self.pid())
    }

    /// What the compositor wrote to its log so far.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    /// Whether the compositor still runs.
    pub fn is_alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("--- the compositor's messages\n{}---", self.log());
        }
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// The path of a program of the workspace, like `dwerg-shell` or `examples/fixture`. `just test` builds them first.
pub fn program(name: &str) -> PathBuf {
    let test = std::env::current_exe().unwrap();
    // target/debug/deps/<test>, or target/debug/<name>.
    let found = test.ancestors().skip(1).take(2).map(|dir| dir.join(name)).find(|path| path.exists());
    found.unwrap_or_else(|| panic!("{name} is not built: run `just build`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_has_the_parts_beside_each_other() {
        let picture = |first: u8| Image { width: 3, height: 2, pixels: (0..6).flat_map(|i| [first + i; 4]).collect() };
        let row = Image::row(&[10, 20].map(|first| picture(first).part((1, 0, 2, 2))));
        assert_eq!((row.width, row.height), (2 + 8 + 2, 2));
        let at = |x, y| row.at(x, y)[0];
        assert_eq!([at(0, 0), at(1, 1), at(2, 0), at(9, 1), at(10, 0), at(11, 1)], [11, 15, 255, 255, 21, 25]);
    }
}
