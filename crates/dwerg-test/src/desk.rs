use std::{
    cell::RefCell,
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{BufRead, BufReader, Write},
    ops::Range,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use dwerg_comp::{
    ClockKind,
    control::{self, Client, Frame, Reply, Report, Swipe, Touch},
};
use dwerg_protocol::client::dwerg_shell_v1::Role;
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

    /// Where a colour is: left, top, width and height of the smallest rectangle that has all pixels of it. None when it is
    /// nowhere.
    pub fn bounds(&self, color: [u8; 4]) -> Option<[f64; 4]> {
        let pixels = self.pixels.as_chunks::<4>().0.iter().enumerate();
        let at = |i: usize| (i as u32 % self.width, i as u32 / self.width);
        let of = |(x, y)| [x, y, x + 1, y + 1];
        let all = pixels.filter(|(_, pixel)| **pixel == color).map(|(i, _)| of(at(i)));
        let [left, top, right, bottom] =
            all.reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
        Some([left, top, right - left, bottom - top].map(f64::from))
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

/// What a run cost, from [`Desk::cost`].
#[derive(Clone, Debug)]
pub struct Cost {
    /// Commits of each of the shell's surfaces: role, name, and the output it was on at the time. Those without one are not
    /// in it, and those that are gone since then are.
    pub commits: BTreeMap<(u32, String, u32), u64>,
    /// The frames of all outputs.
    pub frames: Vec<Frame>,
    updates: u32,
    /// When it began, by the clock.
    begun: u64,
    periods: BTreeMap<u32, u64>,
}

impl Cost {
    /// Commits of all of the shell's surfaces.
    pub fn commits(&self) -> u32 {
        self.commits.values().sum::<u64>() as u32
    }

    /// Times a framebuffer was drawn into.
    pub fn passes(&self) -> u32 {
        self.frames.iter().map(|frame| frame.passes).sum::<u64>() as u32
    }

    /// Quads drawn.
    pub fn draws(&self) -> u32 {
        self.frames.iter().map(|frame| frame.draws).sum::<u64>() as u32
    }

    /// Pixels in the damage.
    pub fn damaged(&self) -> u64 {
        self.frames.iter().map(|frame| frame.damaged).sum()
    }

    /// Pictures of the shell that a frame showed although a newer one was asked for, once for every frame. Ends the test
    /// when none was asked for in the run, since then none could have been stale.
    pub fn stale(&self) -> u32 {
        assert!(self.updates > 0, "the shell was sent no update in this run, so nothing says what is stale");
        self.frames.iter().map(|frame| frame.stale).sum()
    }

    /// Refreshes of an output that did not show the next step of a motion, from and to these moments of the run. Each of
    /// them is a late frame, and so are those before the first step and after the last one. The first refresh that counts is
    /// the one after `from`, so that is when the motion can be seen for the first time, not when it is asked for. For an
    /// output with a fixed rate.
    pub fn missed(&self, output: u32, motion: Motion<'_>, during: Range<Duration>) -> u32 {
        let period = self.periods[&output];
        let [from, to] = [during.start, during.end].map(|moment| self.begun + moment.as_nanos() as u64);
        let refreshes = (to / period).saturating_sub(from / period);
        assert!(refreshes > 0, "output {output} has no refresh in {during:?}");
        let on_time = |f: &&Frame| f.output == output && f.changed && f.shown_at > from && f.shown_at <= to;
        let steps = self.frames.iter().filter(on_time).filter(|frame| match motion {
            Motion::Commits(role, name) => frame.commits.iter().any(|of| of.0 == Some(role.into()) && of.1 == name),
            Motion::Compositor => {
                let commits = &frame.commits;
                assert!(commits.is_empty(), "{commits:?} committed on output {output}, so its frames say nothing");
                true
            }
        });
        refreshes.saturating_sub(steps.count() as u64) as u32
    }
}

/// What moves, for [`Cost::missed`].
#[derive(Clone, Copy, Debug)]
pub enum Motion<'a> {
    /// A surface of the shell, by its role and name, with a commit for each step. What else changes is no step of it.
    Commits(Role, &'a str),
    /// The compositor moves something by itself, and nobody commits. Nothing else may change on that output, since a frame
    /// does not say what for: a commit there ends the test, and a second motion of the compositor's hides a late frame.
    Compositor,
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
    clock: ClockKind,
    control: RefCell<(BufReader<UnixStream>, u32)>,
}

const SOCKET: &str = "wayland-test";

/// How long anything may take: 30 seconds, or `DWERG_PATIENCE` for an emulated machine.
pub fn patience() -> Duration {
    Duration::from_secs(std::env::var("DWERG_PATIENCE").map_or(30, |seconds| seconds.parse().unwrap()))
}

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
        Self::start_with(options, None, "")
    }

    /// Starts the login screen, which this program shows. The looks of users are where this curtain listens.
    pub fn greeter(outputs: &[&str], clock: ClockKind, program: Vec<OsString>, curtain: &Path) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        Self::begin(
            DeskOptions { outputs, clock, shell: program },
            None,
            "",
            "--greeter",
            &[("DWERG_CURTAIN", curtain)],
        )
    }

    /// Starts as the main process of a session, with the test at the other end of the notification socket.
    pub fn at_login(output: &str, notify: &Path) -> Self {
        let options = DeskOptions { outputs: vec![output.into()], clock: ClockKind::Virtual, shell: Vec::new() };
        Self::start_with(options, Some(notify), "")
    }

    /// Starts one after the login screen, as the main process of a session: another one has the displays, and there is none of
    /// its own before [`Come`](control::Command::Come). `lock` is the program of the lock.
    pub fn after_greeter(notify: &Path, curtain: &Path, lock: &Path) -> Self {
        let options = DeskOptions { outputs: Vec::new(), clock: ClockKind::Virtual, shell: Vec::new() };
        Self::begin(options, Some(notify), "", "--", &[("DWERG_CURTAIN", curtain), ("DWERG_DESK_LOCK", lock)])
    }

    /// Starts one with a clock that goes on, which keeps wallpapers as large as a display in this folder.
    pub fn with_cache(outputs: &[&str], folder: &Path) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        Self::begin(
            DeskOptions { outputs, clock: ClockKind::Real, shell: Vec::new() },
            None,
            "",
            "--",
            &[("DWERG_DESK_WALLPAPERS", folder)],
        )
    }

    /// Starts one that is on the user's bus at this address, as in a session.
    pub fn on_bus(outputs: &[&str], address: &str) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        let options = DeskOptions { outputs, clock: ClockKind::Virtual, shell: Vec::new() };
        Self::begin(options, None, "", "--", &[("DWERG_DESK_BUS", Path::new(address))])
    }

    /// Starts one that keeps its windows in this file, and has those of the session before from there.
    pub fn with_session(outputs: &[&str], settings: &str, file: &Path) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        let options = DeskOptions { outputs, clock: ClockKind::Virtual, shell: Vec::new() };
        Self::begin(options, None, settings, "--", &[("DWERG_DESK_SESSION", file)])
    }

    /// Starts one that leaves with this curtain what the login screen shows of its user.
    pub fn with_curtain(outputs: &[&str], clock: ClockKind, settings: &str, curtain: &Path) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        let options = DeskOptions { outputs, clock, shell: Vec::new() };
        Self::begin(options, None, settings, "--", &[("DWERG_CURTAIN", curtain)])
    }

    /// Starts with the given XDG data folder for the compositor's installed apps.
    pub fn with_data(outputs: &[&str], data: &Path) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        let options = DeskOptions { outputs, clock: ClockKind::Virtual, shell: Vec::new() };
        Self::begin(options, None, "", "--", &[("XDG_DATA_HOME", data), ("XDG_DATA_DIRS", data)])
    }

    /// Starts on a machine whose batteries and chargers are in this folder, as in `/sys/class/power_supply`.
    pub fn with_power(outputs: &[&str], folder: &Path) -> Self {
        let outputs = outputs.iter().map(ToString::to_string).collect();
        let options = DeskOptions { outputs, clock: ClockKind::Virtual, shell: Vec::new() };
        Self::begin(options, None, "", "--", &[("DWERG_TEST_POWER_SUPPLY", folder)])
    }

    /// Like the session itself, with settings in place before the first frame.
    pub fn start_with(options: DeskOptions, notify: Option<&Path>, settings: &str) -> Self {
        Self::begin(options, notify, settings, "--", &[])
    }

    /// Cut a long ttfx effect short to exercise completion and restart under the virtual clock.
    pub fn short_effect() -> Self {
        let options = DeskOptions { outputs: vec!["800x600".into()], clock: ClockKind::Virtual, shell: Vec::new() };
        Self::begin(
            options,
            None,
            "power.screensaver = 4\npower.screen-off = 0",
            "--",
            &[("DWERG_TEST_SHORT_EFFECT", Path::new("1"))],
        )
    }

    fn begin(
        options: DeskOptions,
        notify: Option<&Path>,
        settings: &str,
        what: &str,
        places: &[(&str, &Path)],
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = File::create(dir.path().join("log")).unwrap();
        let clock = if options.clock == ClockKind::Virtual { "virtual" } else { "real" };
        if !settings.is_empty() {
            std::fs::write(dir.path().join("settings.toml"), settings).unwrap();
        }
        let mut command = Command::new(program("dwerg-desk"));
        if let Some(notify) = notify {
            command.env("NOTIFY_SOCKET", notify);
        }
        command
            .envs(places.iter().copied())
            .arg(dir.path().join("control"))
            .args([SOCKET, clock])
            .args(&options.outputs);
        if !options.shell.is_empty() {
            command.arg(what).args(&options.shell);
        }
        // A program that a test puts there is found before the system's.
        let system = std::env::var_os("PATH").unwrap_or_default();
        let path = std::iter::once(dir.path().join("bin")).chain(std::env::split_paths(&system));
        let child = command
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("XDG_RUNTIME_DIR", dir.path())
            // llvmpipe rounds by the width of its vectors, which would be the machine's.
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .env_remove("WAYLAND_DISPLAY")
            // A shell that is in a session of Dwerg's tells GTK's apps of its settings.
            .env_remove("XDG_CURRENT_DESKTOP")
            .stdin(Stdio::null())
            .stderr(log.try_clone().unwrap())
            .stdout(log)
            .spawn()
            .unwrap();
        let control = RefCell::new((BufReader::new(UnixStream::pair().unwrap().0), 0));
        let mut desk = Self { control, dir, child, clock: options.clock };
        let begin = Instant::now();
        let stream = loop {
            if let Ok(stream) = UnixStream::connect(desk.dir.path().join("control")) {
                break stream;
            }
            let ended = desk.child.try_wait().unwrap();
            assert!(ended.is_none(), "the compositor ended: {ended:?}");
            assert!(begin.elapsed() < patience(), "the compositor did not open its control socket");
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_read_timeout(Some(patience())).unwrap();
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

    /// Moves the clock on, and makes the frames that are due on the way. The clock stands still while anybody computes: it
    /// goes on once the shell, and each client that this process started or runs in a thread, has answered what it was
    /// told. So what they do takes no time, on a slow machine as on a fast one.
    pub fn advance(&self, by: Duration) {
        run_down(by.as_nanos() as u64, patience(), Instant::now, |left| {
            self.settle();
            match self.control(&control::Command::Advance { nanoseconds: left }) {
                Reply::Advanced { left } => left,
                other => panic!("{other:?}"),
            }
        });
        self.settle();
    }

    /// Waits until the compositor and all clients have done what they can do without time going on. With a real clock it
    /// always goes on.
    pub fn settle(&self) {
        if self.clock == ClockKind::Virtual {
            probe::settle(patience());
        }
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

    /// What the compositor and the shell did in a run. Only frames that began in it count.
    pub fn cost(&self, run: impl FnOnce()) -> Cost {
        self.settle();
        self.control(&control::Command::Reset);
        let begun = self.report().now;
        run();
        self.settle();
        let Report { frames, updates, outputs, commits: all, .. } = self.report();
        let mut commits = BTreeMap::new();
        all.into_iter().for_each(|of| *commits.entry(of).or_default() += 1);
        let periods = outputs.iter().map(|output| (output.number, output.period)).collect();
        Cost { commits, frames, updates, begun, periods }
    }

    /// How many refreshes of an output it takes from something that is done just after one until the output shows it: 1 is
    /// the very next one.
    pub fn latency(&self, output: u32, act: impl FnOnce(), so: impl Fn(&Image) -> bool) -> u32 {
        let report = self.report();
        let period = report.outputs.iter().find(|o| o.number == output).expect("no such output").period;
        let begin = report.now.next_multiple_of(period);
        self.advance(Duration::from_nanos(begin + 10_000 - report.now));
        assert!(!so(&self.capture(output)), "it is so before anything was done");
        act();
        for _ in 0..60 {
            self.advance(Duration::from_nanos(period));
            if so(&self.capture(output)) {
                // A picture can be captured from the moment it is drawn, which is before it is seen.
                let frame = self.report().frames.into_iter().rfind(|frame| frame.output == output && frame.changed);
                return ((frame.expect("no frame").shown_at - begin + period / 2) / period) as u32;
            }
        }
        panic!("not shown after 60 refreshes")
    }

    /// What there is and what it has cost.
    pub fn report(&self) -> Report {
        match self.control(&control::Command::Report) {
            Reply::Report(report) => *report,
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
            assert!(begin.elapsed() < patience(), "never so: {what}. {report:#?}");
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
        ScriptedClient::connect(&self.listen(client))
    }

    /// A shell that has not come to the desktop's own protocol yet.
    pub fn connect_as_a_shell_that_starts(&self) -> ScriptedClient {
        ScriptedClient::connect_without(&self.listen(Client::Shell), "dwerg_shell_v1")
    }

    /// The path of a socket for one client of this kind.
    pub fn listen(&self, client: Client) -> PathBuf {
        let number = {
            let mut control = self.control.borrow_mut();
            control.1 += 1;
            control.1
        };
        let path = self.dir.path().join(format!("socket-{number}"));
        self.control(&control::Command::Listen { path: path.clone(), client });
        path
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

    /// Waits for the end of the compositor, and says whether it ended well.
    pub fn ends(&mut self) -> bool {
        let begin = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.success();
            }
            assert!(begin.elapsed() < patience(), "the compositor does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The same for one that ends by itself while the clock goes on for so long. It may be gone before it answers.
    pub fn ends_within(&mut self, by: Duration) -> bool {
        let mut left = by.as_nanos() as u64;
        while left > 0 && self.is_alive() {
            self.settle();
            let (stream, _) = &mut *self.control.borrow_mut();
            let command = serde_json::to_string(&control::Command::Advance { nanoseconds: left }).unwrap();
            let mut line = String::new();
            if writeln!(stream.get_mut(), "{command}").and_then(|()| stream.read_line(&mut line)).is_err() {
                break;
            }
            let Ok(Reply::Advanced { left: after }) = serde_json::from_str(&line) else { break };
            left = after;
        }
        self.ends()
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

/// Takes steps until nothing is left. Ends the test when none of them moved the clock for as long as it has patience, as when
/// a client is told again and again to draw at once and never draws what it was asked for.
fn run_down(mut left: u64, patience: Duration, time: impl Fn() -> Instant, step: impl Fn(u64) -> u64) {
    let mut moved = time();
    loop {
        let now = step(left);
        if now == 0 {
            return;
        }
        if now < left {
            moved = time();
        }
        assert!(
            time() - moved < patience,
            "something is due again and again at the same moment, {now} ns from the end"
        );
        left = now;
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
    use std::cell::Cell;

    use super::*;

    #[test]
    fn a_row_has_the_parts_beside_each_other() {
        let picture = |first: u8| Image { width: 3, height: 2, pixels: (0..6).flat_map(|i| [first + i; 4]).collect() };
        let row = Image::row(&[10, 20].map(|first| picture(first).part((1, 0, 2, 2))));
        assert_eq!((row.width, row.height), (2 + 8 + 2, 2));
        let at = |x, y| row.at(x, y)[0];
        assert_eq!([at(0, 0), at(1, 1), at(2, 0), at(9, 1), at(10, 0), at(11, 1)], [11, 15, 255, 255, 21, 25]);
    }

    /// Each step takes a tenth of the patience.
    fn run_down_slowly(left: u64, step: impl Fn(u64) -> u64) {
        let time = Cell::new(Instant::now());
        run_down(
            left,
            Duration::from_millis(50),
            || time.get(),
            |left| {
                time.set(time.get() + Duration::from_millis(5));
                step(left)
            },
        );
    }

    #[test]
    #[should_panic(expected = "again and again at the same moment, 70 ns from the end")]
    fn a_clock_that_stands_still_ends_the_test() {
        run_down_slowly(100, |left| left.min(70));
    }

    #[test]
    fn a_clock_that_moves_on_slowly_has_its_time() {
        run_down_slowly(20, |left| left - 1);
    }

    #[test]
    fn the_bounds_have_every_pixel_of_the_colour() {
        let mut picture = Image { width: 5, height: 4, pixels: vec![0; 80] };
        assert_eq!(picture.bounds([9; 4]), None);
        for (x, y) in [(3, 1), (1, 2)] {
            picture.pixels[(y * 5 + x) * 4..][..4].fill(9);
        }
        assert_eq!(picture.bounds([9; 4]), Some([1., 1., 3., 2.]));
        assert_eq!(picture.bounds([0; 4]), Some([0., 0., 5., 4.]));
    }
}
