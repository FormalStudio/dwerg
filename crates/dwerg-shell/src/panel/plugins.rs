//! One watch and one set of labels for all displays. Only the sibling host sees the script as code.

use std::{
    env,
    fs::File,
    io::{self, Read, Seek, Write},
    os::fd::OwnedFd,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use async_io::{Async, Timer};
use dwerg_plugin_api as api;
use dwerg_ui::gpui::{App, AppContext, Context, Entity, Task};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{
        MemfdFlags, OFlags, fcntl_setfl,
        inotify::{CreateFlags, WatchFlags, add_watch, init},
        memfd_create,
    },
    io::Errno,
    process::{Pid, PidfdFlags, pidfd_open},
    time::Timespec,
};

use super::Status;

impl Status {
    /// Start once in the desktop shell. Recovery mode does not even open the plugins directory.
    pub fn start(no_plugins: bool, cx: &mut App) -> Entity<Self> {
        Self::with_host(no_plugins, || Ok(env::current_exe()?.with_file_name("dwerg-plugin-host")), cx)
    }

    /// The test shell lives one directory below the workspace binaries.
    pub fn with_host(no_plugins: bool, host: fn() -> io::Result<std::path::PathBuf>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            Self::with_plugins(no_plugins, || {
                let worker = cx.background_executor().clone();
                cx.spawn(async move |status, cx| {
                    loop {
                        let scanned = worker.spawn(async move { scan(&api::root()?, &host()?) }).await;
                        let (watch, labels) = match scanned {
                            Ok(pair) => pair,
                            Err(error) => {
                                tracing::warn!("cannot watch plugins: {error}");
                                status
                                    .update(cx, |status, cx| {
                                        status.plugins = Default::default();
                                        cx.notify();
                                    })
                                    .ok();
                                return;
                            }
                        };
                        if status
                            .update(cx, |status, cx| {
                                if *status.plugins != *labels {
                                    status.plugins = labels.into();
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                        if let Err(error) = watch.readable().await {
                            tracing::warn!("lost the plugin watch: {error}");
                            return;
                        }
                        // Coalesce a burst of writes or a package replacement. The next scan arms a new
                        // watch before reading, so changes during evaluation are also delivered.
                        Timer::after(Duration::from_millis(40)).await;
                    }
                })
            })
        })
    }

    fn with_plugins(no_plugins: bool, start: impl FnOnce() -> Task<()>) -> Self {
        Self { _watch: (!no_plugins).then(start), ..Self::default() }
    }
}

fn scan(root: &Path, host: &Path) -> io::Result<(Async<OwnedFd>, String)> {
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
            Err(Errno::NOENT) => return Ok((Async::new(fd)?, String::new())),
            Err(error) => return Err(error.into()),
        }
    }
    let mut labels = Vec::new();
    for id in api::list(root)? {
        // Watch incomplete and disabled entries too, so repairs and enabling are live.
        if add_watch(&fd, root.join(&id), flags).is_err() {
            continue;
        }
        let Ok(plugin) = api::read(root, &id) else { continue };
        if !plugin.enabled {
            continue;
        }
        match run(host, &plugin.script) {
            Ok(label) if !label.trim().is_empty() => labels.push(label),
            Ok(_) => {}
            Err(error) => tracing::warn!("plugin {id} has no label: {error}"),
        }
    }
    Ok((Async::new(fd)?, labels.join("   ")))
}

fn run(host: &Path, script: &str) -> io::Result<String> {
    // A full input pipe must never keep us from enforcing the deadline.
    let mut input = File::from(memfd_create("dwerg-plugin", MemfdFlags::CLOEXEC)?);
    input.write_all(script.as_bytes())?;
    input.rewind()?;
    let mut child = Command::new(host)
        .env_clear()
        .current_dir("/")
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    // The entire valid reply fits even in the smallest pipe. A host blocked on
    // excess output is killed on the same deadline as a stalled script.
    let ended = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).and_then(|fd| {
        let limit = Timespec { tv_sec: 1, tv_nsec: 0 };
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
    let mut label = String::new();
    let output = child.stdout.take().ok_or_else(|| io::Error::other("missing plugin output"))?;
    fcntl_setfl(&output, OFlags::NONBLOCK)?;
    output.take(32 * 4 + 1).read_to_string(&mut label)?;
    if label.chars().count() > 32 || label.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(label)
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;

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
            let (watch, label) = scan(&root, Path::new("/bin/cat")).unwrap();
            assert_eq!(label, expected);
            let mut events = [PollFd::new(&watch, PollFlags::IN)];
            assert_eq!(poll(&mut events, Some(&Timespec::default())).unwrap(), 0);
            watch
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
