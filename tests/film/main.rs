//! The films of the README: the real desktop with real apps, at a time that stands still while anybody draws. So they are smooth
//! however slow the machine is. `just film` makes all of them in `docs/images`, `just film hero` one.

#![allow(clippy::unwrap_used, reason = "a film ends at the first thing that is wrong")]

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use dwerg_comp::{
    ClockKind,
    control::{Command as Do, Swipe},
};
use dwerg_test::{Desk, DeskOptions, program, root};
use image::{Rgb, RgbImage};
use tempfile::TempDir;

#[allow(dead_code, reason = "the film of drag and drop has the rest")]
#[path = "../../docs/design/drag-and-drop/prototype/src/photo.rs"]
mod photo;

mod close_up;
mod cover;
mod films;
#[path = "../../crates/dwerg-services/tests/players/mod.rs"]
mod players;

const LEFT: u32 = 0x110;
const TAB: u32 = 15;
const T: u32 = 20;
const ENTER: u32 = 28;
const L: u32 = 38;
const ALT: u32 = 56;
const SUPER: u32 = 125;

/// A picture each 20 ms, which every format of moving pictures can say exactly.
const FRAME: Duration = Duration::from_millis(20);
const OUTPUT: &str = "1600x1000@50*1.25";

/// Where the pointer is when nobody needs it: over nothing, on the desktop and in the overview.
const REST: (f64, f64) = (250., 745.);

const PHOTOS: [&str; 10] =
    ["Crane", "Dunes", "Ferry", "Gulls", "Lamp", "Lighthouse", "Meadow", "Mooring", "Rooftops", "Sails"];

fn picture(path: &Path, (width, height): (u32, u32), color: impl Fn(f32, f32) -> [f32; 3]) {
    let picture = RgbImage::from_fn(width, height, |x, y| {
        let color = color((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32);
        Rgb(color.map(|part| (part * 255.).round().clamp(0., 255.) as u8))
    });
    picture.save(path).unwrap();
}

/// A desktop with its apps, and what it shows as a film.
struct Set {
    apps: Vec<Child>,
    desk: Desk,
    home: TempDir,
    film: Option<Child>,
    hand: (f64, f64),
    time: Option<u64>,
    beat: Option<std::os::unix::net::UnixDatagram>,
}

impl Drop for Set {
    fn drop(&mut self) {
        for app in &mut self.apps {
            app.kill().ok();
            app.wait().ok();
        }
    }
}

impl Set {
    fn new(dark: bool, settings: &str) -> Self {
        // Drawing a film takes minutes, so the clock stands still.
        Self::at(dark, settings, "Dec 25\u{2002}10:10")
    }

    /// With this in the bar for the time, or the real one without a text.
    fn at(dark: bool, settings: &str, clock: &str) -> Self {
        Self::screen(dark, settings, clock, OUTPUT, &[], &[])
    }

    fn screen(dark: bool, settings: &str, clock: &str, output: &str, environment: &[String], machine: &[&str]) -> Self {
        Self::start(dark, settings, clock, output, environment, machine, false)
    }

    fn start(
        dark: bool,
        settings: &str,
        clock: &str,
        output: &str,
        environment: &[String],
        machine: &[&str],
        login: bool,
    ) -> Self {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        let style = if dark { "dark" } else { "light" };
        let wallpaper = if login {
            root().join(format!("packaging/backgrounds/loom-{style}.webp"))
        } else {
            let wallpaper = path.join("wallpaper.png");
            let (sky, land): (_, &[u32]) = if dark {
                ([0x0018_2445, 0x0083_7fb5], &[0x005a_5f96, 0x003b_4478, 0x0026_2f5a, 0x0017_1d3d])
            } else {
                ([0x008f_c1ea, 0x00fd_f0df], &[0x00b4_c6dc, 0x0088_a6c8, 0x005d_80aa, 0x003c_5c86])
            };
            picture(&wallpaper, (1600, 1000), |u, v| photo::hills(u, v, sky, land, 3.4));
            wallpaper
        };
        for folder in ["config/dwerg", "config/ghostty", "data/applications"] {
            fs::create_dir_all(path.join(folder)).unwrap();
        }
        let settings = format!(
            "[appearance]\nstyle = \"{style}\"\nwallpaper = \"{0}\"\nwallpaper-dark = \"{0}\"\n[dock]\n\
             pinned = [\"dev.formalsnake.trove\", \"com.mitchellh.ghostty\", \"dev.formalsnake.notes\", \"firefox\"]\n{settings}",
            wallpaper.display()
        );
        fs::write(path.join("config/dwerg/settings.toml"), &settings).unwrap();
        let theme = if dark { "Adwaita Dark" } else { "Adwaita" };
        fs::write(
            path.join("config/ghostty/config"),
            format!("theme = {theme}\nfont-family = Adwaita Mono\nfont-size = 11\nwindow-padding-x = 12\nwindow-padding-y = 8\ncursor-style-blink = false\nconfirm-close-surface = false\ntitle = ~/harbour\nwindow-theme = {style}\n"),
        )
        .unwrap();
        std::os::unix::fs::symlink(root().join("tests/fonts"), path.join("data/fonts")).unwrap();
        let trove = root().join("tests/film/trove.png");
        for (name, icon) in
            [("Trove", trove.to_str().unwrap()), ("Notes", "accessories-text-editor"), ("Mail", "mail-unread-symbolic")]
        {
            let entry = format!("[Desktop Entry]\nType=Application\nName={name}\nIcon={icon}\nExec=true\n");
            let file = format!("data/applications/dev.formalsnake.{}.desktop", name.to_lowercase());
            fs::write(path.join(file), entry).unwrap();
        }
        let of = |name: &str, folder: &str| format!("{name}={}", path.join(folder).display()).into();
        let mut shell = vec![
            "env".into(),
            of("XDG_CONFIG_HOME", "config"),
            of("XDG_DATA_HOME", "data"),
            of("XDG_STATE_HOME", "state"),
            of("STAGE_TIME", "time"),
        ];
        shell.extend(environment.iter().map(Into::into));
        shell.extend([
            program("examples/stage").into(),
            path.join("config/dwerg/settings.toml").into_os_string(),
            clock.into(),
            "network-wired-symbolic".into(),
            "audio-volume-high-symbolic".into(),
            "system-shutdown-symbolic".into(),
        ]);
        shell.extend(machine.iter().map(Into::into));
        let options = DeskOptions { outputs: vec![output.into()], clock: ClockKind::Virtual, shell };
        if login {
            let path = home.path().join("notify");
            let systemd = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
            let desk = Desk::start_with(options, Some(&path), &settings);
            let start = std::time::Instant::now();
            while desk.report().wallpapers == 0 {
                desk.advance(Duration::ZERO);
                assert!(start.elapsed() < Duration::from_secs(60), "the wallpaper never came");
                std::thread::sleep(Duration::from_millis(5));
            }
            desk.advance(FRAME);
            systemd.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut word = [0; 64];
            let length = systemd.recv(&mut word).unwrap();
            assert_eq!(&word[..length], b"READY=1");
            return Self { apps: Vec::new(), desk, home, film: None, hand: REST, time: None, beat: None };
        }
        let desk = Desk::with(options);
        desk.control(&Do::Settings { toml: settings });
        desk.until("the bar is there", |report| report.surfaces.iter().any(|surface| surface.picture.is_some()));
        desk.control(&Do::Wallpaper { path: Some(wallpaper) });
        let set = Self { apps: Vec::new(), desk, home, film: None, hand: REST, time: None, beat: None };
        set.wait(500);
        set
    }

    /// Time goes on without being filmed.
    fn wait(&self, milliseconds: u64) {
        for _ in 0..milliseconds / 20 {
            self.desk.advance(FRAME);
        }
    }

    /// Starts an app and puts its window there.
    fn open(&mut self, program: &str, words: &[&str], [left, top, width, height]: [f64; 4]) {
        let home = self.home.path();
        let known: Vec<_> = self.desk.report().windows.iter().map(|(id, ..)| *id).collect();
        let mut command = Command::new("dbus-run-session");
        command
            .arg("--")
            .arg(root().join("tests/apps/portal"))
            .arg(program)
            .args(words)
            .current_dir(home)
            .env("HOME", home);
        command.env("XDG_RUNTIME_DIR", self.desk.dir()).env("WAYLAND_DISPLAY", self.desk.socket());
        command.env("XDG_CONFIG_HOME", home.join("config")).env("TROVE_DEMO", "1").env("NOTES_DEMO", "1");
        command.env("ND_APP_DATA_DIR", home.join("apps")).env("NO_AT_BRIDGE", "1");
        command.env("XDG_CURRENT_DESKTOP", "Dwerg").env("TROVE_DEFAULT_VIEW", "grid");
        let log = fs::File::create(home.join("log")).unwrap();
        let child = command.stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
        let mut window = 0;
        self.desk.until("the window is there", |report| {
            self.desk.frame();
            let new = report.windows.iter().find(|(id, ..)| !known.contains(id));
            new.map(|(id, ..)| window = *id).is_some()
        });
        self.apps.push(child);
        // It draws more once it has read its files.
        std::thread::sleep(Duration::from_secs(2));
        // The helper of NativeDesktop that would write down a crash looks for one every 10 ms, so nothing ever settles.
        Command::new("pkill").args(["-f", "nd-crash-handler"]).status().unwrap();
        self.wait(1500);
        let hold = |pressed| drop(self.desk.control(&Do::Key { code: SUPER, pressed }));
        let point = |x, y| drop(self.desk.control(&Do::Pointer { x, y }));
        let press = |code, pressed| drop(self.desk.control(&Do::Button { code, pressed }));
        let place = || self.desk.report().places.iter().find(|(id, _)| *id == window).unwrap().1;
        // The corner first, or a window at the edge of the desktop could not be pulled any larger.
        for corner in [true, false] {
            let [x, y, w, h] = place();
            let from = if corner { (x + w - 30., y + h - 30.) } else { (x + 60., y + 60.) };
            let by = if corner { (width - w, height - h) } else { (left - x, top - y) };
            let code = if corner { 0x112 } else { LEFT };
            hold(true);
            point(from.0, from.1);
            press(code, true);
            for step in 1..=10 {
                point(from.0 + by.0 * f64::from(step) / 10., from.1 + by.1 * f64::from(step) / 10.);
                self.wait(20);
            }
            press(code, false);
            hold(false);
            self.wait(400);
        }
    }

    /// The film goes to a file without loss until the set is left.
    fn roll(&mut self, name: &str) {
        self.record(name, "50", "null");
    }

    fn record(&mut self, name: &str, hz: &str, filter: &str) {
        let folder = root().join("artifacts/film");
        fs::create_dir_all(&folder).unwrap();
        let image = self.desk.capture(1);
        let size = format!("{}x{}", image.width, image.height);
        let sound = ["-y", "-loglevel", "error", "-f", "rawvideo", "-pixel_format", "rgba", "-video_size", &size];
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg.args(sound).args([
            "-framerate",
            hz,
            "-threads",
            "2",
            "-filter_threads",
            "1",
            "-i",
            "-",
            "-vf",
            filter,
            "-c:v",
            "libx264rgb",
            "-threads",
            "2",
            "-qp",
            "0",
            "-preset",
            "ultrafast",
        ]);
        self.film = Some(ffmpeg.arg(folder.join(format!("{name}.mkv"))).stdin(Stdio::piped()).spawn().unwrap());
    }

    fn cut(&mut self) {
        let mut film = self.film.take().unwrap();
        drop(film.stdin.take());
        assert!(film.wait().unwrap().success());
    }

    fn frame(&mut self) {
        if let Some(time) = self.time {
            self.tick(time + 20);
        }
        self.step(FRAME);
    }

    fn step(&mut self, by: Duration) {
        self.desk.advance(by);
        let picture = self.desk.capture(1);
        if let Some(film) = &mut self.film {
            film.stdin.as_mut().unwrap().write_all(&picture.pixels).unwrap();
        }
    }

    fn hold(&mut self, milliseconds: u64) {
        (0..milliseconds / 20).for_each(|_| self.frame());
    }

    /// The pointer goes there as a hand does it.
    fn go(&mut self, to: (f64, f64), milliseconds: u64) {
        let (from, steps) = (self.hand, milliseconds / 20);
        for step in 1..=steps {
            let part = step as f64 / steps as f64;
            let part = part * part * (3. - 2. * part);
            self.hand = (from.0 + (to.0 - from.0) * part, from.1 + (to.1 - from.1) * part);
            self.desk.control(&Do::Pointer { x: self.hand.0, y: self.hand.1 });
            self.frame();
        }
    }

    fn click(&mut self) {
        self.desk.control(&Do::Button { code: LEFT, pressed: true });
        self.hold(60);
        self.desk.control(&Do::Button { code: LEFT, pressed: false });
    }

    fn key(&mut self, code: u32, pressed: bool) {
        self.desk.control(&Do::Key { code, pressed });
    }

    fn tap(&mut self, code: u32) {
        self.key(code, true);
        self.hold(60);
        self.key(code, false);
    }

    /// Fingers on the touchpad, which move by this much in each part and lift after the last.
    fn swipe(&mut self, fingers: u32, parts: &[(f64, f64, u64)]) {
        self.desk.swipe(Swipe::Begin { fingers });
        for (x, y, milliseconds) in parts {
            let steps = milliseconds / 20;
            for step in 0..steps {
                // Its speed over the part, which is 1 on average.
                let speed = 1.5 - 6. * ((step as f64 + 0.5) / steps as f64 - 0.5).powi(2);
                self.desk.swipe(Swipe::Move { x: x * speed / steps as f64, y: y * speed / steps as f64 });
                self.frame();
            }
        }
        self.desk.swipe(Swipe::End { cancelled: false });
    }

    /// The lock that is shipped, which takes any password, with a clock that stands still.
    fn has_lock(&self) {
        let service = "auth required pam_exec.so quiet expose_authtok /usr/bin/true\naccount required pam_permit.so\n";
        fs::write("/etc/pam.d/dwerg", service).unwrap();
        let users = fs::read_to_string("/etc/passwd").unwrap();
        let named =
            |line: &str| if line.starts_with("root:") { "root:x:0:0:Robin:/root:/bin/sh" } else { line }.to_owned();
        fs::write("/etc/passwd", users.lines().map(|line| named(line) + "\n").collect::<String>()).unwrap();
        let home = self.home.path();
        let still = home.join("still.so");
        let mut compiler = Command::new("cc");
        compiler.args(["-shared", "-fPIC", "-o"]).arg(&still).arg(root().join("tests/film/still.c"));
        assert!(compiler.status().unwrap().success());
        let of = |name: &str, folder: &str| format!("{name}={}", home.join(folder).display());
        self.desk.control(&Do::LockProgram(vec![
            "env".into(),
            format!("LD_PRELOAD={}", still.display()),
            "TZ=UTC".into(),
            "LANG=en_US.UTF-8".into(),
            of("XDG_CONFIG_HOME", "config"),
            of("XDG_DATA_HOME", "data"),
            program("dwerg-shell").display().to_string(),
            "--lock".into(),
        ]));
    }

    fn still(&mut self, name: &str) {
        let picture = self.desk.capture(1);
        let path = root().join(format!("artifacts/film/{name}.png"));
        dwerg_test::golden::write(&path, &picture).unwrap();
    }

    fn harbour(&self) -> PathBuf {
        let photos = self.desk.dir().join("trove-demo/Pictures/Harbour");
        fs::create_dir_all(&photos).unwrap();
        for name in PHOTOS {
            // A name that fits on one line.
            let file = if name == "Lighthouse" { "Light" } else { name };
            picture(&photos.join(format!("{file}.jpg")), (960, 720), |u, v| photo::paint(name, u, v));
        }
        photos
    }

    /// The three windows of the overview.
    fn furnish(&mut self) {
        let photos = self.harbour();
        let apps = PathBuf::from(std::env::var_os("FILM_APPS").unwrap());
        let at = |name: &str| apps.join(name).to_str().unwrap().to_owned();
        self.open(&at("notes"), &[], [530., 60., 720., 440.]);
        // One that has something in it.
        self.desk.control(&Do::Pointer { x: 830., y: 182. });
        for pressed in [true, false] {
            self.desk.control(&Do::Button { code: LEFT, pressed });
            self.wait(100);
        }
        self.wait(500);
        let script = root().join("tests/film/terminal.sh");
        self.open("ghostty", &["-e", script.to_str().unwrap()], [660., 440., 560., 320.]);
        self.open(&at("trove"), &[photos.to_str().unwrap()], [50., 120., 700., 500.]);
        self.desk.control(&Do::ShowPointer);
        self.desk.control(&Do::Pointer { x: self.hand.0, y: self.hand.1 });
        self.wait(1000);
    }
}
