//! Large pictures in ordinary memory go to the GPU in a thread of their own. One of 2560x1440 takes the main thread longer
//! than a whole frame does. The commit is held back meanwhile, so the surface keeps the picture before it, and that is why a
//! surface has two textures in turn: nothing is written into the one that can be seen.

use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    mpsc::{self, Receiver},
};

use smithay::{
    backend::{
        egl::EGLContext,
        renderer::{
            ImportMem as _, ImportMemWl as _, Renderer as _,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    reexports::{
        calloop::channel::{Event, Sender, channel},
        wayland_server::{
            DisplayHandle,
            protocol::{wl_buffer::WlBuffer, wl_shm::Format, wl_surface::WlSurface},
        },
    },
    utils::{Buffer as Pixels, Rectangle, Size},
    wayland::{
        compositor::{Cacheable, Damage, SurfaceAttributes, with_states},
        shm::{BufferData, with_buffer_contents},
    },
};

use crate::State;

/// From this many bytes on. Less is done sooner than a thread is woken.
const LARGE: i32 = 1 << 20;

/// With more rectangles than this in the damage, the one around all of them is taken.
const PIECES: usize = 16;

type Piece = Rectangle<i32, Pixels>;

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
}

fn few(pieces: Vec<Piece>) -> Vec<Piece> {
    if pieces.len() <= PIECES { pieces } else { pieces.into_iter().reduce(Rectangle::merge).into_iter().collect() }
}

struct Job {
    number: u64,
    buffer: WlBuffer,
    texture: Option<GlesTexture>,
    pieces: Vec<Piece>,
    cell: Cell,
    #[cfg(feature = "test-control")]
    breaks: bool,
}

/// The way to the thread, which is there from the first large picture on.
#[derive(Default)]
pub(crate) struct Uploads {
    thread: Option<mpsc::Sender<Job>>,
    /// The numbers of the commits it has not told of yet.
    under_way: Vec<u64>,
    /// There can be none, so everything is done on the main thread.
    failed: bool,
    /// The thread ends in the middle of its next picture.
    #[cfg(feature = "test-control")]
    pub(crate) breaks: bool,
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
        let data = with_buffer_contents(buffer, |_, _, data| data).ok().filter(large);
        let Some((data, thread)) = data.and_then(|data| Some((data, self.upload_thread()?))) else {
            forget(surface);
            return None;
        };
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
            buffer: buffer.clone(),
            texture,
            pieces,
            cell,
            #[cfg(feature = "test-control")]
            breaks: self.surfaces.uploads.breaks,
        };
        thread.send(job).ok()?;
        self.surfaces.uploads.under_way.push(number);
        Some(number)
    }

    /// The texture of what a surface shows, when the thread made it.
    pub(super) fn uploaded(&self, surface: &WlSurface) -> Option<GlesTexture> {
        with_states(surface, |states| {
            let cached = states.cached_state.has::<Uploaded>();
            cached.then(|| states.cached_state.get::<Uploaded>().current().0.as_ref()?.get().cloned()).flatten()
        })
    }

    fn upload_thread(&mut self) -> Option<mpsc::Sender<Job>> {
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

    fn start_uploads(&mut self) -> Result<mpsc::Sender<Job>, String> {
        let device = self.backend.devices().into_iter().next().ok_or("there is no GPU")?;
        let main = self.backend.renderer(device).ok_or("there is no GPU")?.gles();
        let context = EGLContext::new_shared(main.egl_context().display(), main.egl_context());
        // Another context was made, which need not leave this one current.
        let context = context.map_err(|error| error.to_string())?;
        let (jobs, work) = mpsc::channel();
        let (tell, done) = channel();
        let ready = |event, (): &mut (), state: &mut Self| match event {
            Event::Msg(number) => {
                state.surfaces.uploads.under_way.retain(|other| *other != number);
                state.buffer_ready(number);
            }
            // What it still had is read on the main thread, when each commit counts.
            Event::Closed => {
                tracing::error!("the thread for large pictures has ended, and the main thread reads them");
                let uploads = &mut state.surfaces.uploads;
                (uploads.thread, uploads.failed) = (None, true);
                std::mem::take(&mut uploads.under_way).into_iter().for_each(|number| state.buffer_ready(number));
            }
        };
        self.handle.insert_source(done, ready).map_err(|error| error.to_string())?;
        let thread = std::thread::Builder::new().name("upload".into());
        thread.spawn(move || read_all(context, &work, &tell)).map_err(|error| error.to_string())?;
        Ok(jobs)
    }
}

fn read_all(context: EGLContext, work: &Receiver<Job>, tell: &Sender<u64>) {
    // SAFETY: the context was made for this thread and moved into it, so it is current on no other one.
    let mut gles = unsafe { GlesRenderer::new(context) }
        .inspect_err(|error| tracing::warn!(%error, "large pictures are read on the main thread"))
        .ok();
    for job in work {
        #[cfg(feature = "test-control")]
        assert!(!job.breaks, "a test wants to see this");
        let Job { number, buffer, texture, pieces, cell, .. } = job;
        if let Some(gles) = &mut gles {
            match read(gles, &buffer, texture, &pieces) {
                Ok(texture) => drop(cell.set(texture)),
                Err(error) => tracing::warn!(error, "a large picture is read again on the main thread"),
            }
            let _ = gles.cleanup_texture_cache();
        }
        if tell.send(number).is_err() {
            return;
        }
    }
}

/// Gives a texture the pixels of a buffer, of which only these pieces are different, or makes a new one.
fn read(
    gles: &mut GlesRenderer,
    buffer: &WlBuffer,
    texture: Option<GlesTexture>,
    pieces: &[Piece],
) -> Result<GlesTexture, String> {
    let old = match texture {
        Some(texture) => with_buffer_contents(buffer, |memory, length, data| {
            let four = matches!(data.format, Format::Argb8888 | Format::Xrgb8888 | Format::Abgr8888 | Format::Xbgr8888);
            let (from, all) = (usize::try_from(data.offset).ok()?, usize::try_from(data.stride * data.height).ok()?);
            if !four || data.stride != data.width * 4 || from + all > length {
                return None;
            }
            // SAFETY: Smithay says how long the pool is. The client can write to it meanwhile, but the slice is only taken
            // apart for its pointer, which goes to GL.
            let pixels = unsafe { std::slice::from_raw_parts(memory.add(from), all) };
            pieces.iter().try_for_each(|piece| gles.update_memory(&texture, pixels, *piece)).ok().map(|()| texture)
        })
        .map_err(|error| error.to_string())?,
        None => None,
    };
    let texture = match old {
        Some(texture) => texture,
        None => gles.import_shm_buffer(buffer, None, &[]).map_err(|error| error.to_string())?,
    };
    // The commit counts from the moment the pixels are there, and not from when the GPU was told of them.
    // SAFETY: the call takes nothing and only waits.
    gles.with_context(|gl| unsafe { gl.Finish() }).map_err(|error| error.to_string())?;
    Ok(texture)
}
