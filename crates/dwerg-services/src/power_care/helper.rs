//! What is done as root for the battery and for hibernation. Who asks can be anybody at the machine, so it takes a verb
//! and a number, and nothing else.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The kernel's file for where a battery stops.
pub(super) const END: &str = "charge_control_end_threshold";

/// systemd's file for how long it is until a sleeping machine hibernates.
const DELAY: &str = "etc/systemd/sleep.conf.d/50-dwerg.conf";

/// A day.
const LONGEST: u32 = 86_400;

/// What it can be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// `charge-limit`, in percent.
    ChargeLimit(u32),
    /// `hibernate-after`, in seconds.
    HibernateAfter(u32),
}

/// Reads the arguments.
pub fn parse(arguments: &[String]) -> Result<Change, &'static str> {
    let [verb, number] = arguments else { return Err("a verb and a number are needed") };
    let digits = (1..=5).contains(&number.len()) && number.bytes().all(|digit| digit.is_ascii_digit());
    let number = number.parse().ok().filter(|_| digits).ok_or("that is no number")?;
    match (&**verb, number) {
        ("charge-limit", 50..=100) => Ok(Change::ChargeLimit(number)),
        ("charge-limit", _) => Err("a battery is charged to between 50 and 100 percent"),
        ("hibernate-after", 0..=LONGEST) => Ok(Change::HibernateAfter(number)),
        ("hibernate-after", _) => Err("a machine sleeps for a day at most before it hibernates"),
        _ => Err("there is no such verb"),
    }
}

/// Does it, on a machine whose files begin at `root`.
pub fn serve(change: Change, root: &Path) -> io::Result<()> {
    match change {
        Change::ChargeLimit(percent) => {
            let batteries = batteries(root);
            if batteries.is_empty() {
                return Err(io::Error::other("no battery has a limit"));
            }
            batteries.iter().try_for_each(|battery| fs::write(battery.join(END), percent.to_string()))
        }
        Change::HibernateAfter(0) => match fs::remove_file(root.join(DELAY)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
        Change::HibernateAfter(seconds) => {
            let file = root.join(DELAY);
            let new = file.with_extension("new");
            file.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::write(&new, format!("[Sleep]\nHibernateDelaySec={seconds}\n"))?;
            fs::rename(new, file)
        }
    }
}

/// The folders of the machine's batteries that can stop before they are full.
pub(super) fn batteries(root: &Path) -> Vec<PathBuf> {
    let all = fs::read_dir(root.join("sys/class/power_supply")).into_iter().flatten().flatten();
    let is = |folder: &Path, name: &str, value: &str| {
        fs::read_to_string(folder.join(name)).is_ok_and(|said| said.trim() == value)
    };
    let mut found: Vec<_> = all
        .map(|entry| entry.path())
        .filter(|folder| is(folder, "type", "Battery") && !is(folder, "scope", "Device") && folder.join(END).exists())
        .collect();
    found.sort();
    found
}

/// How many seconds were asked for, or 0.
pub(super) fn delay(root: &Path) -> u32 {
    let text = fs::read_to_string(root.join(DELAY)).unwrap_or_default();
    text.lines().find_map(|line| line.strip_prefix("HibernateDelaySec=")?.parse().ok()).unwrap_or(0)
}
