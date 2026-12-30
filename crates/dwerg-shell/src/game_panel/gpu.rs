use std::{fs, path::Path};

pub(super) fn description(card: &str, driver: &str) -> Option<(String, Option<String>)> {
    let n = card.strip_prefix("card")?.parse::<u32>().ok()?;
    let device = Path::new("/sys/class/drm").join(format!("card{n}/device"));
    let event = fs::read_to_string(device.join("uevent")).ok()?;
    let pci = event.lines().find_map(|line| line.strip_prefix("PCI_SLOT_NAME="))?;
    let model = fs::read_to_string(format!("/proc/driver/nvidia/gpus/{pci}/information"))
        .ok()
        .and_then(|text| text.lines().find_map(|line| line.strip_prefix("Model:").map(|m| m.trim().to_owned())))
        .or_else(|| fs::read_to_string(device.join("product_name")).ok().map(|name| name.trim().to_owned()));
    let name = model.unwrap_or_else(|| format!("{driver} · {card}"));
    let memory = fs::read_to_string(device.join("mem_info_vram_total"))
        .ok()
        .and_then(|bytes| bytes.trim().parse::<u64>().ok())
        .filter(|&bytes| bytes > 0)
        .map(|bytes| format!("{} MiB", bytes >> 20));
    Some((name, memory))
}
