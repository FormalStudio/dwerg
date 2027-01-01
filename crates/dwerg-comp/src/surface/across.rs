//! A client's buffer that another GPU has made than the one of its display. Its first picture goes there through ordinary
//! memory, on the main thread. After that the thread for large pictures takes over what is different, and the commit is held
//! back meanwhile, as that of a large picture is.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::Instant,
};

use dwerg_render::DeviceId;
use smithay::{
    backend::{
        allocator::{Buffer as _, Format, Fourcc, dmabuf::Dmabuf, format::has_alpha},
        renderer::{
            ExportMem as _, ImportDma as _, ImportMem as _,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    reexports::wayland_server::{
        DisplayHandle, Resource as _,
        protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
    },
    utils::Rectangle,
    wayland::{
        compositor::{Cacheable, SurfaceAttributes, SurfaceData, is_sync_subsurface, with_states},
        dmabuf::get_dmabuf,
    },
};

use super::{
    mapped::can_reach,
    root_of,
    upload::{Cell, Order, Piece, Textures, UnderWay, Worker, damage, finish},
    ways::{Failure, Faults, Take, Ways as Tries, readable},
};
use crate::State;

/// The pictures of a commit that the thread takes to other GPUs.
#[derive(Clone, Default)]
struct Copied {
    /// Of that commit. None when the thread has nothing of it.
    number: Option<u64>,
    cells: Vec<(DeviceId, Cell)>,
}

impl Cacheable for Copied {
    fn commit(&mut self, _: &DisplayHandle) -> Self {
        self.clone()
    }

    fn merge_into(self, into: &mut Self, _: &DisplayHandle) {
        *into = self;
    }
}

/// A GPU that has to have the buffers of a surface copied.
struct Way {
    to: DeviceId,
    /// Of that buffer. Another one is tried.
    format: Format,
    textures: Textures,
}

/// Those of a surface.
type Ways = Mutex<Vec<Way>>;

/// A buffer on its way to other GPUs.
pub(super) struct Copying {
    number: u64,
    from: DeviceId,
    dmabuf: Dmabuf,
    to: Vec<Copy>,
    faults: Faults,
    /// When the thread was told of it.
    told: Instant,
}

struct Copy {
    to: DeviceId,
    texture: Option<GlesTexture>,
    pieces: Vec<Piece>,
    cell: Cell,
}

fn with_ways<T>(states: &SurfaceData, look: impl FnOnce(&mut Vec<Way>) -> T) -> Option<T> {
    let ways = states.data_map.get::<Ways>()?;
    Some(look(&mut ways.lock().unwrap_or_else(PoisonError::into_inner)))
}

/// The next commit has nothing that the thread takes over, and what it took before says nothing about one after that.
pub(crate) fn forget(surface: &WlSurface) {
    with_states(surface, |states| {
        with_ways(states, |ways| ways.iter_mut().for_each(|way| way.textures = Textures::default()));
        if states.cached_state.has::<Copied>() {
            *states.cached_state.get::<Copied>().pending() = Copied::default();
        }
    });
}

/// The next pictures that the thread takes over are new ones.
pub(super) fn start_afresh(surface: &WlSurface) {
    with_states(surface, |states| {
        with_ways(states, |ways| ways.iter_mut().for_each(|way| way.textures = Textures::default()));
    });
}

/// Lets go of what a client that was ahead leaves behind.
pub(super) fn trim(states: &SurfaceData) -> bool {
    with_ways(states, |ways| ways.iter_mut().fold(false, |any, way| way.textures.trim() | any)).unwrap_or_default()
}

/// The commits of which the thread has a picture: the one that counts, and the last one that there is.
pub(super) fn commits(surface: &WlSurface) -> (Option<u64>, Option<u64>) {
    with_states(surface, |states| {
        if !states.cached_state.has::<Copied>() {
            return (None, None);
        }
        let mut copied = states.cached_state.get::<Copied>();
        (copied.current().number, copied.pending().number)
    })
}

/// Lets go of the pictures of a surface on a GPU that shows it no more.
pub(super) fn leave(surface: &WlSurface, device: DeviceId) {
    with_states(surface, |states| {
        with_ways(states, |ways| ways.retain(|way| way.to != device));
        if states.cached_state.has::<Copied>() {
            let mut copied = states.cached_state.get::<Copied>();
            copied.pending().cells.retain(|(to, _)| *to != device);
            copied.current().cells.retain(|(to, _)| *to != device);
        }
    });
}

/// This GPU got a copy of what the surface shows now.
pub(super) fn note(surface: &WlSurface, to: DeviceId, buffer: &WlBuffer) {
    let Ok(format) = get_dmabuf(buffer).map(|dmabuf| dmabuf.format()) else { return };
    with_states(surface, |states| {
        let ways = states.data_map.get_or_insert_threadsafe(Ways::default);
        let mut ways = ways.lock().unwrap_or_else(PoisonError::into_inner);
        if !ways.iter().any(|way| way.to == to && way.format == format) {
            ways.retain(|way| way.to != to);
            ways.push(Way { to, format, textures: Textures::default() });
        }
    });
}

impl State {
    /// Has the next commit of a surface wait until the thread has taken its buffer to the GPUs that need a copy. Says whether
    /// there are any. [`State::buffer_readable`] begins with it.
    pub(crate) fn copy_later(&mut self, number: u64, surface: &WlSurface, buffer: &WlBuffer) -> bool {
        let copying = self.copying(number, surface, buffer);
        let Some(copying) = copying else {
            forget(surface);
            return false;
        };
        let Some(client) = surface.client() else { return false };
        let commit = UnderWay::new(number, surface, client, is_sync_subsurface(surface));
        self.surfaces.uploads.later.insert(number, (commit, copying));
        true
    }

    fn copying(&mut self, number: u64, surface: &WlSurface, buffer: &WlBuffer) -> Option<Copying> {
        let known = with_states(surface, |states| with_ways(states, |ways| !ways.is_empty()));
        if known != Some(true) || !self.backend.uploads_apart() {
            return None;
        }
        let dmabuf = get_dmabuf(buffer).ok()?.clone();
        let (size, format) = (dmabuf.size(), dmabuf.format());
        let root = root_of(surface);
        let mut shows = self.gpus_for(&root, self.surfaces.content_of(surface)?);
        shows.retain(|device| !self.surfaces.uploads.is_hung(*device));
        let cannot = with_states(surface, |states| {
            let is_one = |way: &&Way| way.format == format && shows.contains(&way.to);
            with_ways(states, |ways| ways.iter().filter(is_one).map(|way| way.to).collect::<Vec<_>>())
        });
        let cannot = cannot.filter(|cannot| !cannot.is_empty())?;
        let first = self.maker(buffer).into_iter().chain(self.home_gpu(&root));
        let can = |device: &DeviceId| !cannot.contains(device) && !self.surfaces.uploads.is_hung(*device);
        let from = first.chain(self.backend.devices()).find(can)?;
        if !cannot.iter().chain([&from]).all(|device| self.lend_context(*device)) {
            return None;
        }
        let to = with_states(surface, |states| {
            let damage = damage(states.cached_state.get::<SurfaceAttributes>().pending(), size);
            let to = with_ways(states, |ways| {
                let mut to = Vec::new();
                for way in ways {
                    if !cannot.contains(&way.to) {
                        way.textures = Textures::default();
                        continue;
                    }
                    let kind = (size.w, size.h, format.code as u32);
                    let (texture, pieces, cell) = way.textures.next(kind, &damage);
                    to.push(Copy { to: way.to, texture, pieces, cell });
                }
                to
            })?;
            let cells = to.iter().map(|copy| (copy.to, copy.cell.clone())).collect();
            *states.cached_state.get::<Copied>().pending() = Copied { number: Some(number), cells };
            Some(to)
        })?;
        let faults = self.surfaces.faults;
        Some(Copying { number, from, dmabuf, to, faults, told: Instant::now() })
    }

    /// The buffer of a commit that is held back can be read, and the commit counts once it is where it is to be seen.
    pub(crate) fn buffer_readable(&mut self, number: u64) {
        let later = self.surfaces.uploads.later.remove(&number);
        let sent = later.is_some_and(|(commit, copying)| {
            let Some(thread) = &self.surfaces.uploads.thread else { return false };
            thread.push(Order::Copy(Copying { told: Instant::now(), ..copying }));
            self.goes_with_thread(commit);
            true
        });
        if !sent {
            self.buffer_ready(number);
        }
    }

    /// The surface of that commit is gone.
    pub(crate) fn copy_never(&mut self, number: u64) {
        self.surfaces.uploads.later.remove(&number);
    }

    /// The texture of what a surface shows on a GPU that needs a copy, when the thread made it.
    pub(super) fn taken_over(&self, surface: &WlSurface, device: DeviceId) -> Option<GlesTexture> {
        with_states(surface, |states| {
            if !states.cached_state.has::<Copied>() {
                return None;
            }
            let mut copied = states.cached_state.get::<Copied>();
            let cell = copied.current().cells.iter().find(|(to, _)| *to == device).map(|(_, cell)| cell.clone())?;
            cell.get().cloned()
        })
    }
}

impl Copying {
    pub(super) fn number(&self) -> u64 {
        self.number
    }

    /// On the thread. What fails stays empty, and the main thread does it again.
    pub(super) fn run(self, renderers: &mut BTreeMap<DeviceId, GlesRenderer>, worker: &Worker, ways: &mut Tries) {
        let Self { number, from, dmabuf, faults, told, to: copies, .. } = self;
        for Copy { to, texture, pieces, cell } in copies {
            let take = Take { from, to, dmabuf: &dmabuf, texture, pieces: &pieces, faults };
            let began = Instant::now();
            let taken = ways.take(renderers, worker, &take);
            let (waited, took) = (began - told, began.elapsed());
            tracing::trace!(number, ?from, ?to, ?waited, ?took, "a picture was taken over");
            match taken {
                Ok(Some(texture)) => drop(cell.set(texture)),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, ?from, ?to, "a picture is taken over on the main thread");
                }
            }
        }
    }
}

/// The same through ordinary memory.
pub(super) fn read_back(
    renderers: &mut BTreeMap<DeviceId, GlesRenderer>,
    worker: &Worker,
    take: &Take<'_>,
) -> Result<Option<GlesTexture>, Failure> {
    let (dmabuf, size) = (take.dmabuf, take.dmabuf.size());
    // As large as the picture, for that is how it is read from. Memory that nothing is written into costs nothing.
    let row = size.w as usize * 4;
    let mut pixels = vec![0; row * size.h as usize];
    let Some(gles) = renderers.get_mut(&take.from) else { return Ok(None) };
    worker.reach(take.from, false);
    if !can_reach(gles, dmabuf) {
        return Err("no GPU here can reach that memory".into());
    }
    let is_sampled = take.faults.is_sampled(gles, take.from, dmabuf);
    let imported = gles.import_dmabuf(dmabuf, None)?;
    let source = readable(gles, &imported, is_sampled)?;
    // What is different is said of the rows as the client has them.
    let is_turned = imported.is_y_inverted() && !source.is_y_inverted();
    let pieces = if is_turned { vec![Rectangle::from_size(size)] } else { take.different() };
    for piece in &pieces {
        let mapping = gles.copy_texture(&source, *piece, Fourcc::Abgr8888)?;
        let read = gles.map_texture(&mapping)?;
        let (width, left) = (piece.size.w as usize * 4, piece.loc.x as usize * 4);
        for (y, line) in read.chunks_exact(width).enumerate() {
            let at = (piece.loc.y as usize + y) * row + left;
            pixels[at..at + width].copy_from_slice(line);
        }
    }
    let Some(gles) = renderers.get_mut(&take.to) else { return Ok(None) };
    worker.reach(take.to, false);
    let texture = match &take.texture {
        Some(texture) => {
            pieces.iter().try_for_each(|piece| gles.update_memory(texture, &pixels, *piece))?;
            texture.clone()
        }
        // What a client leaves in the fourth byte of such a buffer is not to be seen through.
        None => {
            let format = if has_alpha(dmabuf.format().code) { Fourcc::Abgr8888 } else { Fourcc::Xbgr8888 };
            gles.import_memory(&pixels, format, size, source.is_y_inverted())?
        }
    };
    finish(gles)?;
    Ok(Some(texture))
}
