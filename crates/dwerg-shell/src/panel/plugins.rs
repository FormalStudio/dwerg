//! One watch and one set of labels for all displays. Only the sibling host sees the script as code.

mod board;
mod labels;

use std::{
    env,
    fs::File,
    io::{self, Read, Seek, Write},
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use async_io::{Async, Timer};
use dwerg_plugin_api as api;
use dwerg_ui::gpui::{App, AppContext, Context, Entity, Task};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{
        MemfdFlags, OFlags, SealFlags, fcntl_add_seals, fcntl_setfl, ftruncate,
        inotify::{CreateFlags, WatchFlags, add_watch, init},
        memfd_create,
    },
    io::Errno,
    process::{Pid, PidfdFlags, pidfd_open},
    time::Timespec,
};

pub(super) use self::labels::Labels;
pub(crate) use self::{
    board::{Agenda, Board, board, set},
    labels::symbol,
};
use super::Status;
use crate::model::{Desktop, LayoutQuestion};

type Host = fn() -> io::Result<PathBuf>;

#[derive(Default)]
pub(super) struct Broker {
    host: Option<Host>,
    watch: Option<Task<()>>,
    layout_watch: Option<Task<()>>,
    active: Option<Arc<Provider>>,
}

struct Provider {
    script: String,
    watch: Arc<Async<OwnedFd>>,
}

impl Provider {
    // Check on publication and delivery as well as dispatch. A queued file event can
    // precede the UI callback that withdraws this registration.
    fn current(&self) -> bool {
        poll(&mut [PollFd::new(&*self.watch, PollFlags::IN)], Some(&Timespec::default())) == Ok(0)
    }
}

const LAYOUT_TIME: Duration = Duration::from_millis(100);
const MAX_TREE: usize = 3500;
const MAX_REPLY: u64 = 32 * 1024;

impl Status {
    /// Start once in the desktop shell. Recovery mode does not even open the plugins directory.
    pub fn start(no_plugins: bool, cx: &mut App) -> Entity<Self> {
        Self::with_host(no_plugins, || Ok(env::current_exe()?.with_file_name("dwerg-plugin-host")), cx)
    }

    /// The test shell lives one directory below the workspace binaries.
    pub fn with_host(no_plugins: bool, host: Host, cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self::with_plugins(no_plugins, host))
    }

    fn with_plugins(no_plugins: bool, host: Host) -> Self {
        let broker = Broker { host: (!no_plugins).then_some(host), ..Broker::default() };
        Self { broker, ..Self::default() }
    }

    /// The first bar has opened the desktop connection. Only this one subscription answers questions.
    pub(crate) fn connect_plugins(&mut self, id: &str, desktop: &Entity<Desktop>, cx: &mut Context<Self>) {
        if self.broker.host.is_some() {
            let board = board(cx);
            cx.observe(&board, |status, board, cx| {
                let items = board.read(cx).views.values().filter_map(|view| view.bar.clone()).collect();
                if status.plugins.items != items {
                    status.plugins.items = items;
                    cx.notify();
                }
            })
            .detach();
            cx.subscribe(desktop, |this, desktop, question: &LayoutQuestion, cx| {
                this.answer(desktop, question, cx);
            })
            .detach();
            self.watch_plugins(id, desktop, cx);
            self.watch_labels(cx);
        }
    }

    /// Never queue a provider change behind a panel host. Each registration has its own watch.
    pub(crate) fn watch_plugins(&mut self, id: &str, desktop: &Entity<Desktop>, cx: &mut Context<Self>) {
        self.broker.layout_watch = None;
        self.provider("", None, desktop.read(cx));
        if self.broker.host.is_none() || api::check_id(id).is_err() {
            return;
        }
        let (desktop, id) = (desktop.clone(), id.to_owned());
        let worker = cx.background_executor().clone();
        self.broker.layout_watch = Some(cx.spawn(async move |status, cx| {
            let result: io::Result<()> = async {
                loop {
                    let chosen = id.clone();
                    let (watch, provider) = worker.spawn(async move { layout(&api::root()?, &chosen) }).await?;
                    if let Some(active) = provider.filter(|p| p.current()) {
                        status.update(cx, |status, cx| status.provider(&id, Some(active), desktop.read(cx))).ok();
                    }
                    let changed = watch.readable().await;
                    if status.update(cx, |status, cx| status.provider("", None, desktop.read(cx))).is_err() {
                        return Ok(());
                    }
                    changed?;
                    // Withdraw immediately, including when a quick off/on leaves identical bytes.
                    Timer::after(Duration::from_millis(40)).await;
                }
            }
            .await;
            if let Err(error) = result {
                tracing::warn!("cannot watch layout plugin: {error}");
            }
        }));
    }

    fn watch_labels(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.broker.host else { return };
        let worker = cx.background_executor().clone();
        self.broker.watch = Some(cx.spawn(async move |status, cx| {
            let result: io::Result<()> = async {
                loop {
                    let found = worker.spawn(async move { scan(&api::root()?, &host()?) }).await?;
                    let Scan { watch, label, views } = found;
                    if status
                        .update(cx, |status, cx| {
                            if *status.plugins.text != *label {
                                status.plugins.text = label.into();
                                cx.notify();
                            }
                            board(cx).update(cx, |board, cx| board.enable(views, host, cx));
                        })
                        .is_err()
                    {
                        return Ok(());
                    }
                    watch.readable().await?;
                    // Coalesce a burst of writes. Arm the next watch before reading the files.
                    Timer::after(Duration::from_millis(40)).await;
                }
            }
            .await;
            if let Err(error) = result {
                tracing::warn!("cannot watch plugins: {error}");
                status
                    .update(cx, |status, cx| {
                        status.plugins = Default::default();
                        cx.notify();
                    })
                    .ok();
            }
        }));
    }

    fn provider(&mut self, id: &str, active: Option<Arc<Provider>>, desktop: &Desktop) {
        if self.broker.active.take().is_some() {
            desktop.layout_provider("");
        }
        if active.is_some() {
            desktop.layout_provider(id);
        }
        self.broker.active = active;
    }

    fn answer(&self, desktop: Entity<Desktop>, question: &LayoutQuestion, cx: &mut Context<Self>) {
        let (&LayoutQuestion { serial, count }, started) = (question, Instant::now());
        let (Some(host), Some(provider)) = (self.broker.host, self.broker.active.clone().filter(|p| p.current()))
        else {
            return desktop.read(cx).layout_answer(serial, String::new());
        };
        let source = provider.clone();
        let reply = cx.background_executor().spawn(async move {
            let host = host()?;
            run_host(&host, &provider.script, Some(count), started)
        });
        cx.spawn(async move |status, cx| {
            let result = reply.await;
            status
                .update(cx, |status, cx| {
                    // A disabled, edited or replaced provider cannot submit a late answer.
                    if source.current()
                        && status.broker.active.as_ref().is_some_and(|active| Arc::ptr_eq(active, &source))
                    {
                        desktop.read(cx).layout_answer(serial, result.unwrap_or_default());
                    }
                })
                .ok();
        })
        .detach();
    }
}

fn watch(root: &Path) -> io::Result<(OwnedFd, WatchFlags)> {
    let fd = init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
    let flags = WatchFlags::ONLYDIR
        | WatchFlags::DONT_FOLLOW
        | WatchFlags::CLOSE_WRITE
        | WatchFlags::CREATE
        | WatchFlags::DELETE
        | WatchFlags::MOVE
        | WatchFlags::ATTRIB
        | WatchFlags::DELETE_SELF
        | WatchFlags::MOVE_SELF;
    // Before the first install even the data folder can be missing. Arm its nearest
    // existing ancestor, then descend again in case installation raced the watch.
    let mut missing = Vec::new();
    for dir in root.ancestors() {
        match add_watch(&fd, dir, flags) {
            Ok(_) => break,
            Err(Errno::NOENT) => missing.push(dir),
            Err(error) => return Err(error.into()),
        }
    }
    for dir in missing.into_iter().rev() {
        match add_watch(&fd, dir, flags) {
            Ok(_) => {}
            Err(Errno::NOENT) => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok((fd, flags))
}

type LayoutScan = (Arc<Async<OwnedFd>>, Option<Arc<Provider>>);

fn layout(root: &Path, id: &str) -> io::Result<LayoutScan> {
    api::check_id(id)?;
    let (fd, _) = watch(&root.join(id))?;
    let watch = Arc::new(Async::new(fd)?);
    let provider = api::read(root, id)
        .ok()
        .filter(|p| p.enabled && p.manifest.layout)
        .map(|p| Arc::new(Provider { watch: watch.clone(), script: p.script }));
    Ok((watch, provider))
}

struct Scan {
    watch: Async<OwnedFd>,
    label: String,
    /// Those that are on and have something else to show than a label.
    views: Vec<api::Plugin>,
}

fn scan(root: &Path, host: &Path) -> io::Result<Scan> {
    let (fd, flags) = watch(root)?;
    let (mut labels, mut views) = (Vec::new(), Vec::new());
    for id in api::list(root)? {
        // Watch incomplete and disabled entries too, so repairs and enabling are live.
        if add_watch(&fd, root.join(&id), flags).is_err() {
            continue;
        }
        let Ok(plugin) = api::read(root, &id) else { continue };
        if !plugin.enabled || plugin.manifest.layout {
            continue;
        }
        if plugin.manifest.has_view() {
            views.push(plugin);
            continue;
        }
        match run(host, &plugin.script) {
            Ok(label) if !label.trim().is_empty() => labels.push(label),
            Ok(_) => {}
            Err(error) => tracing::warn!("plugin {id} has no label: {error}"),
        }
    }
    Ok(Scan { watch: Async::new(fd)?, label: labels.join("   "), views })
}

fn run(host: &Path, script: &str) -> io::Result<String> {
    run_host(host, script, None, Instant::now())
}

/// Calls a function of the script with JSON, for JSON.
fn call(host: &Path, script: &str, name: &str, input: &str) -> io::Result<String> {
    // It has room for the largest reply, and cannot be made larger.
    let mut output = File::from(memfd_create("dwerg-plugin", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?);
    ftruncate(&output, MAX_REPLY)?;
    fcntl_add_seals(&output, SealFlags::GROW | SealFlags::SHRINK)?;
    let given = [script, input].join("\0");
    let mut command = Command::new(host);
    let command = command.args(["--call", name]).stdout(output.try_clone()?);
    finish(command, given.as_bytes(), Duration::from_secs(1), Instant::now())?;
    let mut reply = String::new();
    output.rewind()?;
    output.read_to_string(&mut reply)?;
    reply.truncate(reply.trim_end_matches('\0').len());
    Ok(reply)
}

/// Runs the host to its end, or to the deadline.
fn finish(command: &mut Command, given: &[u8], timeout: Duration, started: Instant) -> io::Result<Child> {
    // A full input pipe must never keep us from enforcing the deadline.
    let mut input = File::from(memfd_create("dwerg-plugin", MemfdFlags::CLOEXEC)?);
    input.write_all(given)?;
    input.rewind()?;
    let mut child = command.env_clear().current_dir("/").stdin(input).stderr(Stdio::null()).spawn()?;
    let ended = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).and_then(|fd| {
        let left = timeout.saturating_sub(started.elapsed());
        let limit = Timespec { tv_sec: left.as_secs() as _, tv_nsec: left.subsec_nanos().into() };
        poll(&mut [PollFd::new(&fd, PollFlags::IN)], Some(&limit))
    });
    if ended != Ok(1) {
        let _ = child.kill();
        child.wait()?;
        ended?;
        return Err(io::ErrorKind::TimedOut.into());
    }
    if !child.wait()?.success() {
        return Err(io::Error::other("host failed"));
    }
    Ok(child)
}

fn run_host(host: &Path, script: &str, count: Option<u32>, started: Instant) -> io::Result<String> {
    let (timeout, limit) = if count.is_some() { (LAYOUT_TIME, MAX_TREE) } else { (Duration::from_secs(1), 32 * 4) };
    if started.elapsed() >= timeout {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let mut command = Command::new(host);
    if let Some(count) = count {
        command.arg("--layout").arg(count.to_string());
    }
    // The entire valid reply fits even in the smallest pipe. A host blocked on
    // excess output is killed on the same deadline as a stalled script.
    let mut child = finish(command.stdout(Stdio::piped()), script.as_bytes(), timeout, started)?;
    let mut label = String::new();
    let output = child.stdout.take().ok_or_else(|| io::Error::other("missing plugin output"))?;
    fcntl_setfl(&output, OFlags::NONBLOCK)?;
    output.take((limit + 1) as u64).read_to_string(&mut label)?;
    if label.len() > limit || label.contains('\0') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if count.is_some() {
        return Ok(label);
    }
    if label.chars().count() > 32 || label.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(label)
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;

    /// Reads until nothing more changes. Another test of this process can start a program while one of the files is open
    /// for writing. The program has the file until it runs, and its end is one more change.
    fn quiet<T>(read: impl Fn() -> T, watch: impl Fn(&T) -> &Async<OwnedFd>) -> T {
        for _ in 0..20 {
            let found = read();
            let mut events = [PollFd::new(watch(&found), PollFlags::IN)];
            if poll(&mut events, Some(&Timespec { tv_sec: 0, tv_nsec: 20_000_000 })).unwrap() == 0 {
                return found;
            }
        }
        panic!("reading sets off its own watch");
    }

    #[test]
    fn recovery_never_starts_the_watcher_or_host() {
        let status = Status::with_plugins(true, || panic!("started in recovery"));
        assert!(status.plugins.is_empty());
    }

    #[test]
    fn a_first_install_and_changes_to_the_files_and_switch_reach_the_label() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        fs::create_dir(&package).unwrap();
        fs::write(package.join("manifest.toml"), "id='time'\nname='Time'\nversion='1'\n").unwrap();
        fs::write(package.join("main.js"), "morning").unwrap();
        let root = dir.path().join("dwerg/plugins");
        let labels = |expected: &str| {
            let found = quiet(|| scan(&root, Path::new("/bin/cat")).unwrap(), |found| &found.watch);
            assert_eq!(found.label, expected);
            found.watch
        };
        let changed = |watch: Async<OwnedFd>| {
            let mut events = [PollFd::new(&watch, PollFlags::IN)];
            assert_eq!(poll(&mut events, Some(&Timespec { tv_sec: 1, tv_nsec: 0 })).unwrap(), 1);
        };
        let watch = labels("");
        api::install(&root, &package).unwrap();
        changed(watch);
        let watch = labels("");
        api::set_enabled(&root, "time", true).unwrap();
        changed(watch);
        let watch = labels("morning");
        let edit = root.join("time/edit");
        fs::write(&edit, "evening").unwrap();
        fs::rename(edit, root.join("time/main.js")).unwrap();
        changed(watch);
        let watch = labels("evening");
        fs::write(root.join("time/main.js"), "night").unwrap();
        changed(watch);
        let watch = labels("night");
        api::set_enabled(&root, "time", false).unwrap();
        changed(watch);
        let watch = labels("");
        api::set_enabled(&root, "time", true).unwrap();
        changed(watch);
        let watch = labels("night");
        api::remove(&root, "time").unwrap();
        changed(watch);
        drop(labels(""));
    }

    #[test]
    fn layout_scripts_are_never_sent_to_the_panel_host() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        fs::create_dir(&package).unwrap();
        fs::write(package.join("manifest.toml"), "id='split'\nname='Split'\nversion='1'\nlayout=true").unwrap();
        fs::write(package.join("main.js"), "not a panel label").unwrap();
        let root = dir.path().join("plugins");
        api::install(&root, &package).unwrap();
        let look = |id| {
            assert!(scan(&root, Path::new("/bin/cat")).unwrap().label.is_empty());
            layout(&root, id).unwrap().1.map(|p| p.script.clone())
        };
        assert!(look("split").is_none());
        api::set_enabled(&root, "split", true).unwrap();
        assert!(look("other").is_none());
        assert_eq!(look("split").as_deref(), Some("not a panel label"));
        let current = || quiet(|| layout(&root, "split").unwrap().1.unwrap(), |active| &active.watch);
        let active = current();
        assert!(active.current());
        api::set_enabled(&root, "split", false).unwrap();
        assert!(look("split").is_none());
        api::set_enabled(&root, "split", true).unwrap();
        assert!(!active.current());
        assert!(current().current());
    }

    #[test]
    fn disabling_a_layout_invalidates_it_while_a_label_is_still_running() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        let root = dir.path().join("plugins");
        fs::create_dir(&package).unwrap();
        for (id, split) in [("split", true), ("time", false)] {
            let manifest = format!("id='{id}'\nname='{id}'\nversion='1'\nlayout={split}");
            fs::write(package.join("manifest.toml"), manifest).unwrap();
            fs::write(package.join("main.js"), "label").unwrap();
            api::install(&root, &package).unwrap();
            api::set_enabled(&root, id, true).unwrap();
        }
        let host = dir.path().join("host");
        fs::write(
            &host,
            r#"#!/bin/sh
: > "$0.started"
while [ ! -f "$0.release" ]; do sleep 0.01; done
exec /bin/cat
"#,
        )
        .unwrap();
        fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
        let (_, active) = layout(&root, "split").unwrap();
        let active = active.unwrap();
        std::thread::scope(|scope| {
            let labels = scope.spawn(|| scan(&root, &host).unwrap().label);
            let start = Instant::now();
            while !host.with_extension("started").exists() {
                assert!(start.elapsed() < Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(5));
            }
            api::set_enabled(&root, "split", false).unwrap();
            assert!(!active.current());
            assert!(layout(&root, "split").unwrap().1.is_none());
            fs::write(host.with_extension("release"), "").unwrap();
            assert_eq!(labels.join().unwrap(), "label");
        });
    }

    #[test]
    fn layout_host_only_gets_the_count_and_has_a_bounded_reply() {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("host");
        fs::write(&host, "#!/bin/sh\n[ \"$*\" = '--layout 2' ] || exit 1\nexec /bin/cat\n").unwrap();
        fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
        let call = |script: &str| run_host(&host, script, Some(2), Instant::now());
        let tree = "[0,0.7,1,2]";
        assert_eq!(call(tree).unwrap(), tree);
        assert!(call(&"a".repeat(MAX_TREE + 1)).is_err());
        assert!(call("one\0two").is_err());
        assert_eq!(
            run_host(&host, tree, Some(2), Instant::now() - LAYOUT_TIME).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn a_plugin_with_permissions_has_no_label_and_its_reply_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("package");
        fs::create_dir(&package).unwrap();
        let manifest = "id='sky'\nname='Sky'\nversion='1'\n[permissions]\nplaces=true";
        fs::write(package.join("manifest.toml"), manifest).unwrap();
        fs::write(package.join("main.js"), "not a label").unwrap();
        let root = dir.path().join("plugins");
        api::install(&root, &package).unwrap();
        let look = || scan(&root, Path::new("/bin/cat")).unwrap();
        assert!(look().views.is_empty());
        api::set_enabled(&root, "sky", true).unwrap();
        let Scan { label, views, .. } = look();
        assert!(label.is_empty());
        assert_eq!(views[0].manifest.id, "sky");

        let host = dir.path().join("host");
        let fake = |then: &str| {
            fs::write(&host, format!("#!/bin/sh\n[ \"$*\" = '--call view' ] || exit 1\n{then}\n")).unwrap();
            fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
            call(&host, "script", "view", "{}")
        };
        assert_eq!(fake("tr '\\0' '|'").unwrap(), "script|{}");
        assert!(fake("head -c 40000 /dev/zero").is_err(), "there is no room for more");
    }

    #[test]
    fn failed_oversized_and_multiline_replies_are_not_drawn() {
        let echo = Path::new("/bin/cat");
        assert_eq!(run(echo, &"🌕".repeat(32)).unwrap(), "🌕".repeat(32));
        assert!(run(echo, &"A".repeat(33)).is_err());
        assert!(run(echo, &"🌕".repeat(33)).is_err());
        assert!(run(echo, "one\ntwo").is_err());
        assert!(run(Path::new("/bin/false"), "x").is_err());
    }

    #[test]
    fn the_host_can_time_out_even_if_it_never_reads_the_script() {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("host");
        fs::write(&host, "#!/bin/sh\nexec /bin/sleep 10\n").unwrap();
        fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(run(&host, &"x".repeat(512 * 1024)).unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
