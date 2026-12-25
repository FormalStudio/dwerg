//! Sound against a PipeWire of the test's own, with devices that nobody hears.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    cell::RefCell,
    os::unix::fs::symlink,
    path::Path,
    process::{Child, Command as Program, Stdio},
    time::{Duration, Instant},
};

use async_io::Timer;
use dwerg_services::audio::{Audio, Event, Level, Sound, Way, Wish, socket};

const DEVICES: &str = include_str!("devices.conf");

struct Server(Child);

impl Server {
    fn start(folder: &Path) -> Self {
        let file = folder.join("devices.conf");
        std::fs::write(&file, DEVICES).unwrap();
        let mut program = Program::new("pipewire");
        program.arg("-c").arg(file).stdin(Stdio::null());
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let child = program.spawn().unwrap();
        Self(child)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// The only test of this process that sets variables, before it has another thread.
fn own_folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment at the same time.
    unsafe {
        for name in ["PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            std::env::remove_var(name);
        }
        std::env::set_var("XDG_RUNTIME_DIR", folder.path());
    }
    folder
}

/// How many threads this process has.
fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}

/// Waits until something is so of what is known.
async fn until(sound: &RefCell<Sound>, what: &str, so: impl Fn(&Sound) -> bool) {
    let begin = Instant::now();
    while !so(&sound.borrow()) {
        assert!(begin.elapsed() < Duration::from_secs(20), "{what}");
        Timer::after(Duration::from_millis(5)).await;
    }
}

/// What PipeWire itself says, after the time in which only what was asked for counts.
fn told(sound: &Sound, way: Way) -> Option<Level> {
    sound.device(way, Instant::now() + Duration::from_secs(60)).map(|device| device.level)
}

fn close(level: Option<Level>, volume: f64, muted: bool) -> bool {
    level.is_some_and(|level| (level.volume - volume).abs() < 0.002 && level.muted == muted)
}

#[test]
fn the_devices_come_and_go_with_pipewire_and_do_what_they_are_told() {
    let folder = own_folder();
    let socket = socket(|name| std::env::var_os(name)).unwrap();
    let (audio, sound) = (Audio::default(), RefCell::new(Sound::default()));
    async_io::block_on(async {
        let follows = audio.follow(&socket, |event| sound.borrow_mut().hear(event));
        let test = async {
            // Nobody listens at a name that is left over.
            symlink("nowhere", folder.path().join("something")).unwrap();
            Timer::after(Duration::from_millis(100)).await;
            assert_eq!(sound.borrow().device(Way::Out, Instant::now()), None);

            let alone = threads();
            let server = Server::start(folder.path());
            until(&sound, "the devices are there", |sound| {
                told(sound, Way::Out).is_some() && told(sound, Way::In).is_some()
            })
            .await;
            let now = Instant::now();
            let device = sound.borrow().device(Way::Out, now).unwrap();
            assert_eq!((&*device.name, device.is_one_of_many), ("Speakers", true));
            let device = sound.borrow().device(Way::In, now).unwrap();
            assert_eq!((&*device.name, device.is_one_of_many), ("Microphone", false));

            // A key that is held: every step counts, whatever has come back until then.
            for _ in 0..10 {
                let (_, commands) = sound.borrow_mut().change(Way::Out, Wish::Step(-0.06), 1., Instant::now()).unwrap();
                commands.into_iter().for_each(|command| audio.send(command));
                Timer::after(Duration::from_millis(3)).await;
            }
            until(&sound, "ten steps down", |sound| close(told(sound, Way::Out), 0.4, false)).await;

            for way in [Way::Out, Way::In] {
                let (_, commands) = sound.borrow_mut().change(way, Wish::Mute, 1., Instant::now()).unwrap();
                commands.into_iter().for_each(|command| audio.send(command));
            }
            until(&sound, "both are muted", |sound| {
                close(told(sound, Way::Out), 0.4, true) && close(told(sound, Way::In), 1., true)
            })
            .await;

            drop(server);
            until(&sound, "it is gone", |sound| told(sound, Way::Out).is_none()).await;
            // What is left of the connection would ask for a server every two seconds.
            until(&sound, "its thread has ended", |_| threads() == alone).await;
            let _server = Server::start(folder.path());
            until(&sound, "it is back", |sound| told(sound, Way::Out).is_some()).await;
        };
        beside(follows, test).await;
    });
}

/// Runs both until the second one ends. The first one does not.
async fn beside<T, E: std::fmt::Debug>(first: impl Future<Output = Result<T, E>>, second: impl Future<Output = ()>) {
    let (mut first, mut second) = (std::pin::pin!(first), std::pin::pin!(second));
    std::future::poll_fn(|context| {
        if let std::task::Poll::Ready(Err(error)) = first.as_mut().poll(context) {
            panic!("it does not wait for PipeWire any more: {error:?}");
        }
        second.as_mut().poll(context)
    })
    .await;
}

#[test]
fn it_sleeps_while_there_is_no_pipewire() {
    let _folder = own_folder();
    let socket = socket(|name| std::env::var_os(name)).unwrap();
    let audio = Audio::default();
    let polled = RefCell::new(0);
    async_io::block_on(async {
        let mut follows = Box::pin(audio.follow(&socket, |_: Event| {}));
        let counted = std::future::poll_fn(|context| {
            *polled.borrow_mut() += 1;
            follows.as_mut().poll(context)
        });
        beside(counted, async {
            Timer::after(Duration::from_secs(5)).await;
        })
        .await;
    });
    assert!(*polled.borrow() <= 2, "it woke up {} times", polled.borrow());
}

/// PipeWire's own names, as `pw-cli` goes by them.
#[test]
fn the_socket_is_where_pipewire_has_it() {
    let at = |variables: &[(&str, &str)]| {
        let of = |name: &str| variables.iter().find(|(known, _)| *known == name).map(|(_, value)| value.into());
        socket(of).map(|path| path.display().to_string())
    };
    let runtime = ("XDG_RUNTIME_DIR", "/run/user/1000");
    assert_eq!(at(&[]), None);
    assert_eq!(at(&[runtime]).as_deref(), Some("/run/user/1000/pipewire-0"));
    assert_eq!(at(&[runtime, ("PIPEWIRE_REMOTE", "")]).as_deref(), Some("/run/user/1000/pipewire-0"));
    assert_eq!(at(&[runtime, ("PIPEWIRE_RUNTIME_DIR", "/run/pw")]).as_deref(), Some("/run/pw/pipewire-0"));
    assert_eq!(at(&[runtime, ("PIPEWIRE_REMOTE", "other")]).as_deref(), Some("/run/user/1000/other"));
    assert_eq!(at(&[("PIPEWIRE_REMOTE", "/run/pw/x")]).as_deref(), Some("/run/pw/x"));
}
