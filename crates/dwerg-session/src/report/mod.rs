//! `dwerg-session report`: how the desktop does on this machine, as a text for whoever is to look into it. It has only what is
//! named here, and nothing that says who the user is or what they do: no name of a window, an app, a file or the machine.

mod compositor;
mod gpus;

use std::{fmt::Write as _, fs, path::Path, time::Duration};

use zbus::Connection;

use crate::{
    Failure,
    systemd::{ManagerProxy, ServiceProxy},
};

const COMPOSITOR: &str = "dwerg.service";
const SHELL: &str = "dwerg-shell";
/// From here on a processor core that wakes up can make a frame late (`docs/GAMES.md`).
const DEEP: u32 = 100;
/// The same for a package of this state, which its build says.
const VERSION: &str = match option_env!("DWERG_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// How long the compositor has to be there, and to write its part.
const ANSWERS: Duration = Duration::from_secs(3);

/// What the compositor wrote, with its number.
struct Running {
    pid: u32,
    /// Or why there is nothing.
    said: Result<compositor::Said, &'static str>,
}

pub fn report() -> Result<String, Failure> {
    let mut text = format!("Dwerg {VERSION}\n");
    machine(&mut text, Path::new("/"))?;
    let running = match async_io::block_on(ask()) {
        Ok(running) => running,
        Err(error) => {
            // It can have names of files in it.
            tracing::warn!("the session cannot be asked: {error}");
            writeln!(text, "The session cannot be asked.")?;
            None
        }
    };
    let shell = running.as_ref().and_then(|running| child(running.pid, SHELL));
    gpus(&mut text, running.as_ref().map(|running| running.pid), shell)?;
    let Some(running) = running else {
        writeln!(text, "\nDwerg does not run as a session of this user.")?;
        return Ok(text);
    };
    writeln!(text, "\nMemory")?;
    for (name, pid) in [("compositor", Some(running.pid)), ("shell", shell)] {
        match pid.and_then(resident) {
            Some(memory) => writeln!(text, "  {name}: {memory}")?,
            None => writeln!(text, "  {name}: it does not run")?,
        }
    }
    match running.said {
        Ok(said) => said.write(&mut text)?,
        Err(why) => writeln!(text, "\n{why}")?,
    }
    Ok(text)
}

/// Has the compositor write its part, if there is one.
async fn ask() -> Result<Option<Running>, Failure> {
    let bus = Connection::session().await?;
    let manager = ManagerProxy::new(&bus).await?;
    let unit = manager.load_unit(COMPOSITOR).await?;
    let pid = ServiceProxy::builder(&bus).path(unit)?.build().await?.main_pid().await?;
    if pid == 0 {
        return Ok(None);
    }
    // Before that the signal can still end what systemd starts it with.
    let is_there =
        async || manager.list_units_by_patterns(&["active"], &[COMPOSITOR]).await.is_ok_and(|all| !all.is_empty());
    if !within(is_there).await {
        return Ok(Some(Running { pid, said: Err("The compositor is still starting.") }));
    }
    let file = compositor::file()?;
    let written = || fs::metadata(&file).and_then(|file| file.modified()).ok();
    let before = written();
    manager.kill_unit(COMPOSITOR, "main", compositor::TELL).await?;
    if !within(async || written() != before).await {
        return Ok(Some(Running { pid, said: Err("The compositor did not say anything of its displays.") }));
    }
    Ok(Some(Running { pid, said: Ok(serde_json::from_slice(&fs::read(&file)?)?) }))
}

/// Whether it is so before the time is up.
async fn within(mut is_so: impl AsyncFnMut() -> bool) -> bool {
    const STEP: Duration = Duration::from_millis(20);
    let mut waited = Duration::ZERO;
    while !is_so().await {
        if waited >= ANSWERS {
            return false;
        }
        async_io::Timer::after(STEP).await;
        waited += STEP;
    }
    true
}

/// The kernel's number. What a builder has put after it can be a name.
fn number(release: &str) -> &str {
    release.split(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or_default().trim_end_matches('.')
}

fn machine(text: &mut String, root: &Path) -> Result<(), Failure> {
    let read = |file: &str| fs::read_to_string(root.join(file)).unwrap_or_default().trim().to_owned();
    writeln!(text, "Linux {} on {}", number(&read("proc/sys/kernel/osrelease")), std::env::consts::ARCH)?;
    if let Some(line) = governor(&root.join("sys/devices/system/cpu")) {
        writeln!(text, "{line}")?;
    }
    Ok(())
}

/// Names the governor where it can let a core sleep too deeply, and changes nothing.
fn governor(cpu: &Path) -> Option<String> {
    let name = fs::read_to_string(cpu.join("cpuidle/current_governor")).ok()?;
    let states = fs::read_dir(cpu.join("cpu0/cpuidle")).ok()?.flatten();
    let latency = |state: fs::DirEntry| fs::read_to_string(state.path().join("latency")).ok()?.trim().parse().ok();
    let slowest: u32 = states.filter_map(latency).max()?;
    let name = name.trim();
    (slowest > DEEP).then(|| {
        let more = if name == "menu" { ", which can make games stutter: see docs/GAMES.md" } else { "" };
        format!("Idle governor: {name}{more} (the deepest sleep takes {slowest} µs to leave)")
    })
}

fn gpus(text: &mut String, compositor: Option<u32>, shell: Option<u32>) -> Result<(), Failure> {
    let cards = gpus::cards(Path::new("/sys/class/drm")).unwrap_or_default();
    writeln!(text, "\nGPUs")?;
    for card in &cards {
        let state = if card.state.is_empty() { "unknown" } else { &card.state };
        writeln!(text, "  {}: {}, {state}", card.name, card.driver)?;
        for (name, pid) in [("compositor", compositor), ("shell", shell)] {
            let files = pid.map(|pid| gpus::files(Path::new(&format!("/proc/{pid}")))).unwrap_or_default();
            for (kind, bytes) in card.memory(&gpus::memory(&files)) {
                writeln!(text, "    {name}: {:.1} MiB {kind}", mebibytes(bytes))?;
            }
            if card.is_silent(&files) {
                writeln!(text, "    {name}: this driver does not tell its memory")?;
            }
        }
    }
    Ok(())
}

fn mebibytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1 << 20)
}

/// The process that another one started with this name.
fn child(parent: u32, name: &str) -> Option<u32> {
    let numbers = fs::read_dir("/proc").ok()?.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok());
    numbers.into_iter().find(|pid: &u32| {
        let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        field(&status, "Name") == Some(name) && field(&status, "PPid") == Some(&parent.to_string())
    })
}

fn field<'a>(status: &'a str, name: &str) -> Option<&'a str> {
    status.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':')).map(str::trim)
}

fn resident(pid: u32) -> Option<String> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let of = |name| field(&status, name)?.strip_suffix(" kB")?.parse().ok().map(|kib: u64| mebibytes(kib << 10));
    Some(format!("{:.0} MiB resident, {:.0} MiB of it its own", of("VmRSS")?, of("RssAnon")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_the_kernel_only_the_number_is_told() {
        assert_eq!(
            ["7.4.0-3-aarch64-ARCH", "7.3.11+deb14", "7.5.0", "6.12.SECRET", ""].map(number),
            ["7.4.0", "7.3.11", "7.5.0", "6.12", ""]
        );
    }

    #[test]
    fn a_governor_is_named_where_a_core_can_sleep_deeply() {
        let of = |governor: &str, latencies: &[u32]| {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("cpuidle")).unwrap();
            fs::write(dir.path().join("cpuidle/current_governor"), format!("{governor}\n")).unwrap();
            for (n, latency) in latencies.iter().enumerate() {
                let state = dir.path().join(format!("cpu0/cpuidle/state{n}"));
                fs::create_dir_all(&state).unwrap();
                fs::write(state.join("latency"), format!("{latency}\n")).unwrap();
            }
            super::governor(dir.path())
        };
        assert_eq!(of("menu", &[0, 1, 100]), None);
        assert!(of("menu", &[0, 1048, 127]).unwrap().contains("menu, which can make games stutter"));
        assert_eq!(of("teo", &[0, 127]).unwrap(), "Idle governor: teo (the deepest sleep takes 127 µs to leave)");
        assert_eq!(of("menu", &[]), None);
    }
}
