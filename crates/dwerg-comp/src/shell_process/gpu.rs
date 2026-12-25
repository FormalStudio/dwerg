//! Which GPU's drivers the shell gets to see. A program that lists the GPUs opens them all, so on a machine with two of them
//! the shell would keep the discrete one awake.

use std::{fs, io, path::Path};

const CARDS: &str = "/sys/class/drm";
/// GLVND's file for all of Mesa's drivers.
const MESA: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";

/// Mesa's drawing with the processor, which opens no GPU. For when the GPU's own driver is not installed.
const SOFTWARE: &str = "lvp_*";

/// The kernel's drivers, and the files of the Vulkan drivers that go with them.
const DRIVERS: [(&str, &str); 6] = [
    ("amdgpu", "radeon_*,amd_*"),
    ("asahi", "asahi_*"),
    ("i915", "intel_*"),
    ("nouveau", "nouveau_*"),
    ("nvidia", "nvidia_*"),
    ("xe", "intel_*"),
];

/// A graphics card, as far as the kernel tells of it without opening it.
#[derive(Debug, PartialEq, Eq)]
struct Card {
    driver: String,
    integrated: bool,
    /// The firmware showed its picture on it.
    first: bool,
}

/// What the shell's environment needs so that it only opens the integrated GPU. Nothing on a machine with one.
pub(super) fn environment() -> Vec<(&'static str, String)> {
    let cards = cards(Path::new(CARDS)).unwrap_or_else(|error| {
        tracing::warn!(%error, "the shell may open every GPU");
        Vec::new()
    });
    variables(&cards)
}

fn variables(cards: &[Card]) -> Vec<(&'static str, String)> {
    let Some((driver, files)) = only(cards) else { return Vec::new() };
    let mut variables = vec![("VK_LOADER_DRIVERS_SELECT", format!("{files},{SOFTWARE}"))];
    if driver != "nvidia" && Path::new(MESA).exists() {
        variables.push(("__EGL_VENDOR_LIBRARY_FILENAMES", MESA.to_owned()));
    }
    variables
}

/// The one driver to use, with its files, when there are several and they can be told apart.
fn only(cards: &[Card]) -> Option<(&'static str, &'static str)> {
    let files = |card: &Card| DRIVERS.into_iter().find(|(driver, _)| *driver == card.driver);
    let best = cards.iter().max_by_key(|card| (card.integrated, card.driver != "nvidia", card.first))?;
    let best = files(best)?;
    cards.iter().any(|card| files(card).is_none_or(|(_, files)| files != best.1)).then_some(best)
}

fn cards(folder: &Path) -> io::Result<Vec<Card>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        // `card1`, and not its connectors like `card1-DP-1`.
        let number = name.to_str().and_then(|name| name.strip_prefix("card"));
        if !number.is_some_and(|number| number.bytes().all(|digit| digit.is_ascii_digit())) {
            continue;
        }
        let device = entry.path().join("device");
        let Ok(driver) = fs::read_link(device.join("driver")) else { continue };
        let driver = driver.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // A driver that only shows what others draw has no rendering of its own to offer.
        if !fs::read_dir(device.join("drm")).is_ok_and(|all| all.flatten().any(|one| is_render_node(&one))) {
            continue;
        }
        let first = fs::read_to_string(device.join("boot_vga")).is_ok_and(|text| text.trim() == "1");
        found.push(Card { integrated: is_integrated(&fs::canonicalize(&device)?), driver, first });
    }
    Ok(found)
}

fn is_render_node(entry: &fs::DirEntry) -> bool {
    entry.file_name().to_string_lossy().starts_with("render")
}

/// Whether it is in the processor: no device on a bus, or one on the first bus of all, behind no bridge.
fn is_integrated(device: &Path) -> bool {
    let address = |part: &str| part.matches(':').count() == 2 && part.contains('.');
    let parts: Vec<_> = device.iter().filter_map(|part| part.to_str()).filter(|part| address(part)).collect();
    parts.len() < 2
}

#[cfg(test)]
mod tests {
    use std::{os::unix::fs::symlink, path::PathBuf};

    use super::*;

    /// A folder like the kernel's with these cards: where the device is, its driver, and `boot_vga`.
    fn kernel(all: &[(&str, &str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let class = dir.path().join("class");
        fs::create_dir_all(&class).unwrap();
        for (n, (place, driver, first)) in all.iter().enumerate() {
            let device = dir.path().join("devices").join(place);
            fs::create_dir_all(device.join(format!("drm/renderD{}", 128 + n))).unwrap();
            symlink(format!("/sys/bus/pci/drivers/{driver}"), device.join("driver")).unwrap();
            fs::write(device.join("boot_vga"), first).unwrap();
            fs::create_dir_all(class.join(format!("card{n}"))).unwrap();
            fs::create_dir_all(class.join(format!("card{n}-DP-1"))).unwrap();
            symlink(&device, class.join(format!("card{n}/device"))).unwrap();
        }
        (dir, class)
    }

    #[test]
    fn a_card_is_what_can_draw_and_the_firmwares_choice_decides_between_two_alike() {
        let (dir, class) = kernel(&[
            ("pci0000:00/0000:00:01.0/0000:01:00.0", "amdgpu", "1"),
            ("pci0000:00/0000:00:02.0/0000:02:00.0", "xe", "0"),
            ("platform/display", "apple-drm", ""),
        ]);
        fs::remove_dir(dir.path().join("devices/platform/display/drm/renderD130")).unwrap();
        let mut cards = cards(&class).unwrap();
        cards.sort_by(|a, b| a.driver.cmp(&b.driver));
        assert_eq!(
            cards.iter().map(|card| (&*card.driver, card.first)).collect::<Vec<_>>(),
            [("amdgpu", true), ("xe", false)]
        );
        assert_eq!(only(&cards).unwrap().0, "amdgpu");
        cards.reverse();
        assert_eq!(only(&cards).unwrap().0, "amdgpu");
        // The shell has something to draw with when the driver is not installed.
        assert!(
            variables(&cards)
                .iter()
                .any(|(name, files)| *name == "VK_LOADER_DRIVERS_SELECT" && files.ends_with(SOFTWARE))
        );
    }

    fn files(all: &[(&str, &str, &str)]) -> Option<&'static str> {
        let (_dir, class) = kernel(all);
        let cards = cards(&class).unwrap();
        assert_eq!(cards.len(), all.len());
        only(&cards).map(|(_, files)| files)
    }

    #[test]
    fn of_two_gpus_only_the_integrated_ones_driver_is_named() {
        let intel = ("pci0000:00/0000:00:02.0", "xe", "0");
        let nvidia = ("pci0000:00/0000:00:01.0/0000:01:00.0", "nvidia", "1");
        assert_eq!(files(&[nvidia, intel]), Some("intel_*"));
        assert_eq!(files(&[intel, nvidia]), Some("intel_*"));
        // AMD's integrated one is behind a bridge as well.
        let amd = ("pci0000:00/0000:00:08.1/0000:05:00.0", "amdgpu", "0");
        assert_eq!(files(&[nvidia, amd]), Some("radeon_*,amd_*"));
    }

    #[test]
    fn nothing_is_hidden_on_a_machine_with_one_kind() {
        assert_eq!(files(&[]), None);
        assert_eq!(files(&[("platform/soc/406400000.gpu", "asahi", "")]), None);
        assert_eq!(files(&[("pci0000:00/0000:00:01.0/0000:01:00.0", "nvidia", "1")]), None);
        let two = [
            ("pci0000:00/0000:00:08.1/0000:05:00.0", "amdgpu", "1"),
            ("pci0000:00/0000:00:01.0/0000:01:00.0", "amdgpu", "0"),
        ];
        assert_eq!(files(&two), None);
        // Its own driver is one that nobody here knows.
        assert_eq!(
            files(&[("platform/gpu", "new", ""), ("pci0000:00/0000:00:01.0/0000:01:00.0", "nvidia", "1")]),
            None
        );
    }
}
