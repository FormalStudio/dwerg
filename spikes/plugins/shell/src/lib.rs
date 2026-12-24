//! The shell's half: it keeps the trees, owns the requests and never waits for a plugin.

pub mod memory;

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use proto::{Event, FromRunner, HostCall, Kind, MAX_CALLS, MAX_FRAME, MAX_NODES, Node, ToRunner, apply, encode};

/// Processor time a runner may spend on one event before it is killed. Ten times what the runner
/// allows itself, so this only catches what the runner cannot interrupt.
const PATIENCE: Duration = Duration::from_secs(1);
/// Wall time, for a runner that waits for something that never comes.
const LAST_RESORT: Duration = Duration::from_secs(10);
const MAX_QUEUE: usize = 32;
const NATIVE_MEMORY: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub name: &'static str,
    pub runner: &'static str,
    pub plugin: &'static str,
    pub target: Option<&'static str>,
}

const fn candidate(name: &'static str, runner: &'static str, plugin: &'static str) -> Candidate {
    Candidate { name, runner, plugin, target: None }
}

pub const CANDIDATES: [Candidate; 8] = [
    candidate("JS, QuickJS", "runner-quickjs", "indicator.js"),
    candidate("Rust, Wasmtime, compiled ahead", "runner-wasmtime", "indicator.cwasm"),
    Candidate {
        target: Some("pulley64"),
        ..candidate("Rust, Wasmtime, Pulley interpreter", "runner-wasmtime", "indicator.pulley")
    },
    candidate("Rust, Wasmtime, compiled at load", "runner-wasmtime-jit", "indicator.wasm"),
    candidate("Rust, Wasmi", "runner-wasmi", "indicator.core"),
    candidate("JS in a component, Wasmtime, compiled ahead", "runner-wasmtime", "indicator-js.cwasm"),
    Candidate {
        target: Some("pulley64"),
        ..candidate("JS in a component, Pulley", "runner-wasmtime", "indicator-js.pulley")
    },
    candidate("Rust, own process", "indicator", ""),
];

pub fn out() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../out").canonicalize().expect("run build.sh first")
}

pub struct Plugin {
    pub runner: usize,
    pub tree: Node,
    pub stopped: Option<String>,
    pub granted: Vec<String>,
    pub handled: u64,
    waiting: Option<Waiting>,
    queue: VecDeque<Event>,
    timer: Option<u32>,
    replies: Vec<(u32, bool, String)>,
}

struct Waiting {
    since: Instant,
    runner_cpu: Duration,
}

pub struct Runner {
    child: Child,
    socket: UnixStream,
    inbox: Vec<u8>,
    outbox: Vec<u8>,
    alive: bool,
}

impl Runner {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    fn asked(&self) -> Waiting {
        Waiting { since: Instant::now(), runner_cpu: memory::cpu_time(self.pid()) }
    }

    fn stuck(&self, waiting: &Waiting) -> bool {
        let wall = waiting.since.elapsed();
        wall > LAST_RESORT
            || (wall > PATIENCE && memory::cpu_time(self.pid()).saturating_sub(waiting.runner_cpu) > PATIENCE)
    }
}

#[derive(Default)]
pub struct Shell {
    pub runners: Vec<Runner>,
    pub plugins: Vec<Plugin>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        for runner in &mut self.runners {
            let _ = runner.child.kill();
            let _ = runner.child.wait();
        }
    }
}

impl Shell {
    pub fn runner(&mut self, candidate: &Candidate) -> usize {
        let (ours, theirs) = UnixStream::pair().expect("socket pair");
        ours.set_nonblocking(true).expect("nonblocking");
        let mut command = Command::new(out().join("bin").join(candidate.runner));
        command.arg(out().join("plugins")).stdin(OwnedFd::from(theirs)).stderr(Stdio::null()).env_clear();
        if let Some(target) = candidate.target {
            command.env("DWERG_TARGET", target);
        }
        if candidate.plugin.is_empty() {
            // SAFETY: setrlimit is async-signal-safe and touches no memory of the parent.
            unsafe {
                command.pre_exec(|| {
                    let limit = libc::rlimit { rlim_cur: NATIVE_MEMORY, rlim_max: NATIVE_MEMORY };
                    match libc::setrlimit(libc::RLIMIT_AS, &limit) {
                        0 => Ok(()),
                        _ => Err(std::io::Error::last_os_error()),
                    }
                })
            };
        }
        let child = command.spawn().unwrap_or_else(|error| panic!("{}: {error}", candidate.runner));
        self.runners.push(Runner { child, socket: ours, inbox: Vec::new(), outbox: Vec::new(), alive: true });
        self.runners.len() - 1
    }

    pub fn load(&mut self, runner: usize, file: &str, settings: &str) -> usize {
        let id = self.plugins.len();
        self.plugins.push(Plugin {
            runner,
            tree: Node::new(Kind::Root),
            stopped: None,
            granted: vec!["org.freedesktop.DBus".into()],
            handled: 0,
            waiting: Some(self.runners[runner].asked()),
            queue: VecDeque::new(),
            timer: None,
            replies: Vec::new(),
        });
        let path = out().join("plugins").join(file).to_string_lossy().into_owned();
        self.post(runner, &ToRunner::Load { plugin: id as u32, path, settings: settings.into() });
        id
    }

    fn post(&mut self, runner: usize, message: &ToRunner) {
        self.runners[runner].outbox.extend(encode(message).expect("messages are valid json"));
    }

    /// A plugin gets its next event only after it answered the last one, so a slow plugin costs the
    /// shell a bounded queue and nothing else.
    pub fn send(&mut self, plugin: usize, event: Event) {
        let state = &mut self.plugins[plugin];
        if state.stopped.is_none() && state.queue.len() < MAX_QUEUE {
            state.queue.push_back(event);
        }
    }

    pub fn tick(&mut self, plugin: usize) {
        if let Some(id) = self.plugins[plugin].timer {
            self.send(plugin, Event::Timer { id });
        }
    }

    /// Clicks the first button or toggle of `kind`.
    pub fn click(&mut self, plugin: usize, kind: Kind) {
        let node = self.plugins[plugin].tree.find(&|node| node.kind == kind && node.action.is_some());
        let id = node.and_then(|node| node.action.clone()).expect("something to click");
        self.send(plugin, Event::Action { id });
    }

    pub fn text(&self, plugin: usize) -> &str {
        let label = self.plugins[plugin].tree.find(&|node| node.kind == Kind::Label);
        label.and_then(|node| node.text.as_deref()).unwrap_or_default()
    }

    /// One frame's work. Returns without waiting for anything.
    pub fn frame(&mut self) {
        for index in 0..self.plugins.len() {
            self.feed(index);
        }
        for index in 0..self.runners.len() {
            if let Err(reason) = self.pump(index) {
                self.kill(index, &reason);
            }
        }
        for index in 0..self.plugins.len() {
            let state = &self.plugins[index];
            if state.stopped.is_none() && state.waiting.as_ref().is_some_and(|w| self.runners[state.runner].stuck(w)) {
                self.kill(state.runner, "it stopped responding");
            }
        }
    }

    fn feed(&mut self, plugin: usize) {
        let state = &mut self.plugins[plugin];
        if state.stopped.is_some() || state.waiting.is_some() {
            return;
        }
        let event = match state.replies.pop() {
            Some((id, ok, body)) => Some(Event::Reply { id, ok, body }),
            None => state.queue.pop_front(),
        };
        if let Some(event) = event {
            let runner = state.runner;
            state.waiting = Some(self.runners[runner].asked());
            self.post(runner, &ToRunner::Event { plugin: plugin as u32, event });
        }
    }

    pub fn kill(&mut self, runner: usize, reason: &str) {
        let state = &mut self.runners[runner];
        state.alive = false;
        let _ = state.child.kill();
        let _ = state.child.wait();
        for plugin in self.plugins.iter_mut().filter(|plugin| plugin.runner == runner) {
            plugin.stopped.get_or_insert_with(|| reason.to_owned());
        }
    }

    fn pump(&mut self, index: usize) -> Result<(), String> {
        let runner = &mut self.runners[index];
        if !runner.alive {
            return Ok(());
        }
        while !runner.outbox.is_empty() {
            match runner.socket.write(&runner.outbox) {
                Ok(written) => drop(runner.outbox.drain(..written)),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Err("its process ended".into()),
            }
        }
        let mut chunk = [0; 64 * 1024];
        while runner.inbox.len() <= MAX_FRAME {
            match runner.socket.read(&mut chunk) {
                Ok(0) => return Err("its process ended".into()),
                Ok(read) => runner.inbox.extend(&chunk[..read]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return Err("its process ended".into()),
            }
        }
        while let Some(length) = self.runners[index].inbox.first_chunk::<4>() {
            let length = u32::from_le_bytes(*length) as usize;
            if length > MAX_FRAME {
                return Err("it sent an update that is too large".into());
            }
            let inbox = &mut self.runners[index].inbox;
            if inbox.len() < length + 4 {
                break;
            }
            let message = serde_json::from_slice(&inbox[4..length + 4]);
            inbox.drain(..length + 4);
            self.receive(index, message.map_err(|_| "it sent something that is not a message")?)?;
        }
        Ok(())
    }

    fn receive(&mut self, runner: usize, message: FromRunner) -> Result<(), String> {
        let (FromRunner::Done { plugin, .. } | FromRunner::Stopped { plugin, .. }) = &message;
        let owned = self.plugins.get_mut(*plugin as usize).filter(|state| state.runner == runner);
        let state = owned.ok_or("it spoke for another plugin")?;
        state.waiting = None;
        match message {
            FromRunner::Stopped { reason, .. } => state.stopped = Some(reason),
            FromRunner::Done { ops, calls, .. } => {
                state.handled += 1;
                for op in ops {
                    apply(&mut state.tree, op)?;
                }
                if state.tree.count() > MAX_NODES {
                    return Err("its interface is too large".into());
                }
                if calls.len() > MAX_CALLS {
                    return Err("it made too many requests at once".into());
                }
                for (id, call) in calls {
                    match call {
                        HostCall::Every { .. } => state.timer = Some(id),
                        HostCall::Dbus { name, member, .. } if state.granted.contains(&name) => {
                            let body = match member.as_str() {
                                "ListNames" => serde_json::to_string(&NAMES).expect("names are valid json"),
                                _ => "null".into(),
                            };
                            state.replies.push((id, true, body));
                        }
                        HostCall::Dbus { name, .. } => {
                            state.replies.push((id, false, format!("{name} is not in the manifest")));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Has something for the plugin that the next frame will send.
    fn ready(&self, plugin: usize) -> bool {
        self.plugins[plugin].waiting.is_none() && !self.settled(plugin)
    }

    fn settled(&self, plugin: usize) -> bool {
        let state = &self.plugins[plugin];
        state.stopped.is_some() || (state.waiting.is_none() && state.queue.is_empty() && state.replies.is_empty())
    }

    /// Runs frames until every plugin answered everything, sleeping in poll between them.
    pub fn settle(&mut self) {
        loop {
            self.frame();
            if (0..self.plugins.len()).all(|plugin| self.settled(plugin)) {
                return;
            }
            if !(0..self.plugins.len()).any(|plugin| self.ready(plugin)) {
                self.wait(Duration::from_millis(100));
            }
        }
    }

    pub fn wait(&self, limit: Duration) {
        let mut sockets: Vec<libc::pollfd> = self
            .runners
            .iter()
            .filter(|runner| runner.alive)
            .map(|runner| libc::pollfd { fd: runner.socket.as_raw_fd(), events: libc::POLLIN, revents: 0 })
            .collect();
        // SAFETY: the pointer and length describe `sockets`, which outlives the call.
        unsafe { libc::poll(sockets.as_mut_ptr(), sockets.len() as libc::nfds_t, limit.as_millis() as i32) };
    }
}

const NAMES: [&str; 12] = [
    "org.freedesktop.DBus",
    "org.freedesktop.Notifications",
    "org.freedesktop.portal.Desktop",
    "org.freedesktop.portal.Documents",
    "org.freedesktop.secrets",
    "org.freedesktop.systemd1",
    "org.mpris.MediaPlayer2.firefox.instance_1_84",
    "org.mpris.MediaPlayer2.kopuz",
    "org.pulseaudio.Server",
    "org.a11y.Bus",
    "org.dwerg.Compositor",
    "org.dwerg.Shell",
];

/// Processor time of this thread.
pub fn cpu_time() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a valid timespec to write to.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}
