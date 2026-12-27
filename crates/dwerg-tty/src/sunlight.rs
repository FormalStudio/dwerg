//! Extra Brightness on the built-in Apple panel. The frame and the way the panel reads it change together.

use std::io;

use smithay::{
    backend::{allocator::Fourcc, drm::DrmDeviceFd},
    reexports::drm::control::{AtomicCommitFlags, Device as _, atomic::AtomicModeReq, connector, property},
};

use crate::monitor::Monitor;

pub const TEN_BIT: [Fourcc; 4] = [Fourcc::Xrgb2101010, Fourcc::Xbgr2101010, Fourcc::Argb2101010, Fourcc::Abgr2101010];

/// The properties of the built-in panel. Its driver need not expose a link depth control.
#[derive(Clone, Copy, Debug)]
pub struct Panel {
    pub connector: connector::Handle,
    /// PQ signal level that the panel shows at the current SDR backlight setting.
    reference: f32,
    metadata: property::Handle,
    space: property::Handle,
    rgb: u64,
    depth: Option<(property::Handle, u64)>,
}

fn eligible(driver: &str, monitor: &Monitor) -> bool {
    driver == "apple"
        && monitor.builtin
        && monitor.identity.model == "Apple Panel"
        && monitor.hdr.is_some_and(|hdr| hdr.pq && hdr.brightest >= 1600.)
}

const BACKLIGHT: f32 = 600.;
const PEAK: f32 = 1600.;

// Do not offer the boost if we cannot encode the full fade in PQ.
fn reference_white(value: u64) -> Option<f32> {
    let nits = value as f32;
    (nits > 0. && nits <= 10000. * BACKLIGHT / PEAK).then_some(nits)
}

impl Panel {
    pub fn find(card: &DrmDeviceFd, connector: connector::Handle, monitor: &Monitor) -> Option<Self> {
        if !monitor.builtin || !eligible(&crate::driver(card), monitor) {
            return None;
        }
        let (mut metadata, mut space, mut depth) = (None, None, None);
        let mut reference = None;
        let properties = card.get_properties(connector).ok()?;
        for (id, value) in properties.iter() {
            let info = card.get_property(*id).ok()?;
            // Aurora exposes the reference as an immutable range, unlike the controls below.
            if info.name().to_bytes() == b"PQ_REFERENCE_LUMINANCE" {
                reference = reference_white(*value);
                continue;
            }
            if !info.mutable() {
                continue;
            }
            match (info.name().to_bytes(), info.value_type()) {
                (b"HDR_OUTPUT_METADATA", property::ValueType::Blob) => metadata = Some(*id),
                (b"Colorspace", property::ValueType::Enum(values)) => {
                    let rgb = values.values().1.iter().find(|v| v.name().to_bytes() == b"BT2020_RGB")?;
                    space = Some((*id, rgb.value()));
                }
                (b"max bpc", property::ValueType::UnsignedRange(low, high)) if low <= 10 && high >= 10 => {
                    depth = Some((*id, *value));
                }
                _ => {}
            }
        }
        let (space, rgb) = space?;
        Some(Self { connector, reference: reference?, metadata: metadata?, space, rgb, depth })
    }

    /// After the pipe goes dark, leave ordinary colours for the next user of this connector.
    pub fn restore(self, card: &DrmDeviceFd) -> io::Result<()> {
        let mut request = AtomicModeReq::new();
        self.set(card, &mut request, false)?;
        card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request)
    }

    /// The caller owns the blob until the kernel has taken or refused the request.
    pub fn set(self, card: &DrmDeviceFd, request: &mut AtomicModeReq, pq: bool) -> io::Result<Option<u64>> {
        let blob = if pq {
            let property::Value::Blob(blob) = card.create_property_blob(&metadata())? else {
                return Err(io::Error::other("HDR metadata is no blob"));
            };
            Some(blob)
        } else {
            None
        };
        let connector = self.connector.into();
        request.add_raw_property(connector, self.metadata, blob.unwrap_or_default());
        request.add_raw_property(connector, self.space, if pq { self.rgb } else { 0 });
        if let Some((id, old)) = self.depth {
            request.add_raw_property(connector, id, if pq { 10 } else { old });
        }
        Ok(blob)
    }
}

/// Linux hdr_output_metadata, type 1, including its two trailing padding bytes. The primaries and D65
/// white point are in units of 1/50000. The content can be white all over.
fn metadata() -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[4] = 2; // SMPTE ST 2084
    let values = [35400_u16, 14600, 8500, 39850, 6550, 2300, 15635, 16450, 1600, 0, 1600, 1600];
    for (pair, value) in bytes[6..30].as_chunks_mut::<2>().0.iter_mut().zip(values) {
        pair.copy_from_slice(&value.to_ne_bytes());
    }
    bytes
}

/// The hardware only changes when crossing between SDR and PQ. The fade itself changes the shader.
#[derive(Default)]
pub struct Sunlight {
    pub panel: Option<Panel>,
    /// Both the first modeset and subsequent frames take encoded white, not physical panel nits.
    pub wanted: Option<f32>,
    pub active: Option<f32>,
    pub failed: bool,
}

impl Sunlight {
    pub fn request(&mut self, nits: Option<f32>) -> bool {
        let Some(panel) = self.panel else { return false };
        if nits.is_some_and(|value| !(BACKLIGHT..=PEAK).contains(&value)) {
            return false;
        }
        // At full backlight Aurora displays PQ 100 at 600 physical nits, so PQ 266.67 reaches 1600.
        self.wanted = nits.map(|value| panel.reference * value / BACKLIGHT);
        true
    }

    pub fn change(&self) -> Option<Panel> {
        self.panel.filter(|_| self.wanted.is_some() != self.active.is_some())
    }

    pub fn refused(&mut self) {
        self.wanted = self.active;
        self.failed = true;
    }
}

#[cfg(test)]
mod tests {
    use crate::report::Hdr;

    use super::*;

    #[test]
    fn only_a_built_in_apple_panel_that_takes_pq_and_reaches_the_peak() {
        let mut monitor = Monitor::fake("one", "eDP-1", 1, vec![]);
        monitor.identity.model = "Apple Panel".into();
        monitor.builtin = true;
        assert!(!eligible("apple", &monitor));
        let mut hdr = Hdr { pq: true, hlg: false, brightest: 1600., brightest_all_over: 0., darkest: 0. };
        monitor.hdr = Some(hdr);
        assert!(eligible("apple", &monitor));
        assert!(!eligible("amdgpu", &monitor));
        monitor.builtin = false;
        assert!(!eligible("apple", &monitor));
        monitor.builtin = true;
        hdr.brightest = 1000.;
        monitor.hdr = Some(hdr);
        assert!(!eligible("apple", &monitor));
        monitor.hdr = Some(Hdr { pq: false, hlg: true, brightest: 1600., ..hdr });
        assert!(!eligible("apple", &monitor));
    }

    #[test]
    fn only_a_change_of_encoding_needs_a_modeset_and_a_refusal_keeps_the_old_encoding() {
        use smithay::reexports::drm::control::from_u32;
        let mut display = Sunlight::default();
        assert!(!display.request(Some(600.)));
        display.panel = Some(Panel {
            connector: from_u32(1).unwrap(),
            reference: 100.,
            metadata: from_u32(2).unwrap(),
            space: from_u32(3).unwrap(),
            rgb: 9,
            depth: None,
        });
        for nits in [f32::NAN, f32::INFINITY, 599., 1601.] {
            assert!(!display.request(Some(nits)));
        }
        for value in [0, 3751, u64::MAX] {
            assert_eq!(reference_white(value), None);
        }
        for reference in [100, 203, 3750] {
            let white = reference_white(reference).unwrap();
            display.panel.as_mut().unwrap().reference = white;
            for physical in [600., 1000., 1600.] {
                assert!(display.request(Some(physical)));
                let signal = display.wanted.unwrap();
                assert!(signal <= 10000.);
                assert!((signal / white * 600. - physical).abs() < 0.001);
            }
        }
        display.panel.as_mut().unwrap().reference = 100.;
        assert!(display.request(Some(600.)));
        assert_eq!(display.wanted, Some(100.));
        assert!(display.change().is_some());
        display.refused();
        assert!(display.failed && display.wanted.is_none() && display.change().is_none());
        display.active = Some(100.);
        assert!(display.request(Some(1600.)));
        assert!(display.change().is_none());
        assert!(display.request(None));
        assert!(display.change().is_some());
        display.refused();
        assert_eq!(display.wanted, Some(100.));
        assert!(display.change().is_none());
    }

    #[test]
    fn the_kernel_gets_type_one_pq_with_a_peak_of_1600() {
        let blob = metadata();
        assert_eq!(&blob[..6], &[0, 0, 0, 0, 2, 0]);
        for at in [22, 26, 28] {
            assert_eq!(&blob[at..at + 2], &1600_u16.to_ne_bytes());
        }
        assert_eq!(&blob[30..], &[0, 0]);
    }
}
