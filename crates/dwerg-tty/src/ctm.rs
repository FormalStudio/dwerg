//! What a pipe makes of the colours of its picture: a table, a matrix and a table, of which a driver has all, some or none.
//!
//! They change in a commit of their own, between two frames, for the kernel takes one commit for a pipe at a time.

use std::{io, os::fd::AsFd as _, sync::Arc};

use dwerg_comp::color::{Able, Colour, Pipeline, Table, icc::Matrix};
use rustix::io::Errno;
use smithay::{
    backend::drm::DrmDeviceFd,
    reexports::drm::control::{AtomicCommitFlags, Device as _, atomic::AtomicModeReq, crtc, property},
};

/// More than any driver has. One that says more is not believed.
const MOST: u64 = 1 << 16;

/// The parts that a pipe has.
#[derive(Clone, Copy, Debug, Default)]
struct Parts {
    degamma: Option<property::Handle>,
    matrix: Option<property::Handle>,
    gamma: Option<property::Handle>,
    able: Able,
}

impl Parts {
    fn find(card: &DrmDeviceFd, crtc: crtc::Handle) -> io::Result<Self> {
        let (mut parts, mut sizes) = (Self::default(), (0, 0));
        for (id, value) in card.get_properties(crtc)?.iter() {
            match card.get_property(*id)?.name().to_bytes() {
                b"DEGAMMA_LUT" => parts.degamma = Some(*id),
                b"DEGAMMA_LUT_SIZE" => sizes.0 = *value,
                b"CTM" => parts.matrix = Some(*id),
                b"GAMMA_LUT" => parts.gamma = Some(*id),
                b"GAMMA_LUT_SIZE" => sizes.1 = *value,
                _ => {}
            }
        }
        let entries = |table: Option<_>, size: u64| {
            let is_usable = table.is_some() && (2..=MOST).contains(&size);
            if is_usable { size as usize } else { 0 }
        };
        parts.able = Able {
            degamma: entries(parts.degamma, sizes.0),
            matrix: parts.matrix.is_some(),
            gamma: entries(parts.gamma, sizes.1),
        };
        Ok(parts)
    }

    fn commit(
        &self,
        card: &DrmDeviceFd,
        crtc: crtc::Handle,
        to: &Pipeline,
        flags: AtomicCommitFlags,
    ) -> io::Result<()> {
        let mut blobs = Blobs { card, all: Vec::new() };
        let mut request = AtomicModeReq::new();
        let bytes = [to.degamma.as_ref().map(entries), to.matrix.as_ref().map(fixed), to.gamma.as_ref().map(entries)];
        for (part, bytes) in [self.degamma, self.matrix, self.gamma].into_iter().zip(bytes) {
            let Some(part) = part else { continue };
            let blob = bytes.map(|bytes| blobs.add(bytes)).transpose()?;
            request.add_raw_property(crtc.into(), part, blob.unwrap_or_default());
        }
        card.atomic_commit(flags, request)
    }
}

/// The kernel keeps what a pipe uses, so ours go when they have been handed over.
struct Blobs<'a> {
    card: &'a DrmDeviceFd,
    all: Vec<u64>,
}

impl Blobs<'_> {
    fn add(&mut self, mut bytes: Vec<u8>) -> io::Result<u64> {
        let blob = drm_ffi::mode::create_property_blob(self.card.as_fd(), &mut bytes)?.blob_id.into();
        self.all.push(blob);
        Ok(blob)
    }
}

impl Drop for Blobs<'_> {
    fn drop(&mut self) {
        for blob in &self.all {
            let _ = self.card.destroy_property_blob(*blob);
        }
    }
}

/// `struct drm_color_lut` for each entry: red, green, blue and nothing.
fn entries(table: &Table) -> Vec<u8> {
    table.iter().flat_map(|[red, green, blue]| [*red, *green, *blue, 0]).flat_map(u16::to_ne_bytes).collect()
}

/// `struct drm_color_ctm`: 31 bits before the point and 32 after it, with a sign of its own in place of a complement.
fn fixed(matrix: &Matrix) -> Vec<u8> {
    let number = |value: &f64| {
        let size = (value.abs() * f64::from(1_u32 << 31) * 2.).round() as u64;
        if *value < 0. && size > 0 { size | 1 << 63 } else { size }
    };
    matrix.iter().flatten().map(number).flat_map(u64::to_ne_bytes).collect()
}

/// The colour of a pipe.
#[derive(Default)]
pub struct Tint {
    parts: Option<Parts>,
    /// What it has. None where that is not known.
    active: Option<Arc<Colour>>,
    /// What it gets with the next refresh.
    on_way: Option<Arc<Colour>>,
    /// What its driver would not have.
    refused: Option<Arc<Colour>>,
    /// A frame was to be drawn meanwhile.
    pub owes: bool,
}

impl Tint {
    /// It was lit, for which all of this was taken off.
    pub fn lit(&mut self) {
        *self = Self { parts: self.parts, active: Some(Arc::default()), ..Self::default() };
    }

    /// Nobody will hear of what was on its way.
    pub fn lost(&mut self) {
        if self.on_way.take().is_some() {
            self.active = None;
        }
    }

    /// Whether the kernel has a commit of this and takes no frame.
    pub fn is_on_way(&self) -> bool {
        self.on_way.is_some()
    }

    /// The pipe has shown its next picture. Says whether that was with a change of this.
    pub fn landed(&mut self) -> bool {
        let landed = self.on_way.take();
        let is_ours = landed.is_some();
        self.active = landed.or(self.active.take());
        is_ours
    }

    fn wants(&self, colour: &Arc<Colour>) -> bool {
        let is = |other: &Option<Arc<Colour>>| other.as_ref().is_some_and(|other| other == colour);
        !self.is_on_way() && !is(&self.active) && !is(&self.refused)
    }

    /// Hands a colour over, if it is another one than it has. Says whether the kernel tells of it.
    pub fn show(&mut self, card: &DrmDeviceFd, crtc: crtc::Handle, name: &str, colour: &Arc<Colour>) -> bool {
        if !self.wants(colour) {
            return false;
        }
        let parts = *self.parts.get_or_insert_with(|| {
            let parts = Parts::find(card, crtc).inspect_err(|error| tracing::warn!(%error, name, "it has no colours"));
            let parts = parts.unwrap_or_default();
            tracing::info!(name, able = ?parts.able, "what a display can do with colours");
            parts
        });
        let pipeline = |colour: &Colour| colour.pipeline(parts.able);
        let to = pipeline(colour);
        if self.active.as_ref().is_some_and(|active| pipeline(active) == to) {
            self.active = Some(colour.clone());
            return false;
        }
        match parts.commit(card, crtc, &to, AtomicCommitFlags::NONBLOCK | AtomicCommitFlags::PAGE_FLIP_EVENT) {
            Ok(()) => {
                self.on_way = Some(colour.clone());
                true
            }
            // Something else is on its way there. It is tried again after that.
            Err(error) if error.raw_os_error() == Some(Errno::BUSY.raw_os_error()) => false,
            Err(error) => {
                tracing::warn!(%error, name, "a display keeps its colours");
                self.refused = Some(colour.clone());
                false
            }
        }
    }

    /// Takes all of it off, for whoever has the display next. It waits for the kernel.
    pub fn clear(&mut self, card: &DrmDeviceFd, crtc: crtc::Handle) {
        let is_plain = self.active.as_ref().is_some_and(|active| active.is_plain());
        if let Some(parts) = &self.parts
            && (!is_plain || self.is_on_way())
        {
            let done = parts.commit(card, crtc, &Pipeline::default(), AtomicCommitFlags::empty());
            if let Err(error) = done {
                tracing::warn!(%error, "the colours of a display stay");
            }
            self.active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers<const N: usize>(bytes: &[u8]) -> Vec<[u8; N]> {
        bytes.as_chunks().0.to_vec()
    }

    #[test]
    fn a_matrix_is_as_the_kernel_reads_it() {
        let bytes = fixed(&[[1., 0.5, 0.], [-0.25, 2., -0.], [0., 0., 0.75]]);
        let one = 1_u64 << 32;
        let expected = [one, one / 2, 0, (1 << 63) | (one / 4), one * 2, 0, 0, 0, one / 4 * 3];
        assert_eq!(numbers(&bytes).into_iter().map(u64::from_ne_bytes).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_table_is_as_the_kernel_reads_it() {
        let bytes = entries(&vec![[1, 2, 3], [65_535, 0, 256]]);
        assert_eq!(
            numbers(&bytes).into_iter().map(u16::from_ne_bytes).collect::<Vec<_>>(),
            [1, 2, 3, 0, 65_535, 0, 256, 0]
        );
    }

    #[test]
    fn a_colour_is_handed_over_once_and_again_when_it_may_be_lost() {
        let colour = |blue| Arc::new(Colour { gains: [1., 1., blue], profile: None });
        let (plain, warm) = (Arc::<Colour>::default(), colour(0.5));
        let mut tint = Tint::default();
        assert!(tint.wants(&plain), "nobody knows what was on it");
        tint.lit();
        assert!(!tint.wants(&plain) && tint.wants(&warm));
        assert!(!tint.landed(), "that was a frame");
        tint.on_way = Some(warm.clone());
        assert!(!tint.wants(&plain), "the kernel takes no other one now");
        assert!(tint.landed() && !tint.wants(&colour(0.5)) && tint.wants(&plain));
        tint.on_way = Some(plain.clone());
        tint.lost();
        assert!(!tint.landed() && tint.wants(&plain) && tint.wants(&warm));
        tint.refused = Some(warm.clone());
        assert!(!tint.wants(&warm), "it is not asked again and again");
        tint.lit();
        assert!(tint.wants(&warm), "but after it was dark");
    }
}
