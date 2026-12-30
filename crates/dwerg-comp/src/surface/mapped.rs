//! Whether a GPU can get at the memory of a buffer, asked of the kernel before its driver draws from it.
//!
//! `i915` takes the buffer of another driver without a word, and looks for its memory only when a frame that uses it is
//! submitted. If there is none for it, as with all that NVIDIA's driver keeps in video memory, that frame and each one after it
//! is refused with `ENOMEM`, and Mesa ends the process. Neither EGL nor GL says anything before that. The other kernel drivers
//! refuse such a buffer when it is imported, or only the one frame.

use std::{
    collections::HashMap,
    fs::File,
    io,
    os::fd::{AsFd, AsRawFd as _, BorrowedFd},
    sync::{Mutex, PoisonError},
};

use rustix::{
    io::Errno,
    ioctl::{Setter, ioctl, opcode},
};
use smithay::{
    backend::{
        allocator::{
            Buffer as _,
            dmabuf::{Dmabuf, WeakDmabuf},
        },
        egl::EGLDevice,
        renderer::gles::GlesRenderer,
    },
    reexports::drm::{Device, control::Device as _},
};

const I915: &str = "i915";

/// The card of a renderer, by a file of its own: what a driver has imported by another file is not touched.
struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Device for Card {}
impl smithay::reexports::drm::control::Device for Card {}

/// What is kept with the context of a renderer, which it shares with that of the upload thread.
struct Known {
    /// None if its driver needs no asking.
    card: Option<Card>,
    all: Mutex<HashMap<WeakDmabuf, bool>>,
}

/// Whether the GPU of this renderer can draw from a buffer, or into it. One that cannot must not even try.
pub(crate) fn can_reach(gles: &GlesRenderer, dmabuf: &Dmabuf) -> bool {
    let context = gles.egl_context();
    let known = context.user_data().get_or_insert_threadsafe(|| Known {
        card: card(gles).inspect_err(|error| tracing::debug!(error, "no buffer is asked about")).ok().flatten(),
        all: Mutex::default(),
    });
    let Some(card) = &known.card else { return true };
    // Held while the kernel is asked: both threads would get the same handle, and the first would close it for the other.
    let mut all = known.all.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(can) = all.get(&dmabuf.weak()) {
        return *can;
    }
    let can = dmabuf.handles().all(|memory| is_own(memory) || asked(card, memory));
    if !can {
        tracing::info!(format = ?dmabuf.format(), size = ?dmabuf.size(), "a buffer of another GPU cannot be read by this one");
    }
    all.retain(|buffer, _| !buffer.is_gone());
    all.insert(dmabuf.weak(), can);
    can
}

fn card(gles: &GlesRenderer) -> Result<Option<Card>, String> {
    let device = EGLDevice::device_for_display(gles.egl_context().display()).map_err(|error| error.to_string())?;
    let Some(node) = device.try_get_render_node().map_err(|error| error.to_string())? else { return Ok(None) };
    let path = node.dev_path().ok_or("it has no file")?;
    let card = File::options().read(true).write(true).open(path).map(Card).map_err(|error| error.to_string())?;
    let driver = card.get_driver().map_err(|error| error.to_string())?;
    Ok((driver.name() == I915).then_some(card))
}

/// Whether `i915` has made this memory, which needs no asking. The question can wait for whoever draws into it.
fn is_own(memory: BorrowedFd<'_>) -> bool {
    let said = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", memory.as_raw_fd()));
    said.is_ok_and(|said| exporter(&said) == Some(I915))
}

fn exporter(said: &str) -> Option<&str> {
    said.lines().find_map(|line| line.strip_prefix("exp_name:")).map(str::trim)
}

fn asked(card: &Card, memory: BorrowedFd<'_>) -> bool {
    let Ok(handle) = card.prime_fd_to_buffer(memory) else { return false };
    let result = get_pages(card, handle.into());
    if let Err(error) = card.close_buffer(handle) {
        tracing::warn!(%error, "the memory of a buffer is not let go of");
    }
    result.is_ok()
}

/// `struct drm_i915_gem_set_domain`.
#[repr(C)]
struct SetDomain {
    handle: u32,
    read_domains: u32,
    write_domain: u32,
}

/// Has the kernel find the memory now, by the one call that does so and changes nothing.
fn get_pages(card: &Card, handle: u32) -> io::Result<()> {
    const SET_DOMAIN: rustix::ioctl::Opcode = opcode::write::<SetDomain>(b'd', 0x40 + 0x1f);
    const GTT: u32 = 0x40;
    loop {
        let domain = SetDomain { handle, read_domains: GTT, write_domain: 0 };
        // SAFETY: the opcode is the one of this struct, which is all that the kernel reads.
        match unsafe { ioctl(card, Setter::<SET_DOMAIN, _>::new(domain)) } {
            Err(Errno::INTR | Errno::AGAIN) => {}
            other => return Ok(other?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_made_a_buffer_is_read_from_what_the_kernel_says_of_its_file() {
        let said = |name: &str| {
            format!("pos:\t0\nflags:\t02000002\nmnt_id:\t17\nino:\t9\nsize:\t262144\ncount:\t1\nexp_name:\t{name}\n")
        };
        assert_eq!(exporter(&said("i915")), Some(I915));
        assert_eq!(exporter(&said("drm")), Some("drm"), "NVIDIA's");
        assert_eq!(exporter("pos:\t0\n"), None, "no such buffer");
    }

    #[test]
    fn a_file_that_is_no_buffer_is_not_taken_for_one_of_the_gpu() {
        assert!(!is_own(File::open("/dev/null").unwrap().as_fd()));
    }
}
