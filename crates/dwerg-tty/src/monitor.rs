//! What hangs on a connector: which monitor it is, how large, and in which mode it is shown.

use std::io;

use dwerg_comp::output::Identity;
use dwerg_render::Rect;
use libdisplay_info::{cta::CTA, info::Info};
use smithay::{
    backend::drm::DrmDeviceFd,
    reexports::drm::control::{
        AtomicCommitFlags, Device as _, Mode, ModeFlags, ModeTypeFlags, atomic::AtomicModeReq, connector, property,
    },
};

use crate::report::Hdr;

/// A size in pixels and a rate in hertz, `1920x1080@144`.
pub type Wish = (u16, u16, u32);

/// A monitor that is connected.
#[derive(Clone, Debug)]
pub struct Monitor {
    /// The connector's name, `eDP-1`.
    pub name: String,
    /// Which one it is.
    pub identity: Identity,
    /// Width and height, or zero.
    pub millimetres: (i32, i32),
    /// Whether it is the laptop's own.
    pub builtin: bool,
    /// The modes to try, the best one first.
    pub modes: Vec<Mode>,
    /// What the kernel says of a camera in the panel, in the pixels of the whole panel.
    cutout: Option<Cutout>,
    pub hdr: Option<Hdr>,
    /// Whether its link has failed since its mode was set, so that it has to be set again.
    pub link_failed: bool,
}

/// Where a panel has a hole, from `cutout_geometry` of its connector.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cutout {
    panel: (u32, u32),
    /// Left, top, width and height.
    hole: [u32; 4],
    /// The rows at the top that a mode without the hole leaves out.
    rows: u32,
}

impl Cutout {
    fn read(card: &DrmDeviceFd, connector: &str) -> Option<Self> {
        let number = card.dev_id().ok()?;
        let dir = format!("/sys/dev/char/{}:{}", rustix::fs::major(number), rustix::fs::minor(number));
        let ours = |name: &str| name.split_once('-').is_some_and(|(_, name)| name == connector);
        let mut entries = std::fs::read_dir(dir).ok()?.flatten();
        let entry = entries.find(|entry| entry.file_name().to_str().is_some_and(ours))?;
        Self::parse(&std::fs::read_to_string(entry.path().join("cutout_geometry")).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let numbers: Vec<u32> = text.split_whitespace().map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let &[width, height, x, y, w, h, _, _, rows] = numbers.as_slice() else { return None };
        (width > 0 && height > rows).then_some(Self { panel: (width, height), hole: [x, y, w, h], rows })
    }

    /// Its place in the pixels of a mode, or none when the mode leaves its rows out.
    fn within(&self, (width, height): (u16, u16)) -> Option<Rect> {
        let scale = f64::from(width) / f64::from(self.panel.0);
        let is_whole = (f64::from(self.panel.1) * scale - f64::from(height)).abs() < 2.;
        let [x, y, w, h] = self.hole.map(|side| f64::from(side) * scale);
        (is_whole && w > 0. && h > 0.).then(|| Rect::new(x, y, w, h))
    }
}

impl Monitor {
    /// What of it cannot be seen in a mode, in device pixels.
    pub fn notch(&self, mode: &Mode) -> Option<Rect> {
        self.cutout.and_then(|cutout| cutout.within(mode.size()))
    }

    /// Whether both are the same monitor in the same place, whose link has not failed.
    pub fn stays(&self, new: &Self) -> bool {
        self.identity == new.identity && !new.link_failed
    }

    /// The scale that suits its size: 109 pixels to an inch are one on a desk, 127 on a laptop, which is nearer.
    pub fn scale(&self, mode: &Mode) -> f64 {
        let (width, _) = self.millimetres;
        if width == 0 {
            return 1.;
        }
        let dots = f64::from(mode.size().0) * 25.4 / f64::from(width);
        ((dots / if self.builtin { 127. } else { 109. } * 4.).round() / 4.).clamp(1., 4.)
    }
}

/// All connectors as the kernel has them in mind, and whether something is connected, without asking any monitor.
pub fn connected(card: &DrmDeviceFd) -> io::Result<Vec<(connector::Handle, bool)>> {
    let all = card.resource_handles()?;
    let known = all.connectors().iter().filter_map(|connector| {
        // One that went between the two calls, as those of a dock do, is as good as not connected.
        let info = card.get_connector(*connector, false).ok()?;
        Some((*connector, info.state() == connector::State::Connected))
    });
    Ok(known.collect())
}

/// Asks what hangs on a connector now. This can take a tenth of a second and more, and holds the kernel's lock on all
/// connectors meanwhile.
pub fn probe(card: &DrmDeviceFd, connector: connector::Handle, wish: impl Fn(&str) -> Option<Wish>) -> Option<Monitor> {
    let info = card.get_connector(connector, true).ok()?;
    if info.state() != connector::State::Connected || info.interface() == connector::Interface::Writeback {
        return None;
    }
    let properties = properties(card, connector);
    let number = |name: &str| properties.iter().find(|(other, ..)| other == name).map(|(_, _, value)| *value);
    if number("non-desktop") == Some(1) {
        return None;
    }
    let blob = |name: &str| {
        let (_, kind, value) = properties.iter().find(|(other, ..)| other == name)?;
        let property::Value::Blob(blob) = kind.convert_value(*value) else { return None };
        card.get_property_blob(blob).ok().filter(|bytes| !bytes.is_empty())
    };
    let edid = blob("EDID").and_then(|bytes| Info::parse_edid(&bytes).ok());
    let text = |read: fn(&Info) -> Option<String>| edid.as_ref().and_then(read).unwrap_or_default();
    let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
    // Of the monitors behind one cable, the way through the dock tells them apart.
    let path = blob("PATH").map(|bytes| String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_owned());
    let identity = Identity {
        maker: text(Info::make),
        model: text(Info::model),
        serial: text(Info::serial),
        connector: path.unwrap_or_else(|| name.clone()),
    };
    use connector::Interface::{DSI, EmbeddedDisplayPort, LVDS};
    Some(Monitor {
        identity,
        millimetres: info.size().map_or((0, 0), |(width, height)| (width as i32, height as i32)),
        builtin: matches!(info.interface(), EmbeddedDisplayPort | LVDS | DSI),
        modes: in_order(info.modes(), wish(&name)),
        cutout: Cutout::read(card, &name),
        hdr: edid.as_ref().and_then(hdr),
        name,
        link_failed: number("link-status") == Some(1),
    })
}

fn hdr(of: &Info) -> Option<Hdr> {
    let edid = of.edid()?;
    let mut parts = edid.extensions().iter().filter_map(CTA::from_extension);
    let block = parts.find_map(|part| part.data_blocks().iter().find_map(|block| block.hdr_static_metadata()))?;
    let takes = block.eotfs.filter(|takes| takes.pq || takes.hlg)?;
    Some(Hdr {
        pq: takes.pq,
        hlg: takes.hlg,
        brightest: block.desired_content_max_luminance.unwrap_or_default(),
        brightest_all_over: block.desired_content_max_frame_avg_luminance.unwrap_or_default(),
        darkest: block.desired_content_min_luminance.unwrap_or_default(),
    })
}

fn properties(card: &DrmDeviceFd, connector: connector::Handle) -> Vec<(String, property::ValueType, u64)> {
    let Ok(set) = card.get_properties(connector) else { return Vec::new() };
    let named = set.iter().filter_map(|(id, value)| {
        let info = card.get_property(*id).ok()?;
        Some((info.name().to_string_lossy().into_owned(), info.value_type(), *value))
    });
    named.collect()
}

/// Takes away the HDR that another session has left on a display, or ours would be shown far too bright. Not while a probe
/// goes on: the kernel's lock on the connectors is needed.
pub fn without_hdr(card: &DrmDeviceFd, connector: connector::Handle) -> io::Result<()> {
    let set = card.get_properties(connector)?;
    let mut request = AtomicModeReq::new();
    let mut is_set = false;
    for (id, value) in set.iter().filter(|(_, value)| **value != 0) {
        let info = card.get_property(*id)?;
        // The default of both is 0.
        if [c"HDR_OUTPUT_METADATA", c"Colorspace"].contains(&info.name()) {
            tracing::info!(property = ?info.name(), value, "another session has left this on a display");
            request.add_raw_property(connector.into(), *id, 0);
            is_set = true;
        }
    }
    if is_set { card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request) } else { Ok(()) }
}

/// Frames in a thousand seconds.
pub fn rate(mode: &Mode) -> u64 {
    let total = u64::from(mode.hsync().2) * u64::from(mode.vsync().2);
    if total == 0 {
        return u64::from(mode.vrefresh()) * 1000;
    }
    (u64::from(mode.clock()) * 1_000_000 + total / 2) / total
}

/// The size the monitor prefers at its highest rate comes first, then its lower rates, then smaller sizes: what is given
/// up when the driver has not enough room for the best one.
fn in_order(listed: &[Mode], wish: Option<Wish>) -> Vec<Mode> {
    let unusual = ModeFlags::INTERLACE | ModeFlags::DBLSCAN;
    let mut modes: Vec<_> = listed.iter().filter(|mode| !mode.flags().intersects(unusual)).copied().collect();
    let area = |mode: &Mode| u32::from(mode.size().0) * u32::from(mode.size().1);
    let preferred = modes.iter().find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED));
    let size = preferred.or_else(|| modes.iter().max_by_key(|mode| area(mode))).map(|mode| (mode.size(), area(mode)));
    if let Some((size, most)) = size {
        modes.retain(|mode| mode.size() == size || area(mode) < most);
        modes.sort_by_key(|mode| (mode.size() != size, std::cmp::Reverse((area(mode), rate(mode)))));
    }
    if let Some((width, height, hertz)) = wish {
        let near = |mode: &Mode| mode.size() == (width, height) && rate(mode).abs_diff(u64::from(hertz) * 1000) < 500;
        modes.insert(0, modes.iter().copied().find(near).unwrap_or_else(|| made(width, height, hertz)));
    }
    modes
}

/// A mode that no monitor lists, with the short blanks flat panels take.
fn made(width: u16, height: u16, hertz: u32) -> Mode {
    let (across, down) = (width + 160, height + 40);
    let mut name = [0; 32];
    for (to, from) in name.iter_mut().zip(format!("{width}x{height}").bytes().take(31)) {
        *to = from as _;
    }
    Mode::from(drm_ffi::drm_mode_modeinfo {
        clock: (u64::from(across) * u64::from(down) * u64::from(hertz) / 1000) as u32,
        hdisplay: width,
        hsync_start: width + 48,
        hsync_end: width + 80,
        htotal: across,
        hskew: 0,
        vdisplay: height,
        vsync_start: height + 3,
        vsync_end: height + 9,
        vtotal: down,
        vscan: 0,
        vrefresh: hertz,
        flags: ModeFlags::PHSYNC.bits() | ModeFlags::NVSYNC.bits(),
        type_: ModeTypeFlags::USERDEF.bits(),
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(width: u16, height: u16, hertz: u32, preferred: bool) -> Mode {
        let mut raw = drm_ffi::drm_mode_modeinfo::from(made(width, height, hertz));
        raw.type_ = if preferred { ModeTypeFlags::PREFERRED.bits() } else { ModeTypeFlags::DRIVER.bits() };
        Mode::from(raw)
    }

    fn names(modes: &[Mode]) -> Vec<(u16, u16, u32)> {
        modes.iter().map(|mode| (mode.size().0, mode.size().1, mode.vrefresh())).collect()
    }

    #[test]
    fn the_preferred_size_comes_at_its_highest_rate_and_then_what_is_less() {
        let modes = [
            listed(2560, 1440, 60, true),
            listed(3840, 2160, 30, false),
            listed(1920, 1080, 120, false),
            listed(2560, 1440, 144, false),
        ];
        let expected = [(2560, 1440, 144), (2560, 1440, 60), (1920, 1080, 120)];
        assert_eq!(names(&in_order(&modes, None)), expected, "nothing larger than what it prefers");
    }

    #[test]
    fn the_notch_is_where_the_mode_has_it() {
        let cutout = Cutout::parse("3024 1964 1328 0 368 63 0 20 74\n").unwrap();
        assert_eq!(cutout.within((3024, 1964)), Some(Rect::new(1328., 0., 368., 63.)));
        assert_eq!(cutout.within((1512, 982)), Some(Rect::new(664., 0., 184., 31.5)));
        assert_eq!(cutout.within((3024, 1890)), None, "a mode without its rows");
        assert_eq!(Cutout::parse("3024 1964"), None);
    }

    #[test]
    fn a_mode_nobody_lists_is_made() {
        let modes = in_order(&[listed(1024, 768, 60, true)], Some((1920, 1080, 144)));
        assert_eq!(names(&modes), [(1920, 1080, 144), (1024, 768, 60)]);
        assert!(rate(&modes[0]).abs_diff(144_000) < 5, "{}", rate(&modes[0]));
    }
}
