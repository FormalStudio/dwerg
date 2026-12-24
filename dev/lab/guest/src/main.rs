//! The comparison lab's hands and eyes inside the guest. Runs as root, reads one JSON command per
//! line on stdin and answers each with one JSON line. `dev/lab/lab` is the other end.

mod frames;
#[cfg(target_env = "gnu")]
mod gpu;
mod input;
mod procs;

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Nanoseconds of CLOCK_MONOTONIC, the clock the kernel stamps flips with.
pub fn clock() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: writes the one structure it is given.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

static VT: LazyLock<Option<String>> = LazyLock::new(|| std::env::var("LAB_VT").ok());

/// Whether these screens also belong to someone else.
pub fn guarded() -> bool {
    VT.is_some()
}

/// Fails when the screens and the input belong to another session than the measured one. In a virtual
/// machine there is no other, and LAB_VT is not set.
pub fn ours() -> io::Result<()> {
    match &*VT {
        Some(vt) if std::fs::read_to_string("/sys/class/tty/tty0/active")?.trim() != vt => {
            Err(io::Error::other(format!("{vt} is not on the screen, someone else is")))
        }
        _ => Ok(()),
    }
}

/// What a program has reported and when, and the bell for whoever waits for it.
type Events = Arc<(Mutex<Vec<(u64, Value)>>, Condvar)>;

/// The program whose windows the scenarios use. It reports what it sees of itself as JSON lines.
struct App {
    child: Child,
    stdin: ChildStdin,
    events: Events,
}

struct Lab {
    user: String,
    home: String,
    uid: u32,
    /// Processes of the user that were there before the session, and are not part of it.
    skip: Vec<u32>,
    input: input::Input,
    watcher: frames::Watcher,
    app: Option<App>,
    /// A virtio port that ends in a file on the VM host. Pictures go through it because QEMU's user
    /// network carries 6 MB/s.
    pictures: File,
}

/// Asks again until `f` has an answer. Used only for state the kernel and systemd do not announce.
fn poll<T>(timeout: Duration, mut f: impl FnMut() -> Option<T>) -> io::Result<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(v) = f() {
            return Ok(v);
        }
        if Instant::now() > deadline {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Lab {
    /// Hands bytes to the VM host, which knows from the returned size how many to take.
    fn send(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pictures.write_all(bytes)?;
        Ok(bytes.len())
    }

    /// A command that runs as the test user with `env` and nothing else. The root process in front of it
    /// never has a variable of that user: it starts empty, and `env -i` sets them after the switch.
    fn switch_user(&self, env: &[(String, String)], args: &[&str]) -> Command {
        let mut c = Command::new("/usr/bin/runuser");
        c.env_clear().args(["-u", &self.user, "--", "/usr/bin/env", "-i"]);
        c.args(env.iter().map(|(k, v)| format!("{k}={v}"))).args(args);
        c
    }

    /// A command as the test user, inside the session that is running.
    fn as_user(&self, args: &[&str]) -> Command {
        let run = format!("/run/user/{}", self.uid);
        let mut env: Vec<(String, String)> = [
            ("PATH", "/usr/local/bin:/usr/bin".to_string()),
            ("HOME", self.home.clone()),
            ("USER", self.user.clone()),
            ("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={run}/bus")),
            ("XDG_RUNTIME_DIR", run),
        ]
        .map(|(k, v)| (k.to_string(), v))
        .into();
        let shown = self.switch_user(&env, &["/usr/bin/systemctl", "--user", "show-environment"]).output();
        let shown = shown.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        const WANTED: [&str; 5] = ["WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "LANG"];
        let session = shown.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| WANTED.contains(k));
        env.extend(session.map(|(k, v)| (k.to_string(), v.to_string())));
        self.switch_user(&env, args)
    }

    fn session(&self) -> Option<(String, bool)> {
        let get = |args: &[&str]| {
            Command::new("/usr/bin/loginctl")
                .args(args)
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let list = get(&["list-sessions", "--json=short"])?;
        let list: Value = serde_json::from_str(&list).ok()?;
        list.as_array()?.iter().filter(|s| s["uid"] == self.uid && s["class"] == "user").find_map(|s| {
            let id = s["session"].as_str()?;
            let show = get(&["show-session", id, "-p", "LockedHint", "-p", "State", "-p", "Type"])?;
            (show.contains("Type=wayland") && show.contains("State=active"))
                .then(|| (id.to_string(), show.contains("LockedHint=yes")))
        })
    }

    fn run(&mut self, c: &Value) -> io::Result<Value> {
        let text = |k: &str| c[k].as_str().ok_or_else(|| io::Error::other(format!("{k} is missing")));
        let number = |k: &str, or: f64| c[k].as_f64().unwrap_or(or);
        let ms = |k: &str, or: u64| Duration::from_millis(c[k].as_u64().unwrap_or(or));
        let timeout = ms("timeout", 10_000);
        let at = |t: u64| Ok(json!({ "t": t }));

        match text("do")? {
            "hello" => Ok(json!({"outputs": self.watcher.outputs()?, "input": self.input.nodes(), "t": clock()})),
            "clock" => at(clock()),
            "key" => at(self.input.chord(text("keys")?)?),
            "hold" => at(self.input.hold(text("keys")?, true)?),
            "release" => at(self.input.hold(text("keys")?, false)?),
            "type" => {
                let mut first = None;
                let gap = ms("gap", 0);
                for ch in text("text")?.chars() {
                    let t = self.input.character(ch)?;
                    first.get_or_insert(t);
                    std::thread::sleep(gap);
                }
                at(first.unwrap_or_else(clock))
            }
            "point" => at(self.input.point(number("x", 0.5), number("y", 0.5))?),
            "click" => at(self.input.click()?),
            "swipe" => at(self.input.swipe(
                number("fingers", 3.0) as usize,
                number("dx", 0.0),
                number("dy", 0.0),
                c["ms"].as_u64().unwrap_or(300),
            )?),
            "settle" => {
                let (ok, flips, frames) = self.watcher.settle(
                    c["after"].as_u64().unwrap_or(0),
                    ms("quiet", 400),
                    c["floor"].as_u64().unwrap_or(0) as u32,
                    c["expect"].as_bool().unwrap_or(true),
                    timeout,
                );
                Ok(json!({"ok": ok, "frames": frames, "flips": flips, "watcher": self.watcher.error()}))
            }
            "watch" => {
                self.watcher.watch(serde_json::from_value(c["regions"].clone())?);
                at(clock())
            }
            "flips" => {
                let (flips, frames) = self.watcher.since(c["after"].as_u64().unwrap_or(0));
                Ok(json!({"flips": flips, "frames": frames, "watcher": self.watcher.error()}))
            }
            "forget" => {
                self.watcher.forget();
                Ok(json!({}))
            }
            "shot" => {
                let p = self.watcher.picture(number("output", 0.0) as usize)?;
                Ok(json!({"size": self.send(&p.png()?)?}))
            }
            "record" => {
                self.watcher.record();
                Ok(json!({}))
            }
            "recorded" => {
                let mut frames = Vec::new();
                for (t, output, picture) in self.watcher.recorded() {
                    frames.push(json!({"t": t, "output": output, "size": self.send(&picture.png()?)?}));
                }
                Ok(json!({ "frames": frames }))
            }
            "wait-input" => {
                let (uid, nodes) = (self.uid, self.input.nodes());
                let user = text("who")? == "user";
                // The greeter's account is made up by GDM on each boot, so it is whoever is left.
                poll(timeout, || {
                    procs::has_open(&nodes, |u| if user { u == uid } else { u != 0 && u != uid }).then_some(())
                })?;
                at(clock())
            }
            "wait-session" => {
                poll(timeout, || {
                    self.session()?;
                    let mut c = self.as_user(&["sh", "-c", "[ -S \"$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY\" ]"]);
                    c.status().ok()?.success().then_some(())
                })?;
                at(clock())
            }
            "wait-locked" => {
                let want = c["locked"].as_bool().unwrap_or(true);
                poll(timeout, || (self.session()?.1 == want).then_some(()))?;
                at(clock())
            }
            "user" => {
                let args: Vec<&str> = c["args"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let t = clock();
                let out = self.as_user(&args).output()?;
                Ok(json!({
                    "t": t, "status": out.status.code(),
                    "out": String::from_utf8_lossy(&out.stdout), "err": String::from_utf8_lossy(&out.stderr),
                }))
            }
            "app" => {
                // It ends with the session it was started in, and a VM can see more than one.
                let gone = self.app.as_mut().is_none_or(|a| !matches!(a.child.try_wait(), Ok(None)));
                if gone {
                    self.app = Some(self.start_app(text("program")?)?);
                }
                let app = self.app.as_mut().unwrap();
                let t = clock();
                writeln!(app.stdin, "{}", c["send"])?;
                at(t)
            }
            "wait-app" => {
                let app = self.app.as_ref().ok_or_else(|| io::Error::other("the test program is not running"))?;
                let after = c["after"].as_u64().unwrap_or(0);
                let want = c["event"].as_object().ok_or_else(|| io::Error::other("event is missing"))?;
                let count = c["count"].as_u64().unwrap_or(1) as usize;
                let deadline = Instant::now() + timeout;
                let mut events = app.events.0.lock().unwrap();
                loop {
                    let hits = events.iter().filter(|(t, e)| *t > after && want.iter().all(|(k, v)| e[k] == *v));
                    if let Some((t, e)) = hits.clone().nth(count - 1) {
                        return Ok(json!({"t": t, "event": e}));
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        let seen: Vec<_> = events.iter().rev().take(6).map(|(_, e)| e).collect();
                        return Err(io::Error::other(format!("no {:?}, last events {}", c["event"], json!(seen))));
                    }
                    events = app.events.1.wait_timeout(events, left).unwrap().0;
                }
            }
            "memory" => procs::memory(self.uid, &self.skip),
            "idle" => procs::idle(self.uid, &self.skip, Duration::from_secs_f64(number("seconds", 20.0))),
            other => Err(io::Error::other(format!("unknown command {other}"))),
        }
    }

    fn start_app(&self, program: &str) -> io::Result<App> {
        let mut c = self.as_user(&[program]);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let events: Events = Arc::default();
        let sink = events.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str(&line) {
                    sink.0.lock().unwrap().push((clock(), v));
                    sink.1.notify_all();
                }
            }
        });
        Ok(App { child, stdin, events })
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn main() -> io::Result<()> {
    // On real hardware these name another user, whose earlier processes are not the session's.
    let var = |name: &str| std::env::var(name).ok();
    let user = var("LAB_USER").unwrap_or_else(|| "lab".into());
    let entry = Command::new("/usr/bin/getent").args(["passwd", &user]).output()?;
    let entry = String::from_utf8_lossy(&entry.stdout).trim().to_string();
    let entry: Vec<&str> = entry.split(':').collect();
    let [_, _, uid, _, _, home, _] = entry[..] else { return Err(io::Error::other(format!("no user {user}"))) };
    let pictures = var("LAB_PICTURES").unwrap_or_else(|| "/dev/virtio-ports/lab".into());
    ours()?;
    let mut lab = Lab {
        uid: uid.parse().map_err(io::Error::other)?,
        home: home.into(),
        user,
        skip: var("LAB_SKIP").unwrap_or_default().split(',').filter_map(|p| p.parse().ok()).collect(),
        input: input::Input::new()?,
        watcher: frames::Watcher::start()?,
        app: None,
        pictures: OpenOptions::new().write(true).open(pictures)?,
    };
    let mut out = io::stdout();
    for line in io::stdin().lines() {
        let line = line?;
        let reply = match serde_json::from_str(&line) {
            Ok(command) => lab.run(&command).unwrap_or_else(|e| json!({"error": e.to_string()})),
            Err(e) => json!({"error": e.to_string()}),
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
