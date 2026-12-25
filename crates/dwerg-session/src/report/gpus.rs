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
            state: fs::read_to_string(device.join("power/runtime_status")).unwrap_or_default().trim().into(),
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// Adds up what the kernel says of a program's open files, each as the text of its `fdinfo`.
pub fn memory(files: impl IntoIterator<Item = String>) -> Memory {
    let (mut seen, mut sum) = (BTreeSet::new(), Memory::new());
    for text in files {
        let all: BTreeMap<_, _> = text.lines().filter_map(|line| line.split_once(':')).collect();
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
pub fn files(process: &Path) -> Vec<String> {
    let entries = fs::read_dir(process.join("fdinfo")).into_iter().flatten().flatten();
    entries.filter_map(|entry| fs::read_to_string(entry.path()).ok()).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn copies_of_a_descriptor_count_once() {
        let file = |client: u32, kib: u32| {
            format!(
                "pos:\t0\ndrm-driver:\txe\ndrm-pdev:\t0000:00:02.0\ndrm-client-id:\t{client}\ndrm-resident-gtt:\t{kib} KiB\ndrm-resident-vram0:\t0\n"
            )
        };
        let found = memory([file(1, 10), file(1, 10), file(2, 5), "pos:\t0\n".into()]);
        let key = ("xe".into(), "0000:00:02.0".into(), "gtt".into());
        assert_eq!(found, Memory::from([(key, 15 << 10)]));
    }

    #[test]
    fn a_card_is_known_by_its_driver_and_its_state() {
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("card1/device");
        fs::create_dir_all(device.join("power")).unwrap();
        fs::create_dir_all(dir.path().join("card1-DP-1")).unwrap();
        symlink("/sys/bus/pci/drivers/nvidia", device.join("driver")).unwrap();
        fs::write(device.join("uevent"), "DRIVER=nvidia\nPCI_SLOT_NAME=0000:01:00.0\n").unwrap();
        fs::write(device.join("power/runtime_status"), "suspended\n").unwrap();
        let card = Card {
            name: "card1".into(),
            driver: "nvidia".into(),
            address: Some("0000:01:00.0".into()),
            state: "suspended".into(),
        };
        assert_eq!(cards(dir.path()).unwrap(), [card]);
    }
}
