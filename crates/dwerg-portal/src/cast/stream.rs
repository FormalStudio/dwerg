//! One stream: a source of the compositor's and a node of PipeWire's.

use std::{
    cell::RefCell,
    ffi::{c_int, c_void},
    ptr::null,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use pipewire::{
    core::CoreRc,
    keys,
    properties::properties,
    spa::{
        param::ParamType,
        pod::Pod,
        sys::{spa_loop, spa_loop_locked},
        utils::Direction,
    },
    stream::{StreamFlags, StreamListener, StreamRc, StreamState},
    sys::{pw_stream, pw_stream_dequeue_buffer, pw_stream_get_data_loop},
};
use wayland_client::{QueueHandle, protocol::wl_shm::WlShm};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
    ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
};

use super::{
    Inbox, Turn,
    format::{self, Format},
    gpu::{Gpu, Layouts},
    pointer::Pointer,
    pool::{About, Part, Pool, Raw},
    state::{Heard, Of, State},
};

/// PipeWire hands out no buffer that some reader still has, and one reader that hangs can have all of them. After this long
/// without any one is taken back, or it would stop the pictures of all others too. It has that again after its next round, so
/// from then on nobody waits for it.
const PATIENCE: Duration = Duration::from_millis(500);

/// Where the callbacks of a stream put what they hear.
#[derive(Clone)]
pub(super) struct Hears {
    pub inbox: Inbox,
    pub turn: Weak<Turn>,
}

impl Hears {
    fn hear(&self, heard: Heard) {
        self.inbox.borrow_mut().push_back(heard);
        if let Some(turn) = self.turn.upgrade() {
            turn.turn();
        }
    }
}

/// A picture that the compositor was asked for.
struct Asked {
    frame: ExtImageCopyCaptureFrameV1,
    into: Raw,
    /// The buffer's own, since another one can be where it was.
    number: u64,
    changed: Vec<Part>,
    at: i64,
}

/// Where the pictures of a stream come from, and those of the pointer where the reader wants it told.
pub(super) type Sessions = (ExtImageCopyCaptureSessionV1, Option<Pointer>);

pub(super) struct Stream {
    session: ExtImageCopyCaptureSessionV1,
    /// What it is of is not there now.
    is_away: bool,
    pub pointer: Option<Pointer>,
    /// The size that the compositor has pictures of, once it has said so, and the one that PipeWire was told.
    pub size: (u32, u32),
    told: Option<(u32, u32)>,
    /// How its pictures can lie in memory of a GPU, as far as the compositor has said it.
    pub layouts: Layouts,
    /// The same once it had said all of it.
    can_be_on: Layouts,
    asked: Option<Asked>,
    /// No picture is asked for before.
    due: Instant,
    /// Since when there is no buffer, although one is needed.
    waits: Option<Instant>,
    /// How many were free since they were last taken back, while a reader hangs.
    hangs: Option<usize>,
    sequence: u64,
    /// The time of the last picture, for what is told without one.
    at: i64,
    is_read: bool,
    pub node: Option<u32>,
    pool: Rc<RefCell<Pool>>,
    // Goes before the stream, which calls it to the last.
    _listener: StreamListener<()>,
    pipewire: StreamRc,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.asked.take().iter().for_each(|asked| asked.frame.destroy());
        self.session.destroy();
    }
}

impl Stream {
    pub fn new(
        number: usize,
        (session, pointer): Sessions,
        pool: Pool,
        core: &CoreRc,
        hears: &Hears,
    ) -> Result<Self, pipewire::Error> {
        let about = properties! {
            *keys::NODE_NAME => "dwerg-cast",
            *keys::MEDIA_CLASS => "Stream/Output/Video",
            *keys::MEDIA_TYPE => "Video",
            *keys::MEDIA_CATEGORY => "Capture",
            *keys::MEDIA_ROLE => "Screen",
        };
        let pipewire = StreamRc::new(core.clone(), "dwerg-cast", about)?;
        let pool = Rc::new(RefCell::new(pool));
        let (adds, removes) = (pool.clone(), pool.clone());
        let (state, format, process) = (hears.clone(), hears.clone(), hears.clone());
        let listener = pipewire
            .add_local_listener::<()>()
            .state_changed(move |_, (), _, now| state.hear(Heard::State(number, now)))
            .param_changed(move |_, (), id, pod: Option<&Pod>| {
                if id == ParamType::Format.as_raw() {
                    format.hear(Heard::Format(number, pod.and_then(Format::read)));
                }
            })
            .add_buffer(move |_, (), raw| adds.borrow_mut().add(raw))
            .remove_buffer(move |_, (), raw| removes.borrow_mut().remove(raw))
            // The reader has given a buffer back, for which a picture may have waited.
            .process(move |_, ()| process.hear(Heard::Buffer))
            .register()?;
        Ok(Self {
            session,
            is_away: false,
            pointer,
            size: (0, 0),
            told: None,
            layouts: Layouts::default(),
            can_be_on: Layouts::default(),
            asked: None,
            due: Instant::now(),
            waits: None,
            hangs: None,
            sequence: 0,
            at: 0,
            is_read: false,
            node: None,
            pool,
            _listener: listener,
            pipewire,
        })
    }

    /// Its number and the size of its pictures.
    pub fn as_node(&self) -> Option<(u32, (u32, u32))> {
        Some((self.node?, self.size))
    }

    pub fn is_away(&mut self) {
        self.is_away = true;
        self.failed();
    }

    /// It goes on, with the pictures of these.
    pub fn is_back(&mut self, (session, pointer): Sessions) {
        self.is_away();
        std::mem::replace(&mut self.session, session).destroy();
        (self.pointer, self.is_away) = (pointer, false);
    }

    /// The compositor has said all about the pictures it has. The reader is told when they have another size or are on
    /// another GPU.
    pub fn can_be(&mut self) -> Result<(), pipewire::Error> {
        let layouts = std::mem::take(&mut self.layouts);
        let is_same = self.can_be_on == layouts;
        if self.told == Some(self.size) && is_same || self.size.0 == 0 || self.size.1 == 0 {
            return Ok(());
        }
        if !is_same {
            self.pool.borrow_mut().gpu = Gpu::open(layouts.clone());
            self.can_be_on = layouts;
        }
        let is_first = self.told.replace(self.size).is_none();
        let flags = StreamFlags::DRIVER | StreamFlags::ALLOC_BUFFERS;
        format::with_pods(&self.offers(None), |formats| match is_first {
            true => self.pipewire.connect(Direction::Output, None, flags, formats),
            false => self.pipewire.update_params(formats),
        })
    }

    fn offers(&self, chosen: Option<(bool, u64)>) -> Vec<Vec<u8>> {
        format::offers(self.size, chosen, self.pool.borrow().gpu.as_ref().map(|gpu| &gpu.layouts))
    }

    /// It was agreed on a format, or on none any more.
    pub fn has(&mut self, format: Option<Format>) -> Result<(), pipewire::Error> {
        self.pool.borrow_mut().format = None;
        let Some(format) = format else { return Ok(()) };
        if format.modifiers.is_empty() {
            return self.agrees(format, 1);
        }
        // Only the driver knows which of the layouts it has for this, and in how many parts. So one is made to see.
        let tried = self.pool.borrow().tries(&format);
        match tried {
            Ok(made) if format.is_open => {
                let offers = self.offers(Some((format.alpha, made.modifier)));
                format::with_pods(&offers, |formats| self.pipewire.update_params(formats))
            }
            Ok(made) => self.agrees(format, made.planes.len() as u32),
            Err(error) => {
                tracing::warn!("a cast has no buffers of the GPU: {error}");
                self.shares_memory()
            }
        }
    }

    /// Goes on without the GPU.
    fn shares_memory(&self) -> Result<(), pipewire::Error> {
        self.pool.borrow_mut().gpu = None;
        format::with_pods(&self.offers(None), |formats| self.pipewire.update_params(formats))
    }

    /// Has PipeWire ask for the buffers of a format, in so many parts each.
    fn agrees(&self, format: Format, planes: u32) -> Result<(), pipewire::Error> {
        let params = format::buffers(&format, planes, self.pointer.is_some());
        self.pool.borrow_mut().format = Some(format);
        format::with_pods(&params, |params| self.pipewire.update_params(params))
    }

    /// What PipeWire says of it. False when it is over.
    pub fn is(&mut self, state: &StreamState) -> bool {
        // The session manager says this of a reader whose link failed, and the stream is as it was for the others.
        if let StreamState::Error(error) = state
            && !matches!(self.pipewire.state(), StreamState::Error(_))
        {
            tracing::warn!("a reader does not get a cast: {error}");
            return true;
        }
        self.is_read = matches!(state, StreamState::Streaming);
        match state {
            StreamState::Paused | StreamState::Streaming => self.node = Some(self.pipewire.node_id()),
            StreamState::Error(error) => tracing::error!("a stream of a cast failed: {error}"),
            StreamState::Unconnected | StreamState::Connecting => {}
        }
        // Whoever reads next begins with a whole picture.
        if self.is_read {
            self.due = Instant::now();
            (self.waits, self.hangs) = (None, None);
            self.pool.borrow_mut().none_hangs();
        }
        !matches!(state, StreamState::Error(_)) && (self.node.is_none() || !matches!(state, StreamState::Unconnected))
    }

    fn every(&self) -> Option<Duration> {
        self.pool.borrow().format.as_ref().map(|format| format.every)
    }

    /// Asks for the next picture when it is time, and says of the pointer what is new. Returns when there is something to do
    /// again.
    pub fn go_on(&mut self, number: usize, now: Instant, shm: &WlShm, handle: &QueueHandle<State>) -> Option<Instant> {
        let every = self.every().filter(|_| self.is_read && !self.is_away)?;
        if let Some(pointer) = &mut self.pointer {
            pointer.ask(number, shm, handle);
        }
        let points = self.pointer.as_ref().is_some_and(|pointer| pointer.is_new);
        if self.asked.is_some() && !points {
            return None;
        }
        if now < self.due {
            return Some(self.due);
        }
        // Without a buffer the reader is behind. Nothing says when one is free again.
        let Some(raw) = self.take(now) else { return Some(now + every) };
        if self.asked.is_some() {
            self.due = now + every;
            self.send(raw, None);
            return None;
        }
        let into = self.pool.borrow().wayland(raw);
        let Some((buffer, own, old)) = into else {
            tracing::error!("a cast got a buffer without memory");
            self.give_back(raw);
            return Some(now + every);
        };
        let frame = self.session.create_frame(handle, Of::Stream(number));
        frame.attach_buffer(&buffer);
        // One that is new in every part of it says nothing, which the compositor takes for all of it.
        let old = old.unwrap_or(Part { left: 0, top: 0, right: 1, bottom: 1 });
        frame.damage_buffer(old.left, old.top, old.right - old.left, old.bottom - old.top);
        frame.capture();
        self.asked = Some(Asked { frame, into: raw, number: own, changed: Vec::new(), at: 0 });
        // In step with the last ones, so that there are never more in a second than agreed on.
        self.due = (self.due + every).max(now);
        // The picture comes when something changes, which can take long. What is new of the pointer goes out without it.
        points.then_some(self.due)
    }

    fn take(&mut self, now: Instant) -> Option<Raw> {
        let raw = self.free().or_else(|| self.take_back(now))?;
        self.waits = None;
        // One that hangs has each of them once it went out, so when they stay free for longer there is none.
        let rounds = 2 * self.pool.borrow().count();
        self.hangs = self.hangs.map(|free| free + 1).filter(|free| *free <= rounds);
        if self.hangs.is_none() {
            self.pool.borrow_mut().none_hangs();
        }
        self.pool.borrow().is_ours(raw);
        Some(raw)
    }

    fn take_back(&mut self, now: Instant) -> Option<Raw> {
        let waited = now.duration_since(*self.waits.get_or_insert(now)) >= PATIENCE;
        if !waited && self.hangs.is_none() {
            return None;
        }
        let own = self.asked.as_ref().map(|asked| asked.into);
        let is_some = {
            let mut pool = self.pool.borrow_mut();
            pool.take_back_known(own) || waited && pool.take_back(own)
        };
        if waited {
            self.waits = Some(now);
            tracing::debug!("a cast has waited for its readers");
        }
        if is_some && self.hangs.replace(0).is_none() {
            tracing::warn!("a reader of a cast gives no buffer back");
        }
        self.free()
    }

    /// What is taken goes back with `give_back`, or PipeWire takes it away and the pool knows.
    fn free(&self) -> Option<Raw> {
        let mut search = Search { stream: self.pipewire.as_raw_ptr(), count: self.pool.borrow().count(), found: None };
        // SAFETY: the stream is connected, so it has this loop for as long as it lives. The search is done in this call, so
        // nothing uses it later.
        unsafe {
            let data = pw_stream_get_data_loop(search.stream).as_ref()?;
            spa_loop_locked(data.loop_, Some(look), 0, null(), 0, (&raw mut search).cast());
        }
        search.found
    }

    fn give_back(&self, raw: Raw) {
        // SAFETY: it was taken from this stream and has not been given back since.
        unsafe { self.pipewire.queue_raw_buffer(raw.as_ptr()) };
    }

    fn send(&mut self, raw: Raw, changed: Option<&[Part]>) {
        self.sequence += 1;
        let pointer = self.pointer.as_ref().and_then(Pointer::seen);
        let about = About { at: self.at, sequence: self.sequence, changed, pointer };
        self.pool.borrow_mut().tell(raw, &about);
        if let Some(pointer) = &mut self.pointer {
            pointer.is_new = false;
        }
        self.give_back(raw);
    }

    /// A part of the picture that is on its way is different.
    pub fn changes(&mut self, part: Part) {
        self.asked.iter_mut().for_each(|asked| asked.changed.push(part));
    }

    pub fn is_of(&mut self, at: i64) {
        self.asked.iter_mut().for_each(|asked| asked.at = at);
    }

    /// The picture is in its buffer.
    pub fn is_ready(&mut self) {
        let Some(Asked { frame, into, number, changed, at }) = self.asked.take() else { return };
        frame.destroy();
        // PipeWire can have taken the buffers away meanwhile, for a picture of another size.
        if !self.pool.borrow().has(into, number) {
            return;
        }
        self.at = at;
        self.pool.borrow_mut().written(into, &changed);
        let (now, every) = (Instant::now(), self.every().unwrap_or_default());
        if now > self.due {
            // It waited for something to change. The one after it is not asked for at once, or a game would be told a pair.
            self.due = now + every / 2;
        }
        self.send(into, Some(&changed));
    }

    /// There is no picture this time. It is asked for again, but not at once.
    pub fn failed(&mut self) {
        let Some(asked) = self.asked.take() else { return };
        asked.frame.destroy();
        self.due = Instant::now() + self.every().unwrap_or_default();
        if self.pool.borrow().has(asked.into, asked.number) {
            // PipeWire has no way to put one back that has not been filled.
            self.pool.borrow_mut().is_unknown(asked.into);
            self.send(asked.into, None);
        }
    }
}

/// A search for a buffer that no reader has.
struct Search {
    stream: *mut pw_stream,
    count: usize,
    found: Option<Raw>,
}

/// PipeWire looks at one buffer each time, and puts it back at the end when a reader has it. Its own thread puts others there
/// at any time and the queue takes them from one at a time only, so this runs while that thread is kept out.
unsafe extern "C" fn look(_: *mut spa_loop, _: bool, _: u32, _: *const c_void, _: usize, search: *mut c_void) -> c_int {
    // SAFETY: `Stream::free` calls this with its search and has nothing else that points to that.
    unsafe {
        let search = &mut *search.cast::<Search>();
        search.found = (0..search.count).find_map(|_| Raw::new(pw_stream_dequeue_buffer(search.stream)));
    }
    0
}
