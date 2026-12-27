//! Whether the driver would have a set of displays, all of them together. It is asked with a commit that only tests, so nothing
//! is lit or dark for it. What it answers is worth as much as the driver's own check: a link that does not hold a mode, or a
//! commit that fails in the hardware, is only seen when the mode is set.

use std::io;

use smithay::{
    backend::drm::DrmDeviceFd,
    reexports::drm::control::{
        AtomicCommitFlags, Device as _, Mode, PlaneType, RawResourceHandle, atomic::AtomicModeReq, connector, crtc,
        framebuffer, plane, property,
    },
};

use crate::{sunlight::Panel, work::Black};

/// What becomes of one display. Those that stay as they are need no word.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub connector: connector::Handle,
    /// With this mode on this pipe, or without a picture.
    pub mode: Option<(crtc::Handle, Mode)>,
    /// The pipe it has now.
    pub now: Option<crtc::Handle>,
}

/// A commit in the making, and what the kernel only needs until it has answered.
pub struct Question<'a> {
    card: &'a DrmDeviceFd,
    request: AtomicModeReq,
    blobs: Vec<u64>,
    pictures: Vec<Black>,
}

impl Drop for Question<'_> {
    fn drop(&mut self) {
        for blob in &self.blobs {
            let _ = self.card.destroy_property_blob(*blob);
        }
    }
}

impl Question<'_> {
    fn set(
        &mut self,
        of: RawResourceHandle,
        all: &[(property::Handle, String)],
        name: &str,
        to: u64,
    ) -> io::Result<()> {
        let found = all.iter().find(|(_, other)| other == name);
        let (property, _) = found.ok_or_else(|| io::Error::other(format!("the driver has no {name}")))?;
        self.request.add_raw_property(of, *property, to);
        Ok(())
    }

    fn show(&mut self, want: &Want) -> io::Result<()> {
        let of = names(self.card, want.connector)?;
        let pipe = want.mode.map_or(0, |(crtc, _)| u32::from(crtc).into());
        self.set(want.connector.into(), &of, "CRTC_ID", pipe)
    }

    fn pipe(&mut self, crtc: crtc::Handle, mode: Option<Mode>) -> io::Result<()> {
        let of = names(self.card, crtc)?;
        let mode = match mode {
            Some(mode) => {
                let property::Value::Blob(blob) = self.card.create_property_blob(&mode)? else {
                    return Err(io::Error::other("a mode is no blob"));
                };
                self.blobs.push(blob);
                blob
            }
            None => 0,
        };
        self.set(crtc.into(), &of, "MODE_ID", mode)?;
        self.set(crtc.into(), &of, "ACTIVE", (mode != 0).into())
    }

    fn empty(&mut self, plane: plane::Handle) -> io::Result<()> {
        let of = names(self.card, plane)?;
        self.set(plane.into(), &of, "FB_ID", 0)?;
        self.set(plane.into(), &of, "CRTC_ID", 0)
    }

    fn fill(&mut self, plane: plane::Handle, crtc: crtc::Handle, mode: Mode) -> io::Result<()> {
        let black = Black::new(self.card.clone(), mode.size())?;
        let picture = black.picture();
        self.pictures.push(black);
        self.frame(plane, crtc, mode, picture)
    }

    fn frame(
        &mut self,
        plane: plane::Handle,
        crtc: crtc::Handle,
        mode: Mode,
        picture: framebuffer::Handle,
    ) -> io::Result<()> {
        let (width, height) = mode.size();
        let picture = u32::from(picture).into();
        let of = names(self.card, plane)?;
        let (width, height) = (u64::from(width), u64::from(height));
        for (name, to) in [
            ("FB_ID", picture),
            ("CRTC_ID", u32::from(crtc).into()),
            ("SRC_X", 0),
            ("SRC_Y", 0),
            // In parts of a pixel, 65,536 to one.
            ("SRC_W", width << 16),
            ("SRC_H", height << 16),
            ("CRTC_X", 0),
            ("CRTC_Y", 0),
            ("CRTC_W", width),
            ("CRTC_H", height),
        ] {
            self.set(plane.into(), &of, name, to)?;
        }
        Ok(())
    }
}

fn names<H>(card: &DrmDeviceFd, of: H) -> io::Result<Vec<(property::Handle, String)>>
where
    H: smithay::reexports::drm::control::ResourceHandle,
{
    let set = card.get_properties(of)?;
    let name = |(id, _): (&property::Handle, &u64)| {
        Some((*id, card.get_property(*id).ok()?.name().to_string_lossy().into_owned()))
    };
    Ok(set.iter().filter_map(name).collect())
}

struct Plane {
    handle: plane::Handle,
    is_primary: bool,
    now: Option<crtc::Handle>,
    pipes: Vec<crtc::Handle>,
}

fn planes(card: &DrmDeviceFd) -> io::Result<Vec<Plane>> {
    let all = card.resource_handles()?;
    let plane = |handle| {
        let info = card.get_plane(handle)?;
        let set = card.get_properties(handle)?;
        let is_primary = set.iter().any(|(id, value)| {
            *value == PlaneType::Primary as u64
                && card.get_property(*id).is_ok_and(|property| property.name().to_bytes() == b"type")
        });
        Ok(Plane { handle, is_primary, now: info.crtc(), pipes: all.filter_crtcs(info.possible_crtcs()) })
    };
    card.plane_handles()?.into_iter().map(plane).collect()
}

/// Asks the driver. With `plain` the displays that stay have only their own picture, as they do when another one needs the
/// room.
pub fn ask(card: &DrmDeviceFd, wants: &[Want], plain: bool) -> io::Result<()> {
    let mut question = Question { card, request: AtomicModeReq::new(), blobs: Vec::new(), pictures: Vec::new() };
    let on: Vec<_> = wants.iter().filter_map(|want| want.mode).collect();
    let is_on = |crtc: &crtc::Handle| on.iter().any(|(other, _)| other == crtc);
    let off: Vec<_> = wants.iter().filter_map(|want| want.now).filter(|crtc| !is_on(crtc)).collect();
    for want in wants {
        question.show(want)?;
    }
    for crtc in &off {
        question.pipe(*crtc, None)?;
    }
    let planes = planes(card)?;
    let mut filled = Vec::new();
    for (crtc, mode) in &on {
        question.pipe(*crtc, Some(*mode))?;
        let fits = |plane: &&Plane| {
            plane.is_primary
                && plane.pipes.contains(crtc)
                && plane.now.is_none_or(|now| now == *crtc)
                && !filled.contains(&plane.handle)
        };
        let plane = planes.iter().filter(fits).max_by_key(|plane| plane.now == Some(*crtc));
        let plane = plane.ok_or_else(|| io::Error::other("a pipe has no plane"))?.handle;
        question.fill(plane, *crtc, *mode)?;
        filled.push(plane);
    }
    for plane in planes.iter().filter(|plane| !filled.contains(&plane.handle)) {
        let Some(now) = plane.now else { continue };
        if off.contains(&now) || is_on(&now) || (plain && !plane.is_primary) {
            question.empty(plane.handle)?;
        }
    }
    let request = std::mem::take(&mut question.request);
    card.atomic_commit(AtomicCommitFlags::TEST_ONLY | AtomicCommitFlags::ALLOW_MODESET, request)
}

/// The first frame in the new colour space. The previous frame may have used scanout, scaling,
/// a hardware cursor or overlays. None may remain when the panel changes how it reads pixels.
pub fn colour(
    card: &DrmDeviceFd,
    panel: Panel,
    crtc: crtc::Handle,
    primary: plane::Handle,
    mode: Mode,
    picture: framebuffer::Handle,
    pq: bool,
) -> io::Result<Question<'_>> {
    let mut question = Question { card, request: AtomicModeReq::new(), blobs: Vec::new(), pictures: Vec::new() };
    for plane in card.plane_handles()? {
        if plane != primary && card.get_plane(plane)?.crtc() == Some(crtc) {
            question.empty(plane)?;
        }
    }
    question.frame(primary, crtc, mode, picture)?;
    for (id, name) in names(card, primary)? {
        let value = match name.as_str() {
            "rotation" => 1,
            "FB_DAMAGE_CLIPS" => 0,
            _ => continue,
        };
        question.request.add_raw_property(primary.into(), id, value);
    }
    if let Some(blob) = panel.set(card, &mut question.request, pq)? {
        question.blobs.push(blob);
    }
    card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET | AtomicCommitFlags::TEST_ONLY, question.request.clone())?;
    Ok(question)
}

impl Question<'_> {
    /// Only after checking again whether the session was locked during the test.
    pub fn commit(mut self) -> io::Result<()> {
        let request = std::mem::take(&mut self.request);
        self.card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET | AtomicCommitFlags::PAGE_FLIP_EVENT, request)
    }
}

/// Switches every pipe of a card off, for a session that leaves. What was on them is not seen any more when it is back from
/// this.
pub fn go_dark(card: &DrmDeviceFd, panel: Option<Panel>) -> io::Result<()> {
    let mut request = AtomicModeReq::new();
    for crtc in card.resource_handles()?.crtcs() {
        if card.get_crtc(*crtc)?.mode().is_none() {
            continue;
        }
        let of = names(card, *crtc)?;
        let active =
            of.iter().find(|(_, name)| name == "ACTIVE").ok_or_else(|| io::Error::other("no pipe goes off"))?;
        request.add_raw_property((*crtc).into(), active.0, 0);
    }
    if let Some(panel) = panel {
        let mut restore = request.clone();
        panel.set(card, &mut restore, false)?;
        match card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, restore) {
            Ok(()) => return Ok(()),
            Err(error) => tracing::warn!(%error, "switching off without clearing the HDR metadata"),
        }
    }
    card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request)
}
