//! Blocking DDC/CI requests for the worker that owns a monitor's brightness queue.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// A monitor as it was when the user requested a brightness change. A connector name and even its
/// I²C bus can be reused by the next monitor on the same cable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    root: PathBuf,
    program: PathBuf,
    connector: String,
    card: u32,
    bus: u32,
    edid: Vec<u8>,
}

impl Monitor {
    /// Resolve a DRM connector such as DP-2 only when exactly one card has it connected.
    pub fn find(connector: &str) -> Option<Self> {
        Self::find_in(connector, Path::new("/sys/class/drm"), Path::new("ddcutil"))
    }

    /// As [find](Self::find), with an explicit DRM class directory and ddcutil executable.
    pub fn find_in(connector: &str, root: &Path, program: &Path) -> Option<Self> {
        let mut found = None;
        for entry in fs::read_dir(root).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let Some((card, output)) = name.to_str()?.strip_prefix("card").and_then(|s| s.split_once('-')) else {
                continue;
            };
            if output != connector || fs::read_to_string(entry.path().join("status")).ok()?.trim() != "connected" {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some((card.parse().ok()?, entry.path()));
        }
        let (card, path) = found?;
        let link = fs::read_link(path.join("ddc")).ok()?;
        let bus = link.file_name()?.to_str()?.strip_prefix("i2c-")?.parse().ok()?;
        let edid = fs::read(path.join("edid")).ok()?;
        if edid.is_empty() {
            return None;
        }
        Some(Self { root: root.into(), program: program.into(), connector: connector.into(), card, bus, edid })
    }

    /// Current and maximum brightness in the monitor's own units.
    pub fn read(&self) -> Option<(u32, u32)> {
        let output = self.run(&["getvcp", "10", "--brief"])?;
        String::from_utf8_lossy(&output).lines().find_map(reading)
    }

    /// Send one write. Even on success the caller must read back the value, as some monitors drop writes.
    pub fn write(&self, value: u32) -> bool {
        u16::try_from(value).is_ok() && self.run(&["setvcp", "10", &value.to_string(), "--noverify"]).is_some()
    }

    fn run(&self, args: &[&str]) -> Option<Vec<u8>> {
        let current = || Self::find_in(&self.connector, &self.root, &self.program).as_ref() == Some(self);
        if !current() {
            return None;
        }
        // A sleeping display can hang the bus. Bound each attempt, including ddcutil's own retries.
        let output = Command::new("timeout")
            .args(["--signal=KILL", "3s"])
            .arg(&self.program)
            .arg("--bus")
            .arg(self.bus.to_string())
            .args(["--skip-ddc-checks", "--disable-dynamic-sleep"])
            .args(args)
            .env("LC_ALL", "C")
            .stderr(Stdio::null())
            .output()
            .ok()?;
        (output.status.success() && current()).then_some(output.stdout)
    }
}

fn reading(line: &str) -> Option<(u32, u32)> {
    let mut fields = line.split_ascii_whitespace();
    if fields.next()? != "VCP" || fields.next()? != "10" || fields.next()? != "C" {
        return None;
    }
    let now = fields.next()?.parse::<u16>().ok()?;
    let max = fields.next()?.parse::<u16>().ok()?;
    (fields.next().is_none() && max > 0 && now <= max).then_some((now.into(), max.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn display(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("status"), "connected\n").unwrap();
        fs::write(path.join("edid"), [1, 2, 3]).unwrap();
        symlink("../../../i2c-6", path.join("ddc")).unwrap();
        path
    }

    fn utility(root: &Path) -> PathBuf {
        let program = root.join("ddcutil");
        fs::write(
            &program,
            r#"#!/bin/sh
echo "$*" >> "$0.log"
echo 'warning about an unrelated display'
echo 'VCP 10 C   50  200'
test ! -f "$0.fail"
"#,
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[test]
    fn one_write_then_a_separate_read_on_the_connected_bus() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let program = utility(root);
        display(root, "card1-DP-2");
        display(root, "card1-eDP-2");
        let monitor = Monitor::find_in("DP-2", root, &program).unwrap();
        assert!(monitor.write(50));
        assert_eq!(monitor.read(), Some((50, 200)));
        assert_eq!(
            fs::read_to_string(root.join("ddcutil.log")).unwrap(),
            "--bus 6 --skip-ddc-checks --disable-dynamic-sleep setvcp 10 50 --noverify\n\
             --bus 6 --skip-ddc-checks --disable-dynamic-sleep getvcp 10 --brief\n"
        );
        fs::write(root.join("ddcutil.fail"), "").unwrap();
        assert_eq!(monitor.read(), None);
        assert!(!monitor.write(50));
    }

    #[test]
    fn an_ambiguous_unplugged_or_replaced_display_never_gets_the_queued_write() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let program = utility(root);
        let path = display(root, "card1-DP-2");
        let monitor = Monitor::find_in("DP-2", root, &program).unwrap();
        let second = display(root, "card2-DP-2");
        assert!(!monitor.write(10));
        fs::write(second.join("status"), "disconnected").unwrap();
        assert_eq!(Monitor::find_in("DP-2", root, &program).as_ref(), Some(&monitor));
        fs::write(path.join("status"), "disconnected").unwrap();
        assert!(!monitor.write(10));
        fs::write(path.join("status"), "connected").unwrap();
        fs::write(path.join("edid"), [4, 5, 6]).unwrap();
        assert!(!monitor.write(10));
        assert_eq!(monitor.read(), None);
        fs::write(path.join("edid"), "").unwrap();
        assert_eq!(Monitor::find_in("DP-2", root, &program), None);
        assert!(!root.join("ddcutil.log").exists());
    }

    #[test]
    fn only_a_valid_continuous_brightness_value_counts() {
        assert_eq!(reading("VCP 10 C 0 65535"), Some((0, 65535)));
        for line in ["VCP 12 C 10 100", "VCP 10 NC 10 100", "VCP 10 C 7 6", "VCP 10 C 0 0", "VCP 10 C 1 65536"] {
            assert_eq!(reading(line), None);
        }
    }
}
