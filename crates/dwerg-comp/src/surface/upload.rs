//! Large pictures in ordinary memory go to the GPU in a thread of their own. One of 2560x1440 takes the main thread longer
//! than a whole frame does. The commit is held back meanwhile, so the surface keeps the picture before it, and that is why a
//! surface has two textures in turn: nothing is written into the one that can be seen.
//!
//! The thread gets the memory of a buffer and nothing of the client's objects, which belong to the main thread: it is that one
//! that ends a client whose file is too short.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use dwerg_render::DeviceId;
use smithay::{
    backend::{
        egl::EGLContext,
        renderer::{
            Renderer as _,
            gles::{GlesError, GlesRenderer, GlesTexture},
            utils::{Buffer, with_renderer_surface_state},
        },
    },
    reexports::{
        calloop::{
            channel::{Event, Sender, channel},
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{
            Client, DisplayHandle, Resource as _,
            backend::protocol::ProtocolError,
            protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
        },
    },
    utils::{Buffer as Pixels, IsAlive as _, Rectangle, Size},
    wayland::{
        compositor::{Cacheable, Damage, SurfaceAttributes, get_parent, is_sync_subsurface, with_states},
        shm::{BufferAccessError, BufferData, BufferMemory, buffer_memory},
    },
};

use super::{
    across::{self, Copying},
    ways::{All, Buffers, Ways},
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

/// How long the thread may be at one thing. A GPU that hangs is reset by its driver within some seconds, or never, and the
/// windows of the other GPUs do not wait for that. Another thread goes on. At most one is left behind for each GPU, which
/// gets nothing to do until that one is back, and one for all the files of clients that do not answer.
const HANGS: Duration = Duration::from_secs(1);

pub(super) type Piece = Rectangle<i32, Pixels>;

/// A texture once it has its pixels. Empty when they could not be read.
pub(super) type Cell = Arc<OnceLock<GlesTexture>>;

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
pub(super) struct Textures {
    /// Of which buffers they are: width, height and format.
    kind: Option<(i32, i32, u32)>,
    all: Vec<Texture>,
}

struct Texture {
    cell: Cell,
    /// What is different in the newest commit.
    stale: Vec<Piece>,
}

impl Textures {
    /// The one that the next commit gets, or none for a new one, what has to be written into it, and where it is found then.
    pub(super) fn next(&mut self, kind: (i32, i32, u32), damage: &[Piece]) -> (Option<GlesTexture>, Vec<Piece>, Cell) {
        let (texture, pieces) = self.take(kind, damage);
        let cell = Cell::default();
        self.all.push(Texture { cell: cell.clone(), stale: Vec::new() });
        (texture, pieces, cell)
    }

    fn take(&mut self, kind: (i32, i32, u32), damage: &[Piece]) -> (Option<GlesTexture>, Vec<Piece>) {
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
    pub(super) fn trim(&mut self) -> bool {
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

pub(super) enum Order {
    /// To work on a GPU as well, with this context.
    Open(DeviceId, EGLContext, Option<Buffers>),
    /// To let go of it, for it is closed.
    Close(DeviceId),
    Read(Job),
    Copy(Copying),
    /// To let go of textures and of what clients have let go of, which it does after each order.
    Rest,
    /// A picture is on another GPU no more, so what is between the two may be there for nobody.
    Clean,
}

pub(super) struct Job {
    number: u64,
    device: DeviceId,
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
pub(super) struct UnderWay {
    /// Which of the threads has it.
    thread: u32,
    pub number: u64,
    pub surface: WlSurface,
    pub client: Client,
    /// It is a picture for another GPU and counts only with the next commit of what the surface is a part of, or not at all
    /// when another one of its own comes before that.
    is_part: bool,
}

impl UnderWay {
    pub(super) fn new(number: u64, surface: &WlSurface, client: Client, is_part: bool) -> Self {
        Self { thread: 0, number, surface: surface.clone(), client, is_part }
    }
}

/// What a thread is at.
#[derive(Clone, Copy)]
struct At {
    since: Instant,
    /// The commit that waits for it.
    number: Option<u64>,
    device: Option<DeviceId>,
    /// It reads a client's memory. Whether that comes is up to the client, and not to the GPU.
    is_reading: bool,
}

/// What there is to do. A thread that hangs leaves it to the next one.
#[derive(Default)]
pub(super) struct Queue {
    state: Mutex<Waiting>,
    more: Condvar,
    /// The GPU that a thread does not come back from, until it is another one.
    #[cfg(feature = "test-control")]
    hangs: (Mutex<Option<DeviceId>>, Condvar),
}

#[derive(Default)]
struct Waiting {
    orders: VecDeque<Order>,
    /// The thread that it is for.
    thread: u32,
    at: Option<At>,
    is_over: bool,
}

impl Queue {
    fn state(&self) -> MutexGuard<'_, Waiting> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn push(&self, order: Order) {
        self.state().orders.push_back(order);
        self.more.notify_all();
    }

    /// Before all else, which may need it.
    fn open(&self, device: DeviceId, context: EGLContext, buffers: Option<Buffers>) {
        self.state().orders.push_front(Order::Open(device, context, buffers));
        self.more.notify_all();
    }

    /// The next one for this thread, or none if it is to end.
    fn next(&self, thread: u32) -> Option<Order> {
        let mut state = self.state();
        if state.thread == thread {
            state.at = None;
        }
        let is_idle = |state: &mut Waiting| state.thread == thread && !state.is_over && state.orders.is_empty();
        state = self.more.wait_while(state, is_idle).unwrap_or_else(PoisonError::into_inner);
        if state.thread != thread || state.is_over {
            return None;
        }
        let order = state.orders.pop_front()?;
        let number = match &order {
            Order::Read(job) => Some(job.number),
            Order::Copy(copying) => Some(copying.number()),
            _ => None,
        };
        state.at = Some(At { since: Instant::now(), number, device: None, is_reading: false });
        Some(order)
    }

    /// Nothing more is done.
    fn end(&self) {
        self.state().is_over = true;
        self.more.notify_all();
    }
}

/// A thread with what it does.
pub(super) struct Worker {
    queue: Arc<Queue>,
    thread: u32,
}

impl Worker {
    /// The commit it was at has all that it was to get, and nobody has to wait for it here.
    fn is_done(&self) {
        let mut state = self.queue.state();
        if state.thread == self.thread
            && let Some(at) = &mut state.at
        {
            at.number = None;
        }
    }

    /// It goes on with this GPU.
    pub(super) fn reach(&self, device: DeviceId, is_reading: bool) {
        let mut state = self.queue.state();
        if state.thread == self.thread
            && let Some(at) = &mut state.at
        {
            (at.device, at.is_reading) = (Some(device), is_reading);
        }
        drop(state);
        #[cfg(feature = "test-control")]
        {
            let hangs = self.queue.hangs.0.lock().unwrap_or_else(PoisonError::into_inner);
            drop(self.queue.hangs.1.wait_while(hangs, |hangs| *hangs == Some(device)));
        }
    }
}

/// Why a thread hangs.
#[derive(Clone, Copy, PartialEq)]
enum Hangs {
    Gpu(DeviceId),
    /// In the memory of a client.
    Memory,
    /// That GPU is closed.
    Gone,
}

/// A thread that hangs.
struct Hung {
    why: Hangs,
    reads: Option<Reads>,
}

/// The client's buffer that it may still read. The client would draw into it, so it gets it back when the thread has ended.
struct Reads {
    number: u64,
    surface: WlSurface,
    is_part: bool,
    /// From when its commit counts.
    buffer: Option<Buffer>,
    /// The commits that wait for the end of the thread. Of two that count with the same one of their parent the first gives
    /// its buffer back unseen.
    wait: Vec<u64>,
}

/// The way to the thread, which is there from the first large picture on.
#[derive(Default)]
pub(crate) struct Uploads {
    pub(super) thread: Option<Arc<Queue>>,
    /// The GPUs that it was to work on, and whether there is a context for each.
    contexts: BTreeMap<DeviceId, bool>,
    /// The thread, and a channel that closes when it is done.
    end: Option<(JoinHandle<()>, Receiver<()>)>,
    under_way: Vec<UnderWay>,
    /// Counts the threads there have been.
    newest: u32,
    is_watched: bool,
    /// The threads that hang. One for each GPU at most, for nothing goes there while it does, and one for all clients.
    hung: BTreeMap<u32, Hung>,
    /// What it is to take to other GPUs once the buffer can be read, by the number of the commit.
    pub(super) later: HashMap<u64, (UnderWay, Copying)>,
    /// What the threads have found of the ways between the GPUs.
    pub(super) found: All,
    /// There can be none, so everything is done on the main thread.
    failed: bool,
    /// The thread ends in the middle of its next picture.
    #[cfg(feature = "test-control")]
    pub(crate) breaks: bool,
}

impl Uploads {
    /// Nothing is taken to such a GPU or from it.
    pub(super) fn is_hung(&self, device: DeviceId) -> bool {
        self.hung.values().any(|it| it.why == Hangs::Gpu(device))
    }

    #[cfg(feature = "test-control")]
    pub(crate) fn hang(&self, device: Option<DeviceId>) {
        if let Some(queue) = &self.thread {
            // With what comes next, and not with the rest of what there was.
            let is_busy = || {
                let state = queue.state();
                state.at.is_some() || !state.orders.is_empty()
            };
            while device.is_some() && is_busy() {
                std::thread::yield_now();
            }
            *queue.hangs.0.lock().unwrap_or_else(PoisonError::into_inner) = device;
            queue.hangs.1.notify_all();
        }
    }
}

/// The thread's context must be gone before the process ends, which takes the driver away from under it.
impl Drop for Uploads {
    fn drop(&mut self) {
        if let Some(queue) = self.thread.take() {
            queue.end();
        }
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

/// The next picture of the surface is a new one.
fn start_afresh(surface: &WlSurface) {
    with_states(surface, |states| {
        if let Some(own) = states.data_map.get::<Mutex<Textures>>() {
            own.lock().unwrap_or_else(PoisonError::into_inner).all.clear();
        }
    });
}

/// What a commit says is different, in pixels of its buffer.
pub(super) fn damage(attributes: &SurfaceAttributes, size: Size<i32, Pixels>) -> Vec<Piece> {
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
        let Some(((memory, client), (device, thread))) = memory.zip(surface.client()).zip(self.reader()) else {
            forget(surface);
            return None;
        };
        let data = memory.data();
        let number = number(self);
        let (texture, pieces, cell) = with_states(surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let damage = damage(attributes.pending(), (data.width, data.height).into());
            let own = states.data_map.get_or_insert_threadsafe(Mutex::<Textures>::default);
            let mut own = own.lock().unwrap_or_else(PoisonError::into_inner);
            let next = own.next((data.width, data.height, data.format.into()), &damage);
            states.cached_state.get::<Uploaded>().pending().0 = Some(next.2.clone());
            next
        });
        let job = Job {
            number,
            device,
            memory,
            texture,
            pieces,
            cell,
            #[cfg(feature = "test-control")]
            breaks: self.surfaces.uploads.breaks,
        };
        thread.push(Order::Read(job));
        self.goes_with_thread(UnderWay::new(number, surface, client, false));
        Some(number)
    }

    /// A commit waits for the thread from now on.
    pub(super) fn goes_with_thread(&mut self, commit: UnderWay) {
        let uploads = &mut self.surfaces.uploads;
        uploads.under_way.push(UnderWay { thread: uploads.newest, ..commit });
        if !uploads.is_watched {
            let look = |_: Instant, (): &mut (), state: &mut Self| match state.look_after_thread() {
                Some(wait) => TimeoutAction::ToDuration(wait),
                None => TimeoutAction::Drop,
            };
            self.surfaces.uploads.is_watched = self.handle.insert_source(Timer::from_duration(HANGS), look).is_ok();
        }
    }

    /// A surface is about to commit, and the last picture of each of its parts counts with that. One that was replaced before
    /// is never seen, and its buffer would go back while a thread that hangs reads it.
    pub(crate) fn take_parts_along(&mut self, surface: &WlSurface) {
        let uploads = &mut self.surfaces.uploads;
        let commits = uploads.under_way.iter_mut().chain(uploads.later.values_mut().map(|(commit, _)| commit));
        let is_last = |it: &UnderWay| it.surface.alive() && across::commits(&it.surface).1 == Some(it.number);
        for commit in commits.filter(|commit| commit.is_part && is_last(commit)) {
            let mut line = std::iter::successors(Some(commit.surface.clone()), get_parent);
            commit.is_part = line.find(|above| !is_sync_subsurface(above)).as_ref() != Some(surface);
        }
    }

    /// Says when to look again, while any commit waits.
    fn look_after_thread(&mut self) -> Option<Duration> {
        let uploads = &mut self.surfaces.uploads;
        uploads.is_watched = uploads.thread.is_some() && uploads.under_way.iter().any(|it| it.thread == uploads.newest);
        let queue = uploads.thread.clone().filter(|_| uploads.is_watched)?;
        let mut state = queue.state();
        let Some(at) = state.at else { return Some(HANGS) };
        let left = HANGS.saturating_sub(at.since.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
        let hangs = match at.device {
            _ if at.is_reading => Hangs::Memory,
            Some(device) => Hangs::Gpu(device),
            None => return Some(HANGS),
        };
        if hangs == Hangs::Memory && uploads.hung.values().any(|it| it.why == hangs) {
            // A client could have any number of files that do not answer. The others wait until one of them does.
            return Some(HANGS);
        }
        let thread = uploads.newest;
        uploads.newest += 1;
        (state.thread, state.at) = (uploads.newest, None);
        drop(state);
        uploads.hung.insert(thread, Hung { why: hangs, reads: None });
        self.go_on_with_another(thread, at);
        Some(HANGS)
    }

    /// The thread hangs, and does nothing more when it comes back. Another one goes on with what there is to do.
    fn go_on_with_another(&mut self, hung: u32, at: At) {
        tracing::error!(device = ?at.device, is_reading = at.is_reading, "the thread for large pictures hangs");
        let uploads = &mut self.surfaces.uploads;
        let mut gives_up = None;
        for it in &mut uploads.under_way {
            if Some(it.number) != at.number {
                it.thread = uploads.newest;
            } else if !at.is_reading {
                gives_up = Some((it.number, it.surface.clone(), it.is_part));
            }
            // A client whose memory does not come waits for it alone.
        }
        let known = std::mem::take(&mut uploads.contexts);
        uploads.under_way.retain(|it| gives_up.as_ref().is_none_or(|(number, ..)| it.number != *number));
        // Those that are there already come after them.
        for device in known.into_iter().filter_map(|(device, is_lent)| is_lent.then_some(device)) {
            if !self.surfaces.uploads.is_hung(device) {
                self.lend_context(device);
            }
        }
        if let Err(error) = self.start_uploads() {
            tracing::warn!(error, "large pictures are read on the main thread");
            self.no_thread(self.surfaces.uploads.newest);
        }
        if let Some((number, surface, is_part)) = gives_up {
            let mut is_last = true;
            if surface.alive() {
                // Nobody knows what comes of it, so it is not to be built on.
                across::start_afresh(&surface);
                start_afresh(&surface);
                is_last = !is_part || across::commits(&surface).1 == Some(number);
            }
            if let Some(hung) = self.surfaces.uploads.hung.get_mut(&hung) {
                let wait = if is_last { Vec::new() } else { vec![number] };
                hung.reads = Some(Reads { number, surface, is_part, buffer: None, wait });
            }
            if is_last {
                self.buffer_ready(number);
            }
        }
    }

    /// Keeps the buffers of commits that count now from their clients, if a thread that hangs may still read them. Called with
    /// each commit, after the surfaces have their new buffers: a part of a window gets its own with that of its parent.
    pub(super) fn keep_from_clients(&mut self, surface: &WlSurface) {
        if self.surfaces.uploads.hung.is_empty() || is_sync_subsurface(surface) {
            return;
        }
        for reads in self.surfaces.uploads.hung.values_mut().filter_map(|hung| hung.reads.as_mut()) {
            let of = &reads.surface;
            let mut line = std::iter::successors(Some(of.clone()), get_parent);
            if reads.buffer.is_none()
                && line.any(|above| above == *surface)
                && across::commits(of).0 == Some(reads.number)
            {
                reads.buffer = with_renderer_surface_state(of, |state| state.buffer().cloned()).flatten();
            }
        }
    }

    /// The next commit of a surface has another buffer, or none. Gives the number under which it is to be held back if the one
    /// before it would give its buffer back with it while a thread that hangs may read that.
    pub(crate) fn wait_for_hung(&mut self, surface: &WlSurface, number: impl FnOnce(&mut Self) -> u64) -> Option<u64> {
        let is_kept = |reads: &Reads| reads.surface == *surface && reads.is_part && reads.buffer.is_none();
        let (thread, _) =
            self.surfaces.uploads.hung.iter().find(|(_, hung)| hung.reads.as_ref().is_some_and(is_kept))?;
        let (thread, number) = (*thread, number(self));
        self.surfaces.uploads.hung.get_mut(&thread)?.reads.as_mut()?.wait.push(number);
        Some(number)
    }

    /// There is none any more. What this one still had is read on the main thread, when each commit counts.
    fn no_thread(&mut self, thread: u32) {
        let uploads = &mut self.surfaces.uploads;
        if thread == uploads.newest {
            (uploads.thread, uploads.failed) = (None, true);
        }
        let left: Vec<_> = uploads.under_way.extract_if(.., |it| it.thread == thread).collect();
        left.into_iter().for_each(|it| self.buffer_ready(it.number));
    }

    /// A thread that hung has ended.
    fn no_longer_hung(&mut self, thread: u32) {
        let Some(Hung { why, reads }) = self.surfaces.uploads.hung.remove(&thread) else { return };
        for number in reads.into_iter().flat_map(|reads| reads.wait) {
            self.buffer_ready(number);
        }
        if matches!(why, Hangs::Gpu(_)) {
            // That GPU has the pictures from before.
            self.surfaces.trees.iter_mut().for_each(|tree| tree.committed = true);
            self.lay_committed();
            self.redraw_all();
        }
    }

    /// The texture of what a surface shows, when the thread made it.
    pub(super) fn uploaded(&self, surface: &WlSurface) -> Option<GlesTexture> {
        with_states(surface, |states| {
            let cached = states.cached_state.has::<Uploaded>();
            cached.then(|| states.cached_state.get::<Uploaded>().current().0.as_ref()?.get().cloned()).flatten()
        })
    }

    /// The thread with the GPU that it reads the clients' memory for, which is the first one.
    fn reader(&mut self) -> Option<(DeviceId, Arc<Queue>)> {
        let device = self.backend.devices().into_iter().next()?;
        if self.surfaces.uploads.is_hung(device) {
            return None;
        }
        self.lend_context(device).then(|| Some((device, self.surfaces.uploads.thread.clone()?))).flatten()
    }

    /// Has the thread work on this GPU too. Says whether it can.
    pub(super) fn lend_context(&mut self, device: DeviceId) -> bool {
        let Some(thread) = self.upload_thread() else { return false };
        if let Some(known) = self.surfaces.uploads.contexts.get(&device) {
            return *known;
        }
        let Some(renderer) = self.backend.renderer(device) else { return false };
        let main = renderer.gles().egl_context();
        // Another context is made, which need not leave this one current.
        let context = EGLContext::new_shared(main.display(), main);
        let context =
            context.inspect_err(|error| tracing::warn!(%error, ?device, "the main thread reads all pictures"));
        let buffers = self.backend.buffers(device);
        let lent = context.map(|context| thread.open(device, context, buffers)).is_ok();
        self.surfaces.uploads.contexts.insert(device, lent);
        lent
    }

    /// A GPU is closed, which waits for nobody else to have it.
    pub(super) fn end_context(&mut self, device: DeviceId) {
        let uploads = &mut self.surfaces.uploads;
        uploads.hung.values_mut().filter(|it| it.why == Hangs::Gpu(device)).for_each(|it| it.why = Hangs::Gone);
        if uploads.contexts.remove(&device) == Some(true)
            && let Some(thread) = &uploads.thread
        {
            thread.push(Order::Close(device));
        }
    }

    fn upload_thread(&mut self) -> Option<Arc<Queue>> {
        if self.surfaces.uploads.thread.is_none() && !self.surfaces.uploads.failed {
            let queue = Queue::default();
            queue.state().thread = self.surfaces.uploads.newest;
            self.surfaces.uploads.thread = Some(Arc::new(queue));
            if let Err(error) = self.start_uploads() {
                tracing::warn!(error, "large pictures are read on the main thread");
                self.no_thread(self.surfaces.uploads.newest);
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
            own.is_some_and(|own| own.lock().unwrap_or_else(PoisonError::into_inner).trim()) | across::trim(states)
        });
        if trimmed && let Some(thread) = &self.surfaces.uploads.thread {
            thread.push(Order::Rest);
        }
    }

    fn start_uploads(&mut self) -> Result<(), String> {
        let (tell, done) = channel();
        let own = self.surfaces.uploads.newest;
        let ready = move |event, (): &mut (), state: &mut Self| match event {
            Event::Msg(told) => state.uploaded_one(&told),
            Event::Closed => {
                if own == state.surfaces.uploads.newest {
                    tracing::error!("the thread for large pictures has ended, and the main thread reads them");
                }
                state.no_thread(own);
                state.no_longer_hung(own);
            }
        };
        self.handle.insert_source(done, ready).map_err(|error| error.to_string())?;
        let queue = self.surfaces.uploads.thread.clone().ok_or("nothing to do")?;
        let found = self.surfaces.uploads.found.clone();
        let thread = std::thread::Builder::new().name("upload".into());
        let (ends, end) = mpsc::channel::<()>();
        let thread = thread.spawn(move || {
            let _ends = ends;
            read_all(&Worker { queue, thread: own }, &tell, found);
        });
        self.surfaces.uploads.end = Some((thread.map_err(|error| error.to_string())?, end));
        Ok(())
    }
}

fn read_all(worker: &Worker, tell: &Sender<Told>, found: All) {
    let (mut renderers, mut ways) = (BTreeMap::new(), Ways::new(found));
    while let Some(order) = worker.queue.next(worker.thread) {
        let told = match order {
            Order::Open(device, context, buffers) => {
                worker.reach(device, false);
                // SAFETY: the context was made for this thread and moved into it, so it is current on no other one.
                match unsafe { GlesRenderer::new(context) } {
                    Ok(gles) => {
                        renderers.insert(device, gles);
                        ways.open(device, buffers);
                    }
                    Err(error) => tracing::warn!(%error, ?device, "the main thread reads all pictures"),
                }
                None
            }
            Order::Close(device) => {
                worker.reach(device, false);
                ways.close(device);
                renderers.remove(&device);
                None
            }
            Order::Read(job) => Some(job.run(&mut renderers, worker)),
            Order::Copy(copying) => {
                let number = copying.number();
                copying.run(&mut renderers, worker, &mut ways);
                Some(Told { number, short: false })
            }
            Order::Rest => None,
            Order::Clean => {
                ways.clean();
                None
            }
        };
        ways.rest();
        // The main thread looks whether anybody else has a texture, so nothing of the job is here any more.
        worker.is_done();
        if told.is_some_and(|told| tell.send(told).is_err()) {
            return;
        }
        for (device, gles) in &mut renderers {
            worker.reach(*device, false);
            let _ = gles.cleanup_texture_cache();
        }
    }
}

impl Job {
    fn run(self, renderers: &mut BTreeMap<DeviceId, GlesRenderer>, worker: &Worker) -> Told {
        #[cfg(feature = "test-control")]
        assert!(!self.breaks, "a test wants to see this");
        let Self { number, device, memory, texture, pieces, cell, .. } = self;
        let read = renderers.get_mut(&device).map(|gles| {
            worker.reach(device, true);
            let texture = read(gles, &memory, texture, &pieces)?;
            worker.reach(device, false);
            finish(gles)?;
            Ok(texture)
        });
        let short = matches!(read, Some(Err(GlesError::BufferAccessError(BufferAccessError::BadMap))));
        match read {
            Some(Ok(texture)) => drop(cell.set(texture)),
            Some(Err(error)) if !short => {
                tracing::warn!(%error, "a large picture is read again on the main thread");
            }
            _ => {}
        }
        Told { number, short }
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
    match texture {
        Some(texture) if pieces.is_empty() => Ok(texture),
        texture => gles.import_buffer_memory(memory, texture, pieces),
    }
}

/// The commit counts from the moment the pixels are there, and not from when the GPU was told of them.
pub(super) fn finish(gles: &mut GlesRenderer) -> Result<(), GlesError> {
    // SAFETY: the call takes nothing and only waits.
    gles.with_context(|gl| unsafe { gl.Finish() })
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
