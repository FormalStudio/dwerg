//! The programs that start with the desktop. systemd makes a unit of each file in the autostart folders, and knows nothing
//! of a delay nor of a program that is turned off, so those two are added to the units here.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::mpsc::channel,
    thread,
    time::Duration,
};

use dwerg_settings::{Startup, Startups};

use crate::{Failure, systemd::ManagerProxy};

const TARGET: &str = "dwerg-autostart.target";
const ADDED: &str = "dwerg.conf";
/// How long reading the folders may take.
const READS: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(5);

/// Starts them. Files that are new since the user's systemd was started count too.
pub async fn start(manager: &ManagerProxy<'_>) -> Result<(), Failure> {
    let units = units()?;
    take_back(&units)?;
    let startups = Startups::new(|name| std::env::var_os(name)).ok_or("there is no home folder")?;
    add(&units, &read(move |tell| startups.each(tell), READS).await);
    manager.reload().await?;
    manager.start_unit(TARGET, "replace").await?;
    Ok(())
}

/// A folder or a link of the user's can lead to a server that does not answer, so the files are read beside the rest, and
/// what is there after so long counts.
async fn read(
    each: impl FnOnce(&mut dyn FnMut(String, Option<Startup>)) + Send + 'static,
    most: Duration,
) -> Vec<Startup> {
    let (tell, told) = channel();
    let reads = thread::spawn(move || each(&mut |id, one| drop(tell.send((id, one)))));
    let mut waited = Duration::ZERO;
    while !reads.is_finished() && waited < most {
        async_io::Timer::after(STEP).await;
        waited += STEP;
    }
    if !reads.is_finished() {
        tracing::warn!("not all of the autostart files were read in {most:?}, so some may start that are off");
    }
    told.try_iter().collect::<BTreeMap<_, _>>().into_values().flatten().collect()
}

/// Adds to their units what they need.
fn add(units: &Path, all: &[Startup]) {
    for (unit, text) in all.iter().filter_map(|one| Some((unit(&one.id), added(one)?))) {
        let folder = units.join(format!("{unit}.d"));
        // systemd has no unit either for a name that is too long.
        if let Err(error) = fs::create_dir_all(&folder).and_then(|()| fs::write(folder.join(ADDED), text)) {
            tracing::warn!("{unit} starts as if it were on and without its delay: {error}");
        }
    }
}

/// Another desktop has its own way with them.
pub async fn forget(manager: &ManagerProxy<'_>) -> Result<(), Failure> {
    if take_back(&units()?)? {
        manager.reload().await?;
    }
    Ok(())
}

/// Where units are until the user's last login ends.
fn units() -> Result<PathBuf, Failure> {
    Ok(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or("there is no XDG_RUNTIME_DIR")?).join("systemd/user"))
}

/// Whether there was anything of this program's.
fn take_back(units: &Path) -> io::Result<bool> {
    let folders = match fs::read_dir(units) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        folders => folders?,
    };
    let mut any = false;
    for folder in folders {
        let folder = folder?;
        if folder.file_name().to_string_lossy().ends_with("@autostart.service.d")
            && fs::remove_file(folder.path().join(ADDED)).is_ok()
        {
            any = true;
            // It stays when somebody else has a file in it.
            fs::remove_dir(folder.path()).ok();
        }
    }
    Ok(any)
}

/// What the unit of a program needs beside what systemd makes of its file.
fn added(startup: &Startup) -> Option<String> {
    if !startup.on {
        return Some("[Unit]\nConditionPathExists=!/\n".into());
    }
    // It counts as starting for that long, which has no end here.
    let delay = startup.delay;
    (delay > 0).then(|| format!("[Service]\nTimeoutStartSec=infinity\nExecStartPre=/usr/bin/sleep {delay}\n"))
}

/// The name systemd gives the unit of a file.
fn unit(id: &str) -> String {
    let mut name = String::from("app-");
    for (n, byte) in id.bytes().enumerate() {
        match byte {
            b'/' => name.push('-'),
            b'.' if n > 0 => name.push('.'),
            b':' | b'_' => name.push(byte.into()),
            _ if byte.is_ascii_alphanumeric() => name.push(byte.into()),
            _ => name.push_str(&format!("\\x{byte:02x}")),
        }
    }
    name + "@autostart.service"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_has_the_name_that_systemd_gives_it() {
        assert_eq!(unit("org.example.Mail"), "app-org.example.Mail@autostart.service");
        assert_eq!(unit("at-spi dbus"), r"app-at\x2dspi\x20dbus@autostart.service");
    }

    #[test]
    fn one_that_is_off_or_late_is_so_beside_one_that_cannot_be() {
        let one = |id: &str, delay, on| Startup { id: id.into(), name: id.into(), command: id.into(), delay, on };
        let dir = tempfile::tempdir().unwrap();
        add(
            dir.path(),
            &[one(&"ж".repeat(30), 3, true), one("off", 0, false), one("late", 3, true), one("a", 0, true)],
        );
        let added = |id: &str| fs::read_to_string(dir.path().join(format!("app-{id}@autostart.service.d")).join(ADDED));
        assert!(added("off").unwrap().contains("ConditionPathExists=!/\n"));
        let late = added("late").unwrap();
        assert!(
            late.contains("ExecStartPre=/usr/bin/sleep 3\n") && late.contains("TimeoutStartSec=infinity\n"),
            "{late}"
        );
        assert!(added("a").is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_file_that_does_not_end_costs_only_what_comes_after_it() {
        let startups = async_io::block_on(read(
            |tell| {
                let one =
                    |id: &str| Startup { id: id.into(), name: id.into(), command: id.into(), delay: 0, on: false };
                tell("off".into(), Some(one("off")));
                tell("gone".into(), Some(one("gone")));
                tell("gone".into(), None);
                thread::sleep(Duration::from_secs(1000));
            },
            Duration::from_millis(200),
        ));
        assert_eq!(startups.iter().map(|one| &*one.id).collect::<Vec<_>>(), ["off"]);
    }

    #[test]
    fn only_what_was_added_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str| dir.path().join(name);
        for (folder, file) in
            [("a@autostart.service.d", ADDED), ("b@autostart.service.d", ADDED), ("c.service.d", ADDED)]
        {
            fs::create_dir_all(of(folder)).unwrap();
            fs::write(of(folder).join(file), "").unwrap();
        }
        fs::write(of("b@autostart.service.d/mine.conf"), "").unwrap();
        assert!(take_back(dir.path()).unwrap());
        assert!(!take_back(dir.path()).unwrap());
        assert!(!of("a@autostart.service.d").exists() && of("c.service.d").join(ADDED).exists());
        assert!(of("b@autostart.service.d/mine.conf").exists());
        assert!(!take_back(&of("nowhere")).unwrap());
    }
}
