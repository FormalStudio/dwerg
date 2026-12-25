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
/// How long the compositor has to write its part.
const ANSWERS: Duration = Duration::from_secs(3);

/// What the compositor wrote, with its number.
struct Running {
    pid: u32,
    said: Option<compositor::Said>,
}

pub fn report() -> Result<String, Failure> {
    let mut text = format!("Dwerg {}\n", env!("CARGO_PKG_VERSION"));
    machine(&mut text, Path::new("/"))?;
    let running = match async_io::block_on(ask()) {
        Ok(running) => running,
        Err(error) => {
            writeln!(text, "The session cannot be asked: {error}")?;
            None
        }
    };
    let shell = running.as_ref().and_then(|running| child(running.pid, SHELL));
    gpus(&mut text, running.as_ref(), shell)?;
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
        Some(said) => said.write(&mut text)?,
        None => writeln!(text, "\nThe compositor did not say anything of its displays.")?,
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
    let file = compositor::file()?;
    let written = || fs::metadata(&file).and_then(|file| file.modified()).ok();
    let before = written();
    manager.kill_unit(COMPOSITOR, "main", compositor::TELL).await?;
    let mut waited = Duration::ZERO;
    while written() == before {
        if waited >= ANSWERS {
            return Ok(Some(Running { pid, said: None }));
        }
        let step = Duration::from_millis(20);
        async_io::Timer::after(step).await;
        waited += step;
    }
    Ok(Some(Running { pid, said: Some(serde_json::from_slice(&fs::read(&file)?)?) }))
}

fn machine(text: &mut String, root: &Path) -> Result<(), Failure> {
    let read = |file: &str| fs::read_to_string(root.join(file)).unwrap_or_default().trim().to_owned();
    writeln!(text, "Linux {} on {}", read("proc/sys/kernel/osrelease"), std::env::consts::ARCH)?;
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

fn gpus(text: &mut String, running: Option<&Running>, shell: Option<u32>) -> Result<(), Failure> {
    let cards = gpus::cards(Path::new("/sys/class/drm")).unwrap_or_default();
    writeln!(text, "\nGPUs")?;
    for card in &cards {
        let state = if card.state.is_empty() { "unknown" } else { &card.state };
        writeln!(text, "  {}: {}, {state}", card.name, card.driver)?;
        let compositor = running.and_then(|running| running.said.as_ref()).map(|said| said.gpu_files.clone());
        let shell = shell.map(|pid| gpus::files(Path::new(&format!("/proc/{pid}"))));
        for (name, files) in [("compositor", compositor), ("shell", shell)] {
            let address = card.address.clone().unwrap_or_default();
            let of_card = |(driver, on, _): &(String, String, String)| *driver == card.driver && *on == address;
            for ((_, _, kind), bytes) in gpus::memory(files.unwrap_or_default()).iter().filter(|(key, _)| of_card(key))
            {
                writeln!(text, "    {name}: {:.1} MiB {kind}", mebibytes(*bytes))?;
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
