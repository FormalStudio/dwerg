//! The graphics cards, from what the kernel tells without opening or waking one.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

/// A graphics card.
#[derive(Debug, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub driver: String,
    /// Its address on the bus, by which [`Memory`] names it. Some have none.
    pub address: Option<String>,
    /// The names of its files in `/dev/dri`.
    pub nodes: BTreeSet<String>,
    /// `active` or `suspended`, where the kernel lets it sleep.
    pub state: String,
}

/// Bytes of a program on each card, by the driver, the card's address and the kind of memory.
pub type Memory = BTreeMap<(String, String, String), u64>;

/// `drm` is `/sys/class/drm`.
pub fn cards(drm: &Path) -> io::Result<Vec<Card>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(drm)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_card = name.strip_prefix("card").is_some_and(|n| n.bytes().all(|digit| digit.is_ascii_digit()));
        let device = entry.path().join("device");
        let Some(driver) = is_card.then(|| fs::read_link(device.join("driver")).ok()).flatten() else { continue };
        let uevent = fs::read_to_string(device.join("uevent")).unwrap_or_default();
        found.push(Card {
            name,
            driver: driver.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            address: uevent.lines().find_map(|line| line.strip_prefix("PCI_SLOT_NAME=")).map(Into::into),
            nodes: names(&device.join("drm")),
            state: fs::read_to_string(device.join("power/runtime_status")).unwrap_or_default().trim().into(),
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

fn names(folder: &Path) -> BTreeSet<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

impl Card {
    /// Of a program's memory, the kinds that are on this card. Drivers have two names at times, one for the bus and one
    /// here, so that only counts where there is no address.
    pub fn memory<'a>(&'a self, memory: &'a Memory) -> impl Iterator<Item = (&'a str, u64)> {
        let is_here = |driver: &str, on: &str| self.address.as_deref().map_or(driver == self.driver, |own| own == on);
        memory
            .iter()
            .filter(move |((driver, on, _), _)| is_here(driver, on))
            .map(|((.., kind), bytes)| (&**kind, *bytes))
    }

    /// Whether a program has this card open, and the driver says nothing of it.
    pub fn is_silent(&self, files: &[Open]) -> bool {
        let mut own = files.iter().filter(|file| self.nodes.contains(&file.name)).peekable();
        own.peek().is_some() && own.all(|file| !file.about.lines().any(|line| line.starts_with("drm-")))
    }
}

/// An open file of a program.
pub struct Open {
    /// Without its folder.
    pub name: String,
    /// What the kernel says of it, its `fdinfo`.
    pub about: String,
}

/// Adds up what the kernel says of a program's open files.
pub fn memory(files: &[Open]) -> Memory {
    let (mut seen, mut sum) = (BTreeSet::new(), Memory::new());
    for file in files {
        let all: BTreeMap<_, _> = file.about.lines().filter_map(|line| line.split_once(':')).collect();
        let get = |key| all.get(key).map(|value| value.trim().to_owned());
        let (Some(driver), Some(client)) = (get("drm-driver"), get("drm-client-id")) else { continue };
        let card = get("drm-pdev").unwrap_or_default();
        // Copies of a descriptor are the same client.
        if !seen.insert((driver.clone(), card.clone(), client)) {
            continue;
        }
        for (key, value) in &all {
            if let (Some(kind), Some(bytes)) = (key.strip_prefix("drm-resident-"), bytes(value)) {
                *sum.entry((driver.clone(), card.clone(), kind.to_owned())).or_default() += bytes;
            }
        }
    }
    sum.retain(|_, bytes| *bytes > 0);
    sum
}

/// `12 KiB`, and bytes when there is no unit.
fn bytes(text: &str) -> Option<u64> {
    let mut words = text.split_whitespace();
    let number: u64 = words.next()?.parse().ok()?;
    let unit = match words.next() {
        None => 1,
        Some("KiB") => 1 << 10,
        Some("MiB") => 1 << 20,
        Some(_) => return None,
    };
    number.checked_mul(unit)
}

/// Of a program of the user's.
pub fn files(process: &Path) -> Vec<Open> {
    let open = |number: String| {
        let target = fs::read_link(process.join("fd").join(&number)).ok()?;
        let name = target.file_name()?.to_string_lossy().into_owned();
        Some(Open { name, about: fs::read_to_string(process.join("fdinfo").join(number)).ok()? })
    };
    names(&process.join("fdinfo")).into_iter().filter_map(open).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn copies_of_a_descriptor_count_once() {
        let open = |about: String| Open { name: "renderD128".into(), about };
        let file = |client: u32, kib: u32| {
            open(format!(
                "pos:\t0\ndrm-driver:\txe\ndrm-pdev:\t0000:00:02.0\ndrm-client-id:\t{client}\ndrm-resident-gtt:\t{kib} KiB\ndrm-resident-vram0:\t0\n"
            ))
        };
        let found = memory(&[file(1, 10), file(1, 10), file(2, 5), open("pos:\t0\n".into())]);
        let key = ("xe".into(), "0000:00:02.0".into(), "gtt".into());
        assert_eq!(found, Memory::from([(key, 15 << 10)]));
    }

    #[test]
    fn a_card_is_known_by_its_driver_and_its_state() {
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("card1/device");
        fs::create_dir_all(device.join("power")).unwrap();
        fs::create_dir_all(dir.path().join("card1-DP-1")).unwrap();
        for node in ["card1", "renderD129"] {
            fs::create_dir_all(device.join("drm").join(node)).unwrap();
        }
        symlink("/sys/bus/pci/drivers/nvidia", device.join("driver")).unwrap();
        fs::write(device.join("uevent"), "DRIVER=nvidia\nPCI_SLOT_NAME=0000:01:00.0\n").unwrap();
        fs::write(device.join("power/runtime_status"), "suspended\n").unwrap();
        let card = Card {
            name: "card1".into(),
            driver: "nvidia".into(),
            address: Some("0000:01:00.0".into()),
            nodes: ["card1", "renderD129"].map(Into::into).into(),
            state: "suspended".into(),
        };
        assert_eq!(cards(dir.path()).unwrap(), [card]);
    }

    #[test]
    fn memory_is_of_the_card_with_its_address_and_a_silent_driver_is_known() {
        let card = |driver: &str, address: Option<&str>| Card {
            name: "card1".into(),
            driver: driver.into(),
            address: address.map(Into::into),
            nodes: ["card1", "renderD129"].map(Into::into).into(),
            state: String::new(),
        };
        let of = |driver: &str, on: &str| Memory::from([((driver.into(), on.into(), "vram".into()), 5)]);
        let nvidia = card("nvidia", Some("0000:01:00.0"));
        assert_eq!(nvidia.memory(&of("nvidia-drm", "0000:01:00.0")).collect::<Vec<_>>(), [("vram", 5)]);
        assert_eq!(nvidia.memory(&of("nvidia", "0000:02:00.0")).count(), 0);
        let asahi = card("asahi", None);
        assert_eq!((asahi.memory(&of("asahi", "")).count(), asahi.memory(&of("xe", "")).count()), (1, 0));

        let open = |name: &str, about: &str| Open { name: name.into(), about: about.into() };
        let other = || open("renderD128", "pos:\t0\n");
        assert!(nvidia.is_silent(&[other(), open("renderD129", "pos:\t0\n"), open("card1", "pos:\t0\n")]));
        assert!(!nvidia.is_silent(&[open("renderD129", "drm-driver:\tx\n"), open("card1", "pos:\t0\n")]));
        assert!(!nvidia.is_silent(&[other()]));
    }
}
