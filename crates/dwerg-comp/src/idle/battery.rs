//! Whether the machine runs on battery, from `/sys/class/power_supply`. Asked on the worker: a driver can take its time.

use std::{fs, path::Path};

pub(crate) fn is_used() -> bool {
    #[cfg(feature = "test-control")]
    if let Some(folder) = std::env::var_os("DWERG_TEST_POWER_SUPPLY") {
        return is_used_in(Path::new(&folder));
    }
    is_used_in(Path::new("/sys/class/power_supply"))
}

fn is_used_in(dir: &Path) -> bool {
    let read = |supply: &Path, name| fs::read_to_string(supply.join(name)).unwrap_or_default().trim().to_owned();
    let supplies: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    // A mouse has one as well, and its own is none of the machine's.
    let has_battery = supplies.iter().any(|it| read(it, "type") == "Battery" && read(it, "scope") != "Device");
    has_battery && !supplies.iter().any(|it| read(it, "type") != "Battery" && read(it, "online") == "1")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    #[test]
    fn a_machine_is_on_battery_when_it_has_one_and_nothing_feeds_it() {
        let supply = |dir: &Path, name: &str, files: &[(&str, &str)]| {
            fs::create_dir(dir.join(name)).unwrap();
            files.iter().for_each(|(file, says)| fs::write(dir.join(name).join(file), format!("{says}\n")).unwrap());
        };
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_used_in(&dir.path().join("none")));
        supply(dir.path(), "hidpp_battery_0", &[("type", "Battery"), ("scope", "Device")]);
        assert!(!is_used_in(dir.path()), "it is the mouse's");
        supply(dir.path(), "BAT0", &[("type", "Battery")]);
        assert!(is_used_in(dir.path()));
        supply(dir.path(), "AC", &[("type", "Mains"), ("online", "0")]);
        assert!(is_used_in(dir.path()));
        supply(dir.path(), "ucsi", &[("type", "USB"), ("online", "1")]);
        assert!(!is_used_in(dir.path()));
    }
}
