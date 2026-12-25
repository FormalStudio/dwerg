//! Large pictures in ordinary memory go to the GPU in a thread of their own. One of 2560x1440 takes the main thread longer
//! than a whole frame does. The commit is held back meanwhile, so the surface keeps the picture before it, and that is why a
//! surface has two textures in turn: nothing is written into the one that can be seen.
//!
//! The thread gets the memory of a buffer and nothing of the client's objects, which belong to the main thread: it is that one
//! that ends a client whose file is too short.

use std::{
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread::JoinHandle,
    time::Duration,
};

use smithay::{
    backend::{
        egl::EGLContext,
        renderer::{
            Renderer as _,
            gles::{GlesError, GlesRenderer, GlesTexture},
        },
    },
    reexports::{
        calloop::channel::{Event, Sender, channel},
        wayland_server::{
            Client, DisplayHandle, Resource as _,
            backend::protocol::ProtocolError,
            protocol::{wl_buffer::WlBuffer, wl_shm::Format, wl_surface::WlSurface},
        },
    },
    utils::{Buffer as Pixels, Rectangle, Size},
    wayland::{
        compositor::{Cacheable, Damage, SurfaceAttributes, with_states},
        shm::{BufferAccessError, BufferData, BufferMemory, buffer_memory},
    },
};

use crate::State;

/// From this many bytes on. Less is done sooner than a thread is woken.
const LARGE: i32 = 1 << 20;

/// With more rectangles than this in the damage, the one around all of them is taken. Each of them is compared with each
/// quad of a frame, and a client can send any number.
const PIECES: usize = 16;

/// `wl_display.error.implementation`. The buffer that was wrong may not be there any more to name.
const IMPLEMENTATION: u32 = 3;

/// How long the end of the session waits for the thread. A client's file can be on a disk that does not answer.
const PATIENCE: Duration = Duration::from_secs(1);

pub(super) type Piece = Rectangle<i32, Pixels>;

/// A texture once it has its pixels. Empty when they could not be read.
type Cell = Arc<OnceLock<GlesTexture>>;

/// What a commit shows, if the thread had it.
#[derive(Clone, Default)]
struct Uploaded(Option<Cell>);

impl Cacheable for Uploaded {
    fn commit(&mut self, _: &DisplayHandle) -> Self {
        self.clone()
    }

    fn merge_into(self, into: &mut Self, _: &DisplayHandle) {
        *into = self;
    }
}

/// The textures of one surface.
#[derive(Default)]
struct Textures {
    /// Of which buffers they are: width, height and format.
    kind: Option<(i32, i32, Format)>,
    all: Vec<Texture>,
}

struct Texture {
    cell: Cell,
    /// What is different in the newest commit.
    stale: Vec<Piece>,
}

impl Textures {
    /// The one that the next commit gets, or none for a new one, and what has to be written into it.
    fn take(&mut self, kind: (i32, i32, Format), damage: &[Piece]) -> (Option<GlesTexture>, Vec<Piece>) {
        if self.kind.replace(kind) != Some(kind) {
            self.all.clear();
        }
        self.all.iter_mut().for_each(|texture| texture.stale.extend_from_slice(damage));
        let mut free = Vec::new();
        self.all.retain_mut(|texture| {
            // No commit has it, and then no picture or frame either.
            let Some(cell) = Arc::get_mut(&mut texture.cell) else { return true };
            if cell.get_mut().is_some_and(|own| !own.is_unique_reference()) {
                return true;
            }
            free.extend(cell.take().map(|own| (own, std::mem::take(&mut texture.stale))));
            false
        });
        // The others go: there were more for a moment, since the client was ahead.
        free.pop().map_or((None, Vec::new()), |(texture, stale)| (Some(texture), few(stale)))
    }

    /// Lets go of what a client that was ahead leaves behind, but for one texture for its next commit. Says whether there was
    /// any.
    fn trim(&mut self) -> bool {
        let (before, mut spare) = (self.all.len(), false);
        self.all.retain_mut(|texture| {
            let Some(cell) = Arc::get_mut(&mut texture.cell) else { return true };
            let own = cell.get_mut().map(|own| own.is_unique_reference());
            own == Some(false) || (own.is_some() && !std::mem::replace(&mut spare, true))
        });
        self.all.len() < before
    }
}

pub(super) fn few(pieces: Vec<Piece>) -> Vec<Piece> {
    if pieces.len() <= PIECES { pieces } else { pieces.into_iter().reduce(Rectangle::merge).into_iter().collect() }
}

enum Order {
    Read(Job),
    /// Textures were let go of, which their context has to do on its own thread.
    Clean,
}

struct Job {
    number: u64,
    memory: BufferMemory,
    texture: Option<GlesTexture>,
    pieces: Vec<Piece>,
    cell: Cell,
    #[cfg(feature = "test-control")]
    breaks: bool,
}

/// What the thread says of a job.
struct Told {
    number: u64,
    /// The client's file is shorter than its pool. That is seen only once: the kernel has put zeroes in its place.
    short: bool,
}

/// A commit whose buffer the thread reads. The client is known by itself, since it may destroy its surface and its buffer.
struct UnderWay {
    number: u64,
    surface: WlSurface,
    client: Client,
}

/// The way to the thread, which is there from the first large picture on.
#[derive(Default)]
pub(crate) struct Uploads {
    thread: Option<mpsc::Sender<Order>>,
    /// The thread, and a channel that closes when it is done.
    end: Option<(JoinHandle<()>, Receiver<()>)>,
    under_way: Vec<UnderWay>,
    /// There can be none, so everything is done on the main thread.
    failed: bool,
    /// The thread ends in the middle of its next picture.
    #[cfg(feature = "test-control")]
    pub(crate) breaks: bool,
}

/// The thread's context must be gone before the process ends, which takes the driver away from under it.
impl Drop for Uploads {
    fn drop(&mut self) {
        self.thread = None;
        if let Some((thread, done)) = self.end.take() {
            wait(thread, &done, PATIENCE);
        }
    }
}

fn wait(thread: JoinHandle<()>, done: &Receiver<()>, patience: Duration) {
    if done.recv_timeout(patience) == Err(RecvTimeoutError::Timeout) {
        tracing::error!("the thread for large pictures does not end, and is left behind");
    } else if thread.join().is_err() {
        tracing::warn!("the thread for large pictures ended in the middle of one");
    }
}

/// The surface shows something that the thread does not read, so its textures say nothing about the next large picture.
pub(crate) fn forget(surface: &WlSurface) {
    with_states(surface, |states| {
        if let Some(own) = states.data_map.get::<Mutex<Textures>>() {
            own.lock().unwrap_or_else(PoisonError::into_inner).all.clear();
            states.cached_state.get::<Uploaded>().pending().0 = None;
        }
    });
}

/// What a commit says is different, in pixels of its buffer.
fn damage(attributes: &SurfaceAttributes, size: Size<i32, Pixels>) -> Vec<Piece> {
    let whole = Rectangle::from_size(size);
    let mut pieces = Vec::with_capacity(attributes.damage.len().min(PIECES));
    for damage in &attributes.damage {
        match damage {
            Damage::Buffer(piece) => pieces.extend(piece.intersection(whole)),
            // Where that is in the buffer depends on the viewport as well, which can still change with this commit.
            Damage::Surface(_) => return vec![whole],
        }
    }
    few(pieces)
}

impl State {
    /// Has the thread read the buffer of the next commit of a surface, if that is a large one in ordinary memory. The commit
    /// is to be held back under this number, which [`State::buffer_ready`] is told then.
    pub(crate) fn upload(
        &mut self,
        surface: &WlSurface,
        buffer: &WlBuffer,
        number: impl FnOnce(&mut Self) -> u64,
    ) -> Option<u64> {
        let large = |data: &BufferData| i64::from(data.stride) * i64::from(data.height) >= i64::from(LARGE);
        if !self.backend.uploads_apart() {
            return None;
        }
        let memory = buffer_memory(buffer).ok().filter(|memory| large(&memory.data()));
        let Some(((memory, client), thread)) = memory.zip(surface.client()).zip(self.upload_thread()) else {
            forget(surface);
            return None;
        };
        let data = memory.data();
        let number = number(self);
        let cell = Cell::default();
        let (texture, pieces) = with_states(surface, |states| {
            states.cached_state.get::<Uploaded>().pending().0 = Some(cell.clone());
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let damage = damage(attributes.pending(), (data.width, data.height).into());
            let own = states.data_map.get_or_insert_threadsafe(Mutex::<Textures>::default);
            let mut own = own.lock().unwrap_or_else(PoisonError::into_inner);
            let taken = own.take((data.width, data.height, data.format), &damage);
            own.all.push(Texture { cell: cell.clone(), stale: Vec::new() });
            taken
        });
        let job = Job {
            number,
            memory,
            texture,
            pieces,
            cell,
            #[cfg(feature = "test-control")]
            breaks: self.surfaces.uploads.breaks,
        };
        thread.send(Order::Read(job)).ok()?;
        self.surfaces.uploads.under_way.push(UnderWay { number, surface: surface.clone(), client });
        Some(number)
    }

    /// The texture of what a surface shows, when the thread made it.
    pub(super) fn uploaded(&self, surface: &WlSurface) -> Option<GlesTexture> {
        with_states(surface, |states| {
            let cached = states.cached_state.has::<Uploaded>();
            cached.then(|| states.cached_state.get::<Uploaded>().current().0.as_ref()?.get().cloned()).flatten()
        })
    }

    fn upload_thread(&mut self) -> Option<mpsc::Sender<Order>> {
        if self.surfaces.uploads.thread.is_none() && !self.surfaces.uploads.failed {
            match self.start_uploads() {
                Ok(thread) => self.surfaces.uploads.thread = Some(thread),
                Err(error) => {
                    tracing::warn!(error, "large pictures are read on the main thread");
                    self.surfaces.uploads.failed = true;
                }
            }
        }
        self.surfaces.uploads.thread.clone()
    }

    /// The thread has read a buffer, or found that it cannot be.
    fn uploaded_one(&mut self, told: &Told) {
        let uploads = &mut self.surfaces.uploads;
        let Some(at) = uploads.under_way.iter().position(|it| it.number == told.number) else { return };
        let UnderWay { surface, client, .. } = uploads.under_way.swap_remove(at);
        if told.short {
            // Its commits go with it. This one would show a black picture.
            let error = ProtocolError {
                code: IMPLEMENTATION,
                object_id: 1,
                object_interface: "wl_display".into(),
                message: "a file is shorter than its wl_shm_pool".into(),
            };
            return client.kill(&self.display, error);
        }
        self.buffer_ready(told.number);
        let trimmed = with_states(&surface, |states| {
            let own = states.data_map.get::<Mutex<Textures>>();
            own.is_some_and(|own| own.lock().unwrap_or_else(PoisonError::into_inner).trim())
        });
        if trimmed && let Some(thread) = &self.surfaces.uploads.thread {
            // It tells by itself when it is gone.
            let _ = thread.send(Order::Clean);
        }
    }

    fn start_uploads(&mut self) -> Result<mpsc::Sender<Order>, String> {
        let device = self.backend.devices().into_iter().next().ok_or("there is no GPU")?;
        let main = self.backend.renderer(device).ok_or("there is no GPU")?.gles();
        let context = EGLContext::new_shared(main.egl_context().display(), main.egl_context());
        // Another context was made, which need not leave this one current.
        let context = context.map_err(|error| error.to_string())?;
        let (jobs, work) = mpsc::channel();
        let (tell, done) = channel();
        let ready = |event, (): &mut (), state: &mut Self| match event {
            Event::Msg(told) => state.uploaded_one(&told),
            // What it still had is read on the main thread, when each commit counts.
            Event::Closed => {
                tracing::error!("the thread for large pictures has ended, and the main thread reads them");
                let uploads = &mut state.surfaces.uploads;
                (uploads.thread, uploads.failed) = (None, true);
                let left = std::mem::take(&mut uploads.under_way);
                left.into_iter().for_each(|it| state.buffer_ready(it.number));
            }
        };
        self.handle.insert_source(done, ready).map_err(|error| error.to_string())?;
        let thread = std::thread::Builder::new().name("upload".into());
        let (ends, end) = mpsc::channel::<()>();
        let thread = thread.spawn(move || {
            let _ends = ends;
            read_all(context, &work, &tell);
        });
        self.surfaces.uploads.end = Some((thread.map_err(|error| error.to_string())?, end));
        Ok(jobs)
    }
}

fn read_all(context: EGLContext, work: &Receiver<Order>, tell: &Sender<Told>) {
    // SAFETY: the context was made for this thread and moved into it, so it is current on no other one.
    let mut gles = unsafe { GlesRenderer::new(context) }
        .inspect_err(|error| tracing::warn!(%error, "large pictures are read on the main thread"))
        .ok();
    for order in work {
        if let Order::Read(job) = order {
            #[cfg(feature = "test-control")]
            assert!(!job.breaks, "a test wants to see this");
            let Job { number, memory, texture, pieces, cell, .. } = job;
            let read = gles.as_mut().map(|gles| read(gles, &memory, texture, &pieces));
            let short = matches!(read, Some(Err(GlesError::BufferAccessError(BufferAccessError::BadMap))));
            match read {
                Some(Ok(texture)) => drop(cell.set(texture)),
                Some(Err(error)) if !short => {
                    tracing::warn!(%error, "a large picture is read again on the main thread");
                }
                _ => {}
            }
            // The main thread looks whether anybody else has it.
            drop(cell);
            if tell.send(Told { number, short }).is_err() {
                return;
            }
        }
        if let Some(gles) = &mut gles {
            let _ = gles.cleanup_texture_cache();
        }
    }
}

/// Gives a texture the pixels of a buffer, of which only these pieces are different, or makes a new one.
fn read(
    gles: &mut GlesRenderer,
    memory: &BufferMemory,
    texture: Option<GlesTexture>,
    pieces: &[Piece],
) -> Result<GlesTexture, GlesError> {
    // Nothing is different, which an import takes for everything.
    let texture = match texture {
        Some(texture) if pieces.is_empty() => texture,
        texture => gles.import_buffer_memory(memory, texture, pieces)?,
    };
    // The commit counts from the moment the pixels are there, and not from when the GPU was told of them.
    // SAFETY: the call takes nothing and only waits.
    gles.with_context(|gl| unsafe { gl.Finish() })?;
    Ok(texture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_the_session_does_not_wait_for_a_thread_that_hangs() {
        let (_keeps_it, hangs) = mpsc::channel::<()>();
        let (ends, end) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ends = ends;
            let _ = hangs.recv();
        });
        // One without an end would not come back.
        wait(thread, &end, Duration::from_millis(50));
    }
}
