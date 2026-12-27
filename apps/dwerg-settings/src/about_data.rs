//! A snapshot for About. Only read the descriptive hardware fields, never serial numbers or host IDs.

use std::{fs, path::Path};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SystemInfo {
    pub model: String,
    pub distro: String,
    pub logo: Option<String>,
    pub cpu: String,
    pub graphics: Vec<String>,
    pub memory: String,
    pub disk: String,
    pub kernel: String,
    pub architecture: String,
}

impl SystemInfo {
    pub(crate) fn read() -> Self {
        let os = fs::read_to_string("/etc/os-release").unwrap_or_else(|_| read("/usr/lib/os-release"));
        let (distro, logo) = release(&os);
        let model = model(
            &read("/sys/class/dmi/id/sys_vendor"),
            &read("/sys/class/dmi/id/product_name"),
            &read("/sys/firmware/devicetree/base/model"),
        );
        let chip = apple_chip(&model);
        let cpu = processor(&read("/proc/cpuinfo"), &chip);
        let mut graphics = graphics();
        if !chip.is_empty() {
            graphics.insert(0, format!("{chip} GPU"));
        }
        let disk = rustix::fs::statvfs("/")
            .map(|v| {
                let gb = v.f_frsize as f64 / 1e9;
                format!("{} free of {}", capacity(v.f_bavail as f64 * gb), capacity(v.f_blocks as f64 * gb))
            })
            .unwrap_or_default();
        Self {
            model,
            distro,
            logo,
            cpu,
            graphics,
            disk,
            memory: memory(&read("/proc/meminfo")),
            kernel: read("/proc/sys/kernel/osrelease"),
            architecture: match std::env::consts::ARCH {
                "x86_64" => "x86-64",
                "aarch64" => "ARM64",
                arch => arch,
            }
            .to_owned(),
        }
    }
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default().trim_end_matches(['\0', '\n', '\r', ' ']).to_owned()
}

fn release(os: &str) -> (String, Option<String>) {
    let field = |key: &str| {
        os.lines()
            .rev()
            .filter_map(|line| line.split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.trim().trim_matches(['"', '\'']))
            .filter(|value| !value.is_empty())
    };
    let distro = field("PRETTY_NAME").or_else(|| field("NAME")).unwrap_or_default();
    let logo = field("LOGO").or_else(|| field("ID")).filter(|name| {
        !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    });
    (distro.to_owned(), logo.map(str::to_owned))
}

fn model(vendor: &str, name: &str, device_tree: &str) -> String {
    if !device_tree.is_empty() {
        return device_tree.to_owned();
    }
    let vendor = match vendor {
        "ASUSTeK COMPUTER INC." => "ASUS",
        "LENOVO" => "Lenovo",
        "Dell Inc." => "Dell",
        "Apple Inc." => "Apple",
        "System manufacturer" | "To Be Filled By O.E.M." => "",
        _ => vendor,
    };
    let name = match name {
        "System Product Name" | "To Be Filled By O.E.M." | "Default string" => "",
        // ASUS firmware repeats the model suffix, e.g. G815LP_G815LP.
        _ => name
            .rsplit_once('_')
            .filter(|(left, right)| left.split_whitespace().next_back() == Some(*right))
            .map_or(name, |(left, _)| left),
    };
    if name.to_ascii_lowercase().starts_with(&vendor.to_ascii_lowercase()) {
        name.to_owned()
    } else {
        format!("{vendor} {name}").trim().to_owned()
    }
}

fn apple_chip(model: &str) -> String {
    if model.starts_with("Apple ") {
        for part in model.split(['(', ',', ')']).map(str::trim) {
            if part.starts_with('M') && part.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
                return format!("Apple {part}");
            }
        }
    }
    String::new()
}

fn field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.lines().filter_map(|line| line.split_once(':')).find(|(name, _)| name.trim() == key).map(|(_, v)| v.trim())
}

fn processor(info: &str, chip: &str) -> String {
    let name = field(info, "model name")
        .or_else(|| field(info, "Hardware"))
        .or_else(|| {
            field(info, "CPU implementer")?;
            field(info, "CPU part")?;
            Some("ARM")
        })
        .unwrap_or_default();
    let name = if chip.is_empty() { name } else { chip };
    let name = name.split(" @ ").next().unwrap_or_default().replace("(R)", "").replace("(TM)", "");
    let threads = info.lines().filter_map(|line| line.split_once(':')).filter(|(k, _)| k.trim() == "processor").count();
    if threads > 1 && !name.is_empty() { format!("{name} × {threads}") } else { name }
}

fn memory(info: &str) -> String {
    field(info, "MemTotal")
        .and_then(|v| v.strip_suffix(" kB"))
        .and_then(|v| v.parse::<u64>().ok())
        .map(|kib| format!("{:.1} GiB", kib as f64 / 1_048_576.))
        .unwrap_or_default()
}

fn capacity(gb: f64) -> String {
    if gb >= 1000. {
        format!("{:.1} TB", gb / 1000.)
    } else if gb < 1. {
        format!("{:.0} MB", gb * 1000.)
    } else {
        format!("{gb:.0} GB")
    }
}

// The PCI device list includes discrete graphics even when their display outputs are asleep.
fn graphics() -> Vec<String> {
    let mut devices: Vec<_> = fs::read_dir("/sys/bus/pci/devices")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| read(path.join("class")).starts_with("0x03"))
        .collect();
    if devices.is_empty() {
        return Vec::new();
    }
    devices.sort();
    let ids = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"]
        .into_iter()
        .find_map(|file| fs::read_to_string(file).ok())
        .unwrap_or_default();
    devices
        .iter()
        .filter_map(|path| {
            let vendor = read(path.join("vendor"));
            let device = read(path.join("device"));
            gpu(&ids, vendor.strip_prefix("0x")?, device.strip_prefix("0x")?)
        })
        .collect()
}

fn gpu(ids: &str, vendor: &str, device: &str) -> Option<String> {
    let brand = match vendor {
        "8086" => "Intel",
        "10de" => "NVIDIA",
        "1002" => "AMD",
        _ => "",
    };
    let mut found = false;
    for line in ids.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if !line.starts_with('\t') {
            if found {
                break;
            }
            found = line.split_whitespace().next() == Some(vendor);
        } else if found
            && let Some(name) =
                line.strip_prefix('\t').and_then(|l| l.strip_prefix(device)).and_then(|s| s.strip_prefix(' '))
        {
            let name = name.trim();
            let name = name.split_once('[').and_then(|(_, n)| n.split_once(']')).map_or(name, |(n, _)| n);
            let name = name.replace(" Max-Q / Mobile", " Laptop GPU");
            return Some(if name.starts_with(brand) { name } else { format!("{brand} {name}") });
        }
    }
    (!brand.is_empty()).then(|| format!("{brand} Graphics"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_prefers_the_display_name_and_only_accepts_icon_names() {
        assert_eq!(
            release("ID=cachyos\nPRETTY_NAME=\"CachyOS\"\nLOGO=cachyos"),
            ("CachyOS".into(), Some("cachyos".into()))
        );
        assert_eq!(release("NAME='Arch Linux'\nLOGO=../file"), ("Arch Linux".into(), None));
        assert_eq!(release(""), (String::new(), None));
    }

    #[test]
    fn firmware_and_cpu_names_drop_repeated_and_trademark_text() {
        assert_eq!(model("ASUSTeK COMPUTER INC.", "ROG Strix G18 G815LP_G815LP", ""), "ASUS ROG Strix G18 G815LP");
        assert_eq!(
            processor("processor: 0\nmodel name: Intel(R) Core(TM) Ultra 9 275HX\nprocessor: 1", ""),
            "Intel Core Ultra 9 275HX × 2"
        );
        assert_eq!(memory("MemTotal:       32203200 kB"), "30.7 GiB");
        assert_eq!(memory(""), "");
        assert_eq!(capacity(1550.), "1.6 TB");
    }

    #[test]
    fn arm_without_a_model_still_reports_the_logical_processor_count() {
        let cpu = "processor: 0\nCPU implementer: 0x41\nCPU part: 0xd0c\nprocessor: 1";
        assert_eq!(processor(cpu, ""), "ARM × 2");
    }

    #[test]
    fn apple_model_supplies_the_chip_when_cpuinfo_has_no_model() {
        let mac = model("", "", "Apple MacBook Pro (14-inch, M4, 2024)");
        assert_eq!(processor("processor: 0", &apple_chip(&mac)), "Apple M4");
        assert_eq!(apple_chip("Apple Mac Studio (M3 Ultra, 2025)"), "Apple M3 Ultra");
        assert_eq!(apple_chip("ASUS M4"), "");
    }

    #[test]
    fn graphics_use_the_matching_vendor_and_product_instead_of_the_codename() {
        let ids = "8086  Intel\n\t2d58  Other\n\t7d67  Arrow Lake-S [Intel Graphics]\n10de  NVIDIA\n\t2d58  GB206M [GeForce RTX 5070 Max-Q / Mobile]";
        assert_eq!(gpu(ids, "10de", "2d58").as_deref(), Some("NVIDIA GeForce RTX 5070 Laptop GPU"));
        assert_eq!(gpu(ids, "8086", "7d67").as_deref(), Some("Intel Graphics"));
        assert_eq!(gpu("", "1002", "1234").as_deref(), Some("AMD Graphics"));
        assert_eq!(gpu(ids, "0000", "7d67"), None);
    }
}
