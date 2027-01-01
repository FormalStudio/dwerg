//! Commits whose buffer is not ready: the fence of a dmabuf, or a point on a `linux-drm-syncobj` timeline. Such a commit is
//! held back with Smithay's blockers, the surface keeps its last picture, and nothing on the compositor's thread waits.
//!
//! The other end is here as well: a dmabuf goes back to its client when no screen shows it any more.

use std::{collections::BTreeMap, io, os::fd::OwnedFd, sync::Arc};

use dwerg_layout::OutputId;
use dwerg_scene::{Frame, Paint};
use smithay::{
    backend::{
        allocator::{
            Buffer as _,
            dmabuf::{Dmabuf, DmabufFlags, DmabufSource},
        },
        renderer::{sync::Fence as _, utils::Buffer},
    },
    reexports::{
        calloop::{Interest, Mode, PostAction, RegistrationToken, generic::Generic},
        wayland_server::{
            Client, Resource,
            backend::{ClientId, protocol::ProtocolError},
            protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
        },
    },
    wayland::{
        compositor::{Barrier, BufferAssignment, SurfaceAttributes, add_blocker, add_pre_commit_hook, with_states},
        dmabuf::get_dmabuf,
        drm_syncobj::{
            DrmSyncPoint, DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState, supports_syncobj_eventfd,
        },
    },
};

use crate::{
    State,
    surface::{across, compositor_state, upload},
};

/// How many commits of a client can wait, for whatever they wait. Each further one looks through all of them, and the time
/// is everybody's.
const MOST_HELD: usize = 1000;

/// How many buffers of a client can be waited for. Each takes a file descriptor of the compositor's.
const MOST_WAITS: usize = 256;

/// Of `wl_display`, whose errors the server's side has no names for.
const NO_MEMORY: u32 = 2;

/// What a commit waits for.
enum Need {
    Point(DrmSyncPoint),
    Fence(Dmabuf),
}

/// A commit that is held back.
struct Wait {
    number: u64,
    surface: WlSurface,
    client: Client,
    barrier: Barrier,
    /// What tells that the buffer is ready, or nothing when a test does.
    source: Option<RegistrationToken>,
}

/// The dmabufs an output shows, and those of a frame that is not seen yet.
#[derive(Default)]
struct Screen {
    seen: Vec<Buffer>,
    drawn: Vec<Buffer>,
    /// How many buffers of clients the last frame was drawn from, dmabufs or not.
    #[cfg(feature = "test-control")]
    pictures: usize,
}

/// What holds commits back, and what holds buffers.
#[derive(Default)]
pub struct Sync {
    syncobj: Option<DrmSyncobjState>,
    /// It is settled whether clients are offered explicit sync, and the log has the reason if not.
    settled: bool,
    waits: Vec<Wait>,
    last: u64,
    screens: BTreeMap<OutputId, Screen>,
    /// Clients whose missing points the log has.
    without_points: Vec<ClientId>,
    /// Sizes of buffers that are not ready until the test says so, and the waits for them.
    #[cfg(feature = "test-control")]
    unready: BTreeMap<(i32, i32), Vec<u64>>,
}

impl Sync {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// The last frame of an output is seen, so what only the one before it showed goes back to the clients.
    pub(crate) fn release_buffers(&mut self, output: OutputId) {
        if let Some(screen) = self.screens.get_mut(&output) {
            screen.seen = std::mem::take(&mut screen.drawn);
        }
    }

    /// An output is gone, and its buffers go back at once. A backend whose display may still show the last frame keeps its
    /// own clone of `Renderer::picture(..).buffer` for each plane until the flip that takes it away.
    pub(crate) fn drop_buffers(&mut self, output: OutputId) {
        self.screens.remove(&output);
    }

    /// Commits that wait for their buffer.
    #[cfg(feature = "test-control")]
    pub(crate) fn waiting(&self) -> usize {
        self.waits.len()
    }

    /// How many buffers of clients the last frame of an output was drawn from.
    #[cfg(feature = "test-control")]
    pub(crate) fn pictures(&self, output: OutputId) -> usize {
        self.screens.get(&output).map_or(0, |screen| screen.pictures)
    }
}

/// The buffer that the next commit of a surface attaches, or `Some(None)` when it takes the one away that is there.
fn attached(surface: &WlSurface) -> Option<Option<WlBuffer>> {
    with_states(surface, |states| match &states.cached_state.get::<SurfaceAttributes>().pending().buffer {
        Some(BufferAssignment::NewBuffer(buffer)) => Some(Some(buffer.clone())),
        Some(BufferAssignment::Removed) => Some(None),
        None => None,
    })
}

/// The point that says when it is ready.
fn acquire_point(surface: &WlSurface) -> Option<DrmSyncPoint> {
    with_states(surface, |states| {
        let cached = states.cached_state.has::<DrmSyncobjCachedState>();
        cached.then(|| states.cached_state.get::<DrmSyncobjCachedState>().pending().acquire_point.clone()).flatten()
    })
}

/// Whether NVIDIA's driver chose how the pixels lie, by the vendor in the modifier.
fn is_nvidias(dmabuf: &Dmabuf) -> bool {
    u64::from(dmabuf.format().modifier) >> 56 == 0x03
}

/// Tells when a dmabuf is ready, or is nothing when it is already. Two commits can wait for the same one, and the event loop
/// takes a descriptor only once, so each has its own.
fn fence(dmabuf: &Dmabuf) -> io::Result<Option<DmabufSource>> {
    let mut own = Dmabuf::builder_from_buffer(dmabuf, DmabufFlags::empty());
    for (handle, (offset, stride)) in dmabuf.handles().zip(dmabuf.offsets().zip(dmabuf.strides())) {
        own.add_plane(handle.try_clone_to_owned()?, offset, stride);
    }
    Ok(own.build().and_then(|own| DmabufSource::new(own, Interest::READ).ok()))
}

impl State {
    /// Offers explicit sync when the device can say that a point is reached without anybody waiting for it. Called when an
    /// output is added, since a GPU can come with it.
    pub(crate) fn offer_sync(&mut self) {
        if self.sync.settled {
            return;
        }
        let Some(device) = self.backend.sync_device() else { return };
        self.sync.settled = true;
        if supports_syncobj_eventfd(&device) {
            self.sync.syncobj = Some(DrmSyncobjState::new::<Self>(&self.display, device));
        } else {
            tracing::warn!(?device, "no explicit sync: the device has no eventfd for the points of a timeline");
        }
    }

    /// Looks at every commit of a surface before it counts.
    pub(crate) fn watch_commits(&self, surface: &WlSurface) {
        add_pre_commit_hook::<Self, _>(surface, |state, _, surface| {
            state.take_parts_along(surface);
            let wait = state.hold_until_ready(surface);
            state.hold_for_border(surface, wait);
            state.hold_for_bar(surface, wait);
        });
    }

    /// Holds a commit back until its buffer is ready. That of a synchronized subsurface holds back the commit of its parent,
    /// which it is a part of. Gives the number of the wait, if there is one.
    fn hold_until_ready(&mut self, surface: &WlSurface) -> Option<u64> {
        let client = surface.client()?;
        let held = compositor_state(&client).map_or(0, |state| state.held_commits());
        let waits = self.sync.waits.iter().filter(|wait| wait.client == client).count();
        let due = self.fifo.waits_of(&client);
        if held.max(due) >= MOST_HELD || waits >= MOST_WAITS {
            let error = ProtocolError {
                code: NO_MEMORY,
                object_id: 1,
                object_interface: "wl_display".into(),
                message: format!("{} commits wait, {waits} of them for their buffer", held.max(due)),
            };
            // Not now: libwayland is in the middle of a request of this client, and `kill` frees it on the spot.
            self.handle.insert_idle(move |state| client.kill(&state.display, error));
            return None;
        }
        self.hold_until_due(surface, &client);
        let attached = attached(surface)?;
        if let Some(number) = self.wait_for_hung(surface, |state| state.sync.number()) {
            self.hold(number, surface, client.clone(), None);
        }
        let Some(buffer) = attached else {
            upload::forget(surface);
            across::forget(surface);
            return None;
        };
        if let Some(number) = self.upload(surface, &buffer, |state| state.sync.number()) {
            across::forget(surface);
            self.hold(number, surface, client, None);
            return Some(number);
        }
        #[cfg(feature = "test-control")]
        if let Some(number) = self.hold_for_test(surface, &client, &buffer) {
            return Some(number);
        }
        let need = match (acquire_point(surface), get_dmabuf(&buffer)) {
            (Some(point), _) if !point.is_signaled() => Some(Need::Point(point)),
            (None, Ok(dmabuf)) => {
                if self.sync.syncobj.is_some() && is_nvidias(dmabuf) {
                    self.note_without_points(&client);
                }
                Some(Need::Fence(dmabuf.clone()))
            }
            _ => None,
        };
        let number = self.sync.number();
        let is_copied = self.copy_later(number, surface, &buffer);
        let ready = move |state: &mut Self| {
            state.buffer_readable(number);
            Ok(PostAction::Remove)
        };
        let source = match need {
            None => Ok(None),
            Some(Need::Point(point)) => match point.eventfd() {
                Ok(fd) => {
                    let source = Generic::<Arc<OwnedFd>>::new(fd, Interest::READ, Mode::Level);
                    self.handle.insert_source(source, move |_, _, state| ready(state)).map(Some).map_err(|e| e.error)
                }
                Err(error) => Err(error.into()),
            },
            Some(Need::Fence(dmabuf)) => match fence(&dmabuf) {
                Ok(Some(source)) => {
                    let ready = move |(), _: &mut Dmabuf, state: &mut Self| ready(state).map(drop);
                    self.handle.insert_source(source, ready).map(Some).map_err(|e| e.error)
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error.into()),
            },
        };
        let source = source.unwrap_or_else(|error| {
            tracing::warn!(%error, "a buffer is shown without knowing whether it is ready");
            None
        });
        if source.is_none() {
            if !is_copied {
                return None;
            }
            // Not now: the commit is not there yet to be applied.
            self.handle.insert_idle(move |state| state.buffer_readable(number));
        }
        self.hold(number, surface, client, source);
        Some(number)
    }

    fn hold(&mut self, number: u64, surface: &WlSurface, client: Client, source: Option<RegistrationToken>) {
        let barrier = Barrier::new(false);
        add_blocker(surface, barrier.clone());
        self.sync.waits.push(Wait { number, surface: surface.clone(), client, barrier, source });
    }

    pub(crate) fn buffer_ready(&mut self, number: u64) {
        let Some(index) = self.sync.waits.iter().position(|wait| wait.number == number) else { return };
        let wait = self.sync.waits.swap_remove(index);
        wait.barrier.signal();
        self.border_buffer_ready(number);
        self.bar_buffer_ready(number);
        self.apply_ready(&wait.client);
    }

    /// Applies the commits of a client that nothing holds back any more.
    pub(crate) fn apply_ready(&mut self, client: &Client) {
        let display = self.display.clone();
        match compositor_state(client) {
            Some(state) => state.blocker_cleared(self, &display),
            None => tracing::error!(client = ?client.id(), "a commit that was held back is never seen"),
        }
    }

    /// A surface is gone. Nobody waits for its buffers any more, and a commit of its parent that it was a part of counts
    /// without it.
    pub(crate) fn forget_waits(&mut self, surface: &WlSurface) {
        let gone: Vec<_> = self.sync.waits.extract_if(.., |wait| wait.surface == *surface).collect();
        for wait in &gone {
            wait.barrier.signal();
            self.copy_never(wait.number);
            if let Some(source) = wait.source {
                self.handle.remove(source);
            }
        }
        // Later, since the rest of the client may be on its way out as well.
        if let Some(Wait { client, .. }) = gone.into_iter().next() {
            self.handle.insert_idle(move |state| state.apply_ready(&client));
        }
    }

    /// Without points NVIDIA's driver waits for the GPU in every frame of the client, and nothing on the screen tells why it
    /// is slow.
    fn note_without_points(&mut self, client: &Client) {
        let known = self.display.backend_handle();
        self.sync.without_points.retain(|id| known.get_client_data(id.clone()).is_ok());
        if !self.sync.without_points.contains(&client.id()) {
            self.sync.without_points.push(client.id());
            let pid = client.get_credentials(&self.display).map_or(0, |peer| peer.pid);
            let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            tracing::warn!(pid, name = name.trim(), "a program draws on an NVIDIA GPU without explicit sync");
        }
    }

    /// Keeps the dmabufs of a frame that was just drawn, since a GPU may still read them, or a plane show them. The frame
    /// says which, since it can show pictures whose surface is gone.
    pub(crate) fn keep_buffers(&mut self, frame: &Frame) {
        let output = frame.output;
        let device = self.outputs.info(output).map(|info| info.device);
        let Some(renderer) = device.and_then(|device| self.backend.renderer(device)) else { return };
        let seen = frame.quads.iter().filter(|quad| renderer.shown(output).contains(&quad.node));
        let buffers = seen.filter_map(|quad| match quad.paint {
            Paint::Picture { id, .. } => renderer.picture(id)?.buffer.clone(),
            _ => None,
        });
        let buffers: Vec<_> = buffers.collect();
        let screen = self.sync.screens.entry(output).or_default();
        #[cfg(feature = "test-control")]
        {
            screen.pictures = buffers.len();
        }
        screen.drawn = buffers.into_iter().filter(|buffer| get_dmabuf(buffer).is_ok()).collect();
    }
}

impl DrmSyncobjHandler for State {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.sync.syncobj.as_mut()
    }
}

#[cfg(feature = "test-control")]
impl State {
    fn hold_for_test(&mut self, surface: &WlSurface, client: &Client, buffer: &WlBuffer) -> Option<u64> {
        let size = smithay::backend::renderer::buffer_dimensions(buffer).map(|size| (size.w, size.h));
        let size = size.filter(|size| self.sync.unready.contains_key(size))?;
        let number = self.sync.number();
        self.hold(number, surface, client.clone(), None);
        self.sync.unready.entry(size).or_default().push(number);
        Some(number)
    }

    /// Has buffers of this size not ready from now on, or ready again with all that wait for one.
    pub fn set_ready(&mut self, size: (i32, i32), ready: bool) {
        if ready {
            let numbers = self.sync.unready.remove(&size);
            numbers.into_iter().flatten().for_each(|number| self.buffer_ready(number));
        } else {
            self.sync.unready.entry(size).or_default();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use std::time::Duration;

    use rustix::event::{EventfdFlags, eventfd};
    use smithay::{
        backend::allocator::{Fourcc, Modifier},
        reexports::calloop::EventLoop,
    };

    use super::*;

    /// An eventfd is ready to be read when it was written to, as a dmabuf is when the GPU is done with it.
    #[test]
    fn two_commits_wait_for_the_same_buffer() {
        let gpu = eventfd(0, EventfdFlags::CLOEXEC).unwrap();
        let mut dmabuf = Dmabuf::builder((1, 1), Fourcc::Xrgb8888, Modifier::Linear, DmabufFlags::empty());
        dmabuf.add_plane(gpu.try_clone().unwrap(), 0, 4);
        let dmabuf = dmabuf.build().unwrap();
        let mut events = EventLoop::<Vec<u32>>::try_new().unwrap();
        for wait in [1, 2] {
            let source = fence(&dmabuf).unwrap().unwrap();
            let told = move |(), _: &mut Dmabuf, ready: &mut Vec<u32>| {
                ready.push(wait);
                Ok(())
            };
            events.handle().insert_source(source, told).unwrap();
        }
        let mut ready = Vec::new();
        events.dispatch(Duration::ZERO, &mut ready).unwrap();
        assert!(ready.is_empty());
        rustix::io::write(&gpu, &1_u64.to_ne_bytes()).unwrap();
        events.dispatch(Duration::ZERO, &mut ready).unwrap();
        ready.sort_unstable();
        assert_eq!(ready, [1, 2]);
        assert!(fence(&dmabuf).unwrap().is_none(), "it is ready");
    }
}
