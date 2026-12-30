//! The kinds of cores that the processor has, by the kernel's own word.

use std::{collections::BTreeSet, fs, path::Path};

/// A core belongs to the efficient ones when it does less than this of what the fastest does. Cores of one kind are not
/// all alike: some are allowed to run a little faster than the others.
const SLOWER: f64 = 0.8;

pub type Cores = BTreeSet<u32>;

/// A processor with two kinds of cores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topology {
    pub all: Cores,
    pub efficient: Cores,
}

impl Topology {
    /// Nothing for a processor with one kind of core. `devices` is `/sys/devices`.
    pub fn read(devices: &Path) -> Option<Self> {
        let list =
            |file: &str| Some(cores(&fs::read_to_string(devices.join(file)).ok()?)).filter(|all| !all.is_empty());
        let all = list("system/cpu/present")?;
        let efficient = if list("cpu_core/cpus").is_some() {
            // Intel has a device for each kind.
            ["cpu_atom/cpus", "cpu_lowpower/cpus"].into_iter().filter_map(list).flatten().collect()
        } else {
            let capacity = |core: &u32| {
                let file = devices.join(format!("system/cpu/cpu{core}/cpu_capacity"));
                Some((*core, fs::read_to_string(file).ok()?.trim().parse::<u32>().ok()?))
            };
            let known: Vec<_> = all.iter().map(capacity).collect::<Option<_>>()?;
            let least = known.iter().map(|(_, capacity)| *capacity).min()?;
            let most = known.iter().map(|(_, capacity)| *capacity).max()?;
            let is_one = f64::from(least) < SLOWER * f64::from(most);
            known.into_iter().filter(|(_, capacity)| is_one && *capacity == least).map(|(core, _)| core).collect()
        };
        let two = |efficient: &Cores| !efficient.is_empty() && efficient.is_subset(&all) && *efficient != all;
        Some(efficient).filter(two).map(|efficient| Self { all: all.clone(), efficient })
    }
}

/// The cores in a list of the kernel's, `0-3,8`, or of systemd's, which has spaces.
pub fn cores(list: &str) -> Cores {
    let parts = list.split([',', ' ', '\n']).filter(|part| !part.is_empty());
    let range = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        // The kernel knows no more than 8192 of them.
        Some(first.parse().ok()?..=last.parse::<u32>().ok()?.min(8191))
    };
    parts.filter_map(range).flatten().collect()
}

/// One bit for each core, as systemd takes them.
pub fn mask(cores: &Cores) -> Vec<u8> {
    let length = cores.last().map_or(0, |last| *last as usize / 8 + 1);
    let mut mask = vec![0; length];
    for core in cores {
        mask[*core as usize / 8] |= 1 << (core % 8);
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(files: &[(&str, &str)]) -> Option<Topology> {
        let dir = tempfile::tempdir().unwrap();
        for (file, text) in files {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{text}\n")).unwrap();
        }
        Topology::read(dir.path())
    }

    fn with_capacities(all: &str, of: &[u32]) -> Option<Topology> {
        let files = of.iter().enumerate();
        let files: Vec<_> =
            files.map(|(core, of)| (format!("system/cpu/cpu{core}/cpu_capacity"), of.to_string())).collect();
        let files = files.iter().map(|(file, of)| (&**file, &**of)).chain([("system/cpu/present", all)]);
        read(&files.collect::<Vec<_>>())
    }

    #[test]
    fn a_hybrid_intel_has_its_atoms_and_those_of_the_low_power_island() {
        let read = |more: &[(&str, &str)]| {
            read(&[&[("system/cpu/present", "0-21"), ("cpu_core/cpus", "0-11")], more].concat())
        };
        let topology = read(&[("cpu_atom/cpus", "12-21")]).unwrap();
        assert_eq!(topology, Topology { all: (0..22).collect(), efficient: (12..22).collect() });
        let island = read(&[("cpu_atom/cpus", "12-19"), ("cpu_lowpower/cpus", "20-21")]).unwrap();
        assert_eq!(island, topology);
        assert_eq!(read(&[]), None, "the others are turned off");
    }

    #[test]
    fn an_apple_silicon_has_those_with_the_least_capacity() {
        let topology = with_capacities("0-9", &[459, 459, 459, 459, 1024, 1024, 1024, 1024, 1024, 1024]).unwrap();
        assert_eq!(topology, Topology { all: (0..10).collect(), efficient: (0..4).collect() });
        // Three kinds, of which the middle one is no slow one.
        assert_eq!(with_capacities("0-3", &[325, 828, 828, 1024]).unwrap().efficient, [0].into());
    }

    #[test]
    fn a_uniform_processor_has_no_efficient_ones() {
        assert_eq!(read(&[("system/cpu/present", "0-15")]), None);
        assert_eq!(with_capacities("0-3", &[1024; 4]), None);
        assert_eq!(with_capacities("0-3", &[1024, 1024, 980, 910]), None, "some may only run a little faster");
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn a_mask_has_the_first_core_in_the_first_bit() {
        assert_eq!(cores("0-2,9\n"), [0, 1, 2, 9].into());
        assert_eq!(cores("0-2 9"), [0, 1, 2, 9].into());
        assert_eq!(mask(&cores("0-2,9")), [0b111, 0b10]);
        assert_eq!(mask(&cores("12-21")), [0, 0xf0, 0x3f]);
        assert!(mask(&cores("")).is_empty());
    }
}
