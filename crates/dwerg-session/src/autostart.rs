//! The programs that start with the desktop. systemd makes a unit of each file in the autostart folders, and knows nothing
//! of a delay nor of a program that is turned off, so those two are added to the units here.

use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use dwerg_settings::{Startup, Startups};

use crate::{Failure, systemd::ManagerProxy};

const TARGET: &str = "dwerg-autostart.target";
const ADDED: &str = "dwerg.conf";

/// Starts them. Files that are new since the user's systemd was started count too.
pub async fn start(manager: &ManagerProxy<'_>) -> Result<(), Failure> {
    let units = units()?;
    take_back(&units)?;
    let all = Startups::new(|name| std::env::var_os(name)).ok_or("there is no home folder")?.all()?;
    for (unit, text) in all.iter().filter_map(|one| Some((unit(&one.id), added(one)?))) {
        let folder = units.join(format!("{unit}.d"));
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(ADDED), text)?;
    }
    manager.reload().await?;
    manager.start_unit(TARGET, "replace").await?;
    Ok(())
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
