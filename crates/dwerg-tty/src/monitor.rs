//! What hangs on a connector: which monitor it is, how large, and in which mode it is shown.

use std::{
    ffi::CStr,
    io,
    time::{Duration, Instant},
};

use dwerg_comp::output::Identity;
use dwerg_render::Rect;
use dwerg_settings::Display;
use libdisplay_info::{cta::CTA, info::Info};
use smithay::{
    backend::drm::DrmDeviceFd,
    reexports::drm::control::{
        AtomicCommitFlags, Device as _, Mode, ModeFlags, ModeTypeFlags, atomic::AtomicModeReq, connector, crtc,
        property,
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
    /// All that it says it has.
    listed: Vec<Mode>,
    /// The one that comes first whatever is said of it, for a test.
    wish: Option<Wish>,
    /// The pipes it can have.
    pub crtcs: Vec<crtc::Handle>,
    /// What the kernel says of a camera in the panel, in the pixels of the whole panel.
    cutout: Option<Cutout>,
    pub hdr: Option<Hdr>,
    /// Whether its rate can vary, if the driver says so.
    pub can_vary: Option<bool>,
    /// The lowest and the highest variable rate that it says it takes, in Hz.
    pub range: Option<(u32, u32)>,
    /// Whether its link has failed since its mode was set, so that it has to be set again.
    pub link_failed: bool,
    /// Whether the kernel lists no mode in the size that the monitor says is its own.
    pub lacks_own_size: bool,
}

/// What is on a connector.
#[derive(Clone, Debug)]
pub enum Found {
    Nothing,
    /// A headset for example, which is for one app and not for the desktop.
    NoDesktop,
    Monitor(Box<Monitor>),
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
    /// Puts its modes in the order that the settings ask for.
    pub fn order(&mut self, said: &Display) {
        self.modes = in_order(&self.listed, self.wish, said);
    }

    /// All modes that it says it has, and the one that is tried first whatever is said, if it lists none like that.
    pub fn listed(&self) -> Vec<Mode> {
        let made = self.wish.and(self.modes.first()).filter(|first| !self.listed.contains(first));
        self.listed.iter().chain(made).copied().collect()
    }

    /// What of it cannot be seen in a mode, in device pixels.
    pub fn notch(&self, mode: &Mode) -> Option<Rect> {
        self.cutout.and_then(|cutout| cutout.within(mode.size()))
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

/// The connectors that the kernel says something is on, without asking any monitor.
pub fn connected(card: &DrmDeviceFd) -> io::Result<Vec<connector::Handle>> {
    let all = card.resource_handles()?;
    let connected = all.connectors().iter().copied().filter(|connector| {
        // One that went between the two calls, as those of a dock do, is as good as not connected.
        let info = card.get_connector(*connector, false);
        info.is_ok_and(|info| info.state() == connector::State::Connected)
    });
    Ok(connected.collect())
}

/// Which connectors to ask what is on them, when something is on `now`. The kernel says that something is different, and not
/// what: some drivers only find out when they are asked. So those that were not known are asked first, and whether there
/// are more to ask is the second answer. Those that nothing is on any more need not be asked.
pub fn to_ask<T: PartialEq + Copy>(now: &[T], known: &[T], asked: &[T]) -> (Vec<T>, bool) {
    let (rest, news): (Vec<_>, Vec<_>) =
        now.iter().copied().filter(|it| !asked.contains(it)).partition(|it| known.contains(it));
    if news.is_empty() { (rest, false) } else { (news, !rest.is_empty()) }
}

/// How long a monitor may take until it says what its link carries, after another session has switched it off.
const WAKES: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_millis(100);

/// Asks what hangs on a connector now, and again for a while when the modes are not all there. A monitor that wakes up can
/// give its EDID before it says what its link carries. i915 then takes the slowest link there is, leaves out all modes that
/// this cannot carry, and does not look again. `is_short` is one that has been waited for before.
pub fn probe(
    card: &DrmDeviceFd,
    connector: connector::Handle,
    wish: impl Fn(&str) -> Option<Wish>,
    is_short: bool,
) -> Found {
    let began = Instant::now();
    loop {
        let found = ask(card, connector, &wish);
        let Found::Monitor(monitor) = &found else { return found };
        let waited = began.elapsed();
        if is_short || !monitor.lacks_own_size || waited >= WAKES {
            if monitor.lacks_own_size && !is_short {
                tracing::warn!(name = monitor.name, "the kernel lists no mode in the monitor's own size");
            }
            return found;
        }
        std::thread::sleep(AGAIN);
    }
}

/// This can take a tenth of a second and more, and holds the kernel's lock on all connectors meanwhile.
fn ask(card: &DrmDeviceFd, connector: connector::Handle, wish: impl Fn(&str) -> Option<Wish>) -> Found {
    let Ok(info) = card.get_connector(connector, true) else { return Found::Nothing };
    if info.state() != connector::State::Connected || info.interface() == connector::Interface::Writeback {
        return Found::Nothing;
    }
    let properties = properties(card, connector);
    let number = |name: &str| properties.iter().find(|(other, ..)| other == name).map(|(_, _, value)| *value);
    if number("non-desktop") == Some(1) {
        return Found::NoDesktop;
    }
    let blob = |name: &str| {
        let (_, kind, value) = properties.iter().find(|(other, ..)| other == name)?;
        let property::Value::Blob(blob) = kind.convert_value(*value) else { return None };
        card.get_property_blob(blob).ok().filter(|bytes| !bytes.is_empty())
    };
    let bytes = blob("EDID").unwrap_or_default();
    let edid = Info::parse_edid(&bytes).ok();
    let text = |read: fn(&Info) -> Option<String>| edid.as_ref().and_then(read).unwrap_or_default();
    let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
    // Of the monitors behind one cable, the way through the dock tells them apart.
    let path = blob("PATH").map(|bytes| String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_owned());
    let identity = Identity {
        maker: maker(text(Info::make)),
        model: text(Info::model),
        serial: text(Info::serial),
        connector: path.unwrap_or_else(|| name.clone()),
    };
    let encoders = info.encoders().iter().filter_map(|encoder| card.get_encoder(*encoder).ok());
    let all = card.resource_handles().ok();
    let pipes = encoders.filter_map(|encoder| Some(all.as_ref()?.filter_crtcs(encoder.possible_crtcs())));
    let mut crtcs = Vec::new();
    for crtc in pipes.flatten() {
        if !crtcs.contains(&crtc) {
            crtcs.push(crtc);
        }
    }
    use connector::Interface::{DSI, EmbeddedDisplayPort, LVDS};
    Found::Monitor(Box::new(Monitor {
        identity,
        millimetres: panel_size(
            info.size().unwrap_or_default(),
            edid.as_ref().and_then(|info| {
                let timing = info.edid()?.detailed_timing_defs().next()?;
                Some((timing.horiz_image_mm, timing.vert_image_mm))
            }),
        ),
        builtin: matches!(info.interface(), EmbeddedDisplayPort | LVDS | DSI),
        modes: in_order(info.modes(), wish(&name), &Display::default()),
        listed: info.modes().to_vec(),
        wish: wish(&name),
        crtcs,
        cutout: Cutout::read(card, &name),
        hdr: edid.as_ref().and_then(hdr),
        can_vary: number("vrr_capable").map(|is| is == 1),
        range: freesync(&bytes).or_else(|| edid.as_ref().and_then(range)),
        name,
        link_failed: number("link-status") == Some(FAILED),
        lacks_own_size: edid.as_ref().and_then(|edid| edid.edid()?.detailed_timing_defs().next()).is_some_and(|own| {
            let sizes = info.modes().iter().map(Mode::size);
            // The lines of an interlaced one are those of half a picture.
            !own.interlaced && lacks((own.horiz_video, own.vert_video), sizes)
        }),
    }))
}

fn lacks((width, height): (i32, i32), mut sizes: impl Iterator<Item = (u16, u16)>) -> bool {
    !sizes.any(|(w, h)| (i32::from(w), i32::from(h)) == (width, height))
}

/// `link-status` of a connector whose link has failed. It stays until somebody sets it back to 0.
const FAILED: u64 = 1;

/// The size of a picture, or zero when that is not known. Some monitors, televisions above all, have the ratio of their sides
/// in its place, in millimetres or in centimetres.
fn millimetres((width, height): (u32, u32)) -> (i32, i32) {
    let ratio = [(16, 9), (16, 10), (4, 3), (5, 4), (21, 9)];
    let is_ratio = |unit: u32| ratio.iter().any(|(w, h)| (w * unit, h * unit) == (width, height));
    if width == 0 || height == 0 || is_ratio(1) || is_ratio(10) { (0, 0) } else { (width as i32, height as i32) }
}

/// KMS sometimes rounds the active image to whole centimetres. Trust finer
/// timing dimensions only when both axes agree within that rounding error.
fn panel_size(reported: (u32, u32), detailed: Option<(i32, i32)>) -> (i32, i32) {
    let size = millimetres(reported);
    let Some((w, h)) = detailed else { return size };
    if size != (0, 0)
        && size.0 % 10 == 0
        && size.1 % 10 == 0
        && size.0.abs_diff(w) <= 5
        && size.1.abs_diff(h) <= 5
        && millimetres((w as u32, h as u32)) != (0, 0)
    {
        (w, h)
    } else {
        size
    }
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

/// The range in AMD's block of an EDID, which says more of a variable rate than that of the monitor's own does.
fn freesync(edid: &[u8]) -> Option<(u32, u32)> {
    let extensions = edid.as_chunks::<128>().0.iter().skip(1);
    for block in extensions.filter(|block| block[0] == CTA_TAG) {
        let mut rest = block.get(4..usize::from(block[2])).unwrap_or_default();
        while let Some((head, after)) = rest.split_first() {
            let Some((data, next)) = after.split_at_checked(usize::from(head & 0x1f)) else { break };
            if let (VENDOR, [0x1a, 0, 0, version, _, slowest @ 1..=u8::MAX, fastest, more @ ..]) = (head >> 5, data) {
                // The third version has room for more than 255 Hz, in up to three places.
                let fastest = match more {
                    [_, _, _, _, _, _, low, high, rest @ ..] if *version == 3 => {
                        let top = rest.get(5).map_or(0, |top| u32::from(top & 3) << 10);
                        u32::from(*low) | (u32::from(high & 3) << 8) | top
                    }
                    _ => u32::from(*fastest),
                };
                return (fastest > 0).then_some((u32::from(*slowest), fastest));
            }
            rest = next;
        }
    }
    None
}

const CTA_TAG: u8 = 2;
/// The kind of a data block that begins with the number of a maker.
const VENDOR: u8 = 3;

/// The range of a monitor's own.
fn range(of: &Info) -> Option<(u32, u32)> {
    let range = of.edid()?.display_descriptors().iter().find_map(|descriptor| descriptor.range_limits())?;
    let hertz = |rate| u32::try_from(rate).ok().filter(|hertz| *hertz > 0);
    Some((hertz(range.min_vert_rate_hz)?, hertz(range.max_vert_rate_hz)?))
}

fn properties(card: &DrmDeviceFd, connector: connector::Handle) -> Vec<(String, property::ValueType, u64)> {
    let Ok(set) = card.get_properties(connector) else { return Vec::new() };
    let named = set.iter().filter_map(|(id, value)| {
        let info = card.get_property(*id).ok()?;
        Some((info.name().to_string_lossy().into_owned(), info.value_type(), *value))
    });
    named.collect()
}

/// Whether a property of a connector or of its pipe is to be 0 before its mode is set: the HDR and the change of colours that
/// another session has left, or ours would be shown in them, and that its link had failed, which the kernel leaves to us to take
/// back.
fn is_reset(name: &CStr, value: u64) -> bool {
    match name.to_bytes() {
        b"HDR_OUTPUT_METADATA" | b"Colorspace" | b"GAMMA_LUT" | b"DEGAMMA_LUT" | b"CTM" => value != 0,
        b"link-status" => value == FAILED,
        _ => false,
    }
}

/// Takes away what is not to be there when a display is lit. Not while a probe goes on: the kernel's lock on the connectors is
/// needed.
pub fn reset(card: &DrmDeviceFd, connector: connector::Handle, crtc: crtc::Handle) -> io::Result<()> {
    let sets = [(connector.into(), card.get_properties(connector)?), (crtc.into(), card.get_properties(crtc)?)];
    let mut done = Ok(());
    // A driver that refuses one of the two still does the other: a link that has failed shows nothing until it is reset.
    for (of, set) in &sets {
        let (mut request, mut is_set) = (AtomicModeReq::new(), false);
        for (id, value) in set.iter().filter(|(_, value)| **value != 0) {
            let info = card.get_property(*id)?;
            if is_reset(info.name(), *value) {
                tracing::info!(property = ?info.name(), value, "this is taken off a display");
                request.add_raw_property(*of, *id, 0);
                is_set = true;
            }
        }
        if is_set {
            done = card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request).and(done);
        }
    }
    done
}

/// Frames in a thousand seconds.
pub fn rate(mode: &Mode) -> u64 {
    let total = u64::from(mode.hsync().2) * u64::from(mode.vsync().2);
    if total == 0 {
        return u64::from(mode.vrefresh()) * 1000;
    }
    (u64::from(mode.clock()) * 1_000_000 + total / 2) / total
}

/// Its rate in millionths of a hertz, rounded down.
pub fn exact_rate(mode: &Mode) -> u64 {
    let total = u64::from(mode.hsync().2) * u64::from(mode.vsync().2);
    (u64::from(mode.clock()) * 1_000_000_000).checked_div(total).unwrap_or(u64::from(mode.vrefresh()) * 1_000_000)
}

/// The size the monitor prefers at its highest rate comes first, then its lower rates, then smaller sizes: what is given
/// up when the driver has not enough room for the best one. Before all of them comes the one that the settings ask for, if
/// the monitor has it.
fn in_order(listed: &[Mode], wish: Option<Wish>, said: &Display) -> Vec<Mode> {
    let unusual = ModeFlags::INTERLACE | ModeFlags::DBLSCAN;
    let usual: Vec<_> = listed.iter().filter(|mode| !mode.flags().intersects(unusual)).copied().collect();
    let mut modes = usual.clone();
    let area = |mode: &Mode| u32::from(mode.size().0) * u32::from(mode.size().1);
    let preferred = modes.iter().find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED));
    let size = preferred.or_else(|| modes.iter().max_by_key(|mode| area(mode))).map(|mode| (mode.size(), area(mode)));
    if let Some((size, most)) = size {
        modes.retain(|mode| mode.size() == size || area(mode) < most);
        modes.sort_by_key(|mode| (mode.size() != size, std::cmp::Reverse((area(mode), rate(mode)))));
    }
    if let Some(first) = asked_for(&usual, modes.first(), said) {
        modes.retain(|mode| *mode != first);
        modes.insert(0, first);
    }
    if let Some((width, height, hertz)) = wish {
        let near = |mode: &Mode| mode.size() == (width, height) && rate(mode).abs_diff(u64::from(hertz) * 1000) < 500;
        modes.insert(0, modes.iter().copied().find(near).unwrap_or_else(|| made(width, height, hertz)));
    }
    modes
}

/// The mode that the settings ask for: of the size they say, or else of the best one, the one at their rate, or else at the
/// highest. None if they say nothing, or a size that is not there.
fn asked_for(listed: &[Mode], best: Option<&Mode>, said: &Display) -> Option<Mode> {
    if said.mode.is_none() && said.rate.is_none() {
        return None;
    }
    let size = said.mode.map_or(best?.size(), |size| (size.width, size.height));
    let of_size = || listed.iter().filter(|mode| mode.size() == size);
    // Half a hertz tells 59.94 from 60, which are often both there, by the nearer one, and takes one for the other.
    let off = |mode: &&Mode| said.rate.map_or(u64::MAX, |hertz| rate(mode).abs_diff((hertz * 1000.).round() as u64));
    let at_rate = of_size().min_by_key(off).filter(|mode| off(mode) < 500);
    at_rate.or_else(|| of_size().max_by_key(|mode| rate(mode))).copied()
}

/// A maker that no list has a name for, like AOC, comes as `PNP(AOC)`.
fn maker(name: String) -> String {
    let code = name.strip_prefix("PNP(").and_then(|rest| rest.strip_suffix(')'));
    code.map(str::to_owned).unwrap_or(name)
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
impl Monitor {
    /// One with as many modes as this, for tests that know no display.
    pub fn fake(serial: &str, connector: &str, modes: u16, crtcs: Vec<crtc::Handle>) -> Self {
        let identity = Identity {
            maker: "Maker".into(),
            model: "Model".into(),
            serial: serial.into(),
            connector: connector.into(),
        };
        let modes: Vec<_> = (0..modes).map(|n| made(1920 - n * 100, 1080, 60)).collect();
        Self {
            name: connector.into(),
            identity,
            millimetres: (0, 0),
            builtin: false,
            listed: modes.clone(),
            modes,
            wish: None,
            crtcs,
            cutout: None,
            hdr: None,
            can_vary: None,
            range: None,
            link_failed: false,
            lacks_own_size: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use dwerg_settings::Size;

    use super::*;

    #[test]
    fn only_a_matching_detailed_timing_refines_a_rounded_panel_size() {
        assert_eq!(panel_size((600, 340), Some((597, 336))), (597, 336));
        assert_eq!(panel_size((302, 196), Some((300, 200))), (302, 196));
        assert_eq!(panel_size((600, 340), Some((160, 90))), (600, 340));
        assert_eq!(panel_size((600, 340), None), (600, 340));
        assert_eq!(panel_size((0, 0), Some((597, 336))), (0, 0));
    }

    #[test]
    fn a_list_for_the_slowest_link_lacks_the_monitors_own_size() {
        let slowest = [(1024, 768), (800, 600), (720, 576)];
        assert!(lacks((2560, 2880), slowest.into_iter()));
        assert!(!lacks((2560, 2880), slowest.into_iter().chain([(2560, 2880)])));
        assert!(!lacks((1024, 768), slowest.into_iter()));
    }

    #[test]
    fn the_variable_rates_are_in_the_block_of_its_maker() {
        let mut edid = vec![0; 256];
        // From an ASUS PA278CGV: the formats, the sound, the speakers and the colours come before it.
        let blocks = [
            0x02, 0x03, 0x31, 0xf1, 0x48, 0x90, 0x04, 0x03, 0x12, 0x13, 0x1f, 0x40, 0x3f, 0x23, 0x09, 0x07, 0x07, 0x83,
            0x01, 0x00, 0x00, 0xe2, 0x00, 0x6a, 0x6d, 0x1a, 0x00, 0x00, 0x02, 0x09, 0x30, 0x90,
        ];
        edid[128..160].copy_from_slice(&blocks);
        assert_eq!(freesync(&edid), Some((48, 144)));
        edid[158] = 0;
        assert_eq!(freesync(&edid), None, "it does not say");
        edid[158] = 0x30;
        edid[152] = 0x7f;
        edid[130] = 0x20;
        assert_eq!(freesync(&edid), None, "longer than what it is in");
        assert_eq!((freesync(&edid[..128]), freesync(&[])), (None, None));
        let block = [0x1a, 0, 0, 3, 1, 48, 255, 0, 0, 0, 0, 0, 0, 0x68, 1];
        edid[128..132].copy_from_slice(&[2, 3, 20, 0]);
        edid[132] = 0x60 | block.len() as u8;
        edid[133..148].copy_from_slice(&block);
        assert_eq!(freesync(&edid), Some((48, 360)));
    }

    #[test]
    fn a_rate_is_not_rounded_up() {
        let mode = made(2560, 1440, 144);
        let (exact, rounded) = (exact_rate(&mode), rate(&mode));
        assert!((exact + 500) / 1000 == rounded && exact <= 144_000_000, "{exact} {rounded}");
    }

    #[test]
    fn a_ratio_is_no_size() {
        for ratio in [(16, 9), (160, 90), (160, 100), (16, 10), (0, 0), (600, 0)] {
            assert_eq!(millimetres(ratio), (0, 0), "{ratio:?}");
        }
        for size in [(597, 336), (344, 193), (155, 87), (1210, 680)] {
            assert_eq!(millimetres(size), (size.0 as i32, size.1 as i32));
        }
    }

    #[test]
    fn a_display_is_lit_without_what_another_session_or_a_failed_link_has_left() {
        let names = [c"HDR_OUTPUT_METADATA", c"GAMMA_LUT", c"link-status", c"max bpc"];
        assert_eq!(names.map(|name| is_reset(name, 1)), [true, true, true, false]);
        assert_eq!(names.map(|name| is_reset(name, 0)), [false; 4]);
    }

    #[test]
    fn a_new_connector_hides_no_other_change() {
        assert_eq!(to_ask(&[1, 2], &[1, 2], &[]), (vec![1, 2], false));
        assert_eq!(to_ask(&[1, 2, 3], &[1, 2], &[]), (vec![3], true));
        // The third is nothing after all, and the others still get their turn.
        assert_eq!(to_ask(&[1, 2, 3], &[1, 2], &[3]), (vec![1, 2], false));
        assert_eq!(to_ask(&[3], &[], &[]), (vec![3], false));
    }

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
        assert_eq!(
            names(&in_order(&modes, None, &Display::default())),
            expected,
            "nothing larger than what it prefers"
        );
    }

    #[test]
    fn what_the_settings_ask_for_comes_before_the_best_mode() {
        let modes = [
            listed(2560, 1440, 60, true),
            listed(3840, 2160, 30, false),
            listed(1920, 1080, 120, false),
            listed(1920, 1080, 60, false),
            listed(2560, 1440, 144, false),
        ];
        let best = [(2560, 1440, 144), (2560, 1440, 60), (1920, 1080, 120), (1920, 1080, 60)];
        let size = |width, height| Some(Size { width, height });
        for (mode, rate, first) in [
            (size(1920, 1080), None, Some((1920, 1080, 120))),
            (size(1920, 1080), Some(59.94), Some((1920, 1080, 60))),
            (size(1920, 1080), Some(75.), Some((1920, 1080, 120))),
            (None, Some(60.), Some((2560, 1440, 60))),
            // It is larger than what the monitor prefers, and the user wants it.
            (size(3840, 2160), None, Some((3840, 2160, 30))),
            (size(800, 600), Some(60.), None),
            (None, None, None),
        ] {
            let said = Display { mode, rate, ..Display::default() };
            let all = names(&in_order(&modes, None, &said));
            let then = best.into_iter().filter(|mode| Some(*mode) != first);
            assert_eq!(all, first.into_iter().chain(then).collect::<Vec<_>>(), "{mode:?} at {rate:?}");
        }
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
    fn a_maker_without_a_name_is_called_by_its_code() {
        assert_eq!(["PNP(AOC)", "LG Electronics", ""].map(|name| maker(name.into())), ["AOC", "LG Electronics", ""]);
    }

    #[test]
    fn a_mode_nobody_lists_is_made() {
        let modes = in_order(&[listed(1024, 768, 60, true)], Some((1920, 1080, 144)), &Display::default());
        assert_eq!(names(&modes), [(1920, 1080, 144), (1024, 768, 60)]);
        assert!(rate(&modes[0]).abs_diff(144_000) < 5, "{}", rate(&modes[0]));
    }
}
