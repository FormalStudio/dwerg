//! The ways by which the upload thread takes a picture from one GPU to another, the best one first. Whether a GPU reads the
//! memory of another one right is tried with a pattern for each pitch, for a driver can read it wrongly and report nothing.

use std::{
    collections::{BTreeMap, HashMap, HashSet, btree_map::Entry},
    os::fd::{AsFd as _, OwnedFd},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use dwerg_render::DeviceId;
use serde::{Deserialize, Serialize};
use smithay::{
    backend::{
        allocator::{
            Buffer as _, Format, Fourcc, Modifier,
            dmabuf::{Dmabuf, DmabufFlags, WeakDmabuf},
            format::{get_bpp, has_alpha},
        },
        egl::fence::EGLFence,
        renderer::{
            Bind, ExportMem as _, Frame as _, ImportDma as _, ImportMem as _, Offscreen as _, Renderer as _,
            Texture as _,
            gles::{GlesRenderer, GlesTexture},
            sync::SyncPoint,
        },
    },
    utils::{Buffer as Pixels, Physical, Rectangle, Size, Transform},
};

use super::{
    across,
    mapped::can_reach,
    upload::{Piece, Worker, finish},
    vulkan::{Vulkan, is_lost, lost},
};

/// Makes a buffer in memory of a GPU, at least so wide and high.
pub type Buffers = Box<dyn FnMut((i32, i32), Format) -> Result<Dmabuf, String> + Send>;

/// How a picture goes to another GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Way {
    /// The other GPU reads the client's buffer.
    Imported,
    /// The GPU that has it draws it into a buffer of ours that the other one reads.
    Between,
    /// The GPU that has it copies it by Vulkan into a buffer of the other one's.
    Vulkan,
    /// Through ordinary memory.
    Read,
}

/// How long the copies of one way took.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Took {
    /// How many there were.
    pub copies: u64,
    /// All of them, in milliseconds.
    pub milliseconds: f64,
    /// The longest one.
    pub longest: f64,
}

/// What was found between two GPUs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// The one that has the picture.
    pub from: u32,
    /// The one that gets it.
    pub to: u32,
    /// Whether that one read the pattern right, by the bytes from one row to the next.
    pub pitches: BTreeMap<u32, bool>,
    /// What copies by Vulkan, once it was needed and could be used.
    pub vulkan: Option<ByVulkan>,
    /// How many buffers of ours were made for it, without those of patterns.
    pub buffers: u32,
    /// The ways that pictures went.
    pub ways: BTreeMap<Way, Took>,
}

/// What was found of copies by Vulkan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ByVulkan {
    /// They go by a queue that does nothing else.
    pub copies_only: bool,
    /// How many buffers it has the memory of, clients' and ours.
    pub buffers: usize,
    /// The last copy was not waited for, so nothing that it had can be let go of.
    pub is_busy: bool,
    /// How many pictures GLES drew into a buffer of ours first, for Vulkan does not list their layout.
    pub drawn_first: u64,
    /// What was tried with a pattern. Each was tried once, also when Vulkan has been opened again since.
    pub layouts: Vec<Tried>,
}

/// Whether a pattern arrived right from one layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tried {
    /// The modifier of the buffer it came from, as the kernel numbers them.
    pub modifier: u64,
    /// The four letters of its format.
    pub format: String,
    /// The bytes from one row to the next there.
    pub pitch: u32,
    /// And in the buffer that the other GPU reads.
    pub into: u32,
    /// Whether that one read it right.
    pub is_right: bool,
}

/// Of all pairs, for the report.
pub(super) type All = Arc<Mutex<BTreeMap<(DeviceId, DeviceId), Found>>>;

/// What a test has a GPU do wrong.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Faults {
    /// It reads no buffer of a client or of another GPU.
    pub unread: Option<DeviceId>,
    /// It reads one wrongly whose pitch is no multiple of so many bytes, and says nothing.
    pub misread: Option<(DeviceId, u32)>,
    /// It draws nothing into a buffer for another GPU.
    pub undrawn: Option<DeviceId>,
    /// It takes a client's buffer as a texture and as nothing else, as NVIDIA's driver does with its own ones in rows.
    pub sampled: Option<DeviceId>,
    /// Its Vulkan does not list the layout of a client's buffer, as NVIDIA's does not list the compressed one of its windows.
    pub unlisted: Option<DeviceId>,
    /// It waits for a copy by Vulkan by a fence of the driver's, which one that draws on the processor need not have.
    pub fenced: Option<DeviceId>,
    /// Its Vulkan is lost with each copy, which the last wait for it tells.
    pub lost: Option<DeviceId>,
    /// It has no memory for another buffer.
    pub full: Option<DeviceId>,
    /// What any display shows counts as torn.
    pub tears: bool,
}

/// A buffer that the thread is to take from one GPU to another, and what is different in it.
pub(super) struct Take<'a> {
    pub from: DeviceId,
    pub to: DeviceId,
    pub dmabuf: &'a Dmabuf,
    pub texture: Option<GlesTexture>,
    pub pieces: &'a [Piece],
    pub faults: Faults,
}

type Renderers = BTreeMap<DeviceId, GlesRenderer>;
type Pair = (DeviceId, DeviceId);
/// All that decides whether a way can be gone: the format, the bytes from row to row and the size.
type Kind = (Format, u32, (i32, i32));
pub(super) type Failure = Box<dyn std::error::Error>;

/// The rows of the pattern. A wrong pitch is seen in the second one.
const ROWS: i32 = 32;
/// Of one in a layout of its own. That has blocks of rows, and a wrong pitch is seen in the second block, which no driver has
/// further down than 256.
const ROWS_OF_BLOCKS: i32 = 288;
/// What the width of a buffer of ours is a multiple of, in pixels. The next one is tried when the pitch of the last is read
/// wrongly.
const ALIGNED: [i32; 3] = [64, 256, 1024];
/// How long after a picture went between two GPUs another one is on its way.
const IDLE: Duration = Duration::from_secs(5);

/// On the thread.
pub(super) struct Ways {
    buffers: BTreeMap<DeviceId, Buffers>,
    /// One for each pair, since the thread waits for each copy.
    between: BTreeMap<Pair, Dmabuf>,
    vulkan: BTreeMap<DeviceId, Vulkan>,
    /// What GLES draws a buffer of such a format into on the GPU that has it, when Vulkan does not read its layout there.
    steps: BTreeMap<(DeviceId, u32), Dmabuf>,
    /// What Vulkan copies into, and the same with the format of what is in it.
    into: BTreeMap<Pair, (Dmabuf, Dmabuf)>,
    /// The clients' buffers that ours are there for. Those go with the last of them.
    went: Vec<Went>,
    /// What a way was found not to be for.
    never: HashSet<(Pair, Way, Kind)>,
    /// What it did not work for, which says nothing of the next time.
    failed: HashMap<(Pair, Way, Kind), Failed>,
    /// The GPUs whose Vulkan could not be opened.
    closed: BTreeMap<DeviceId, Failed>,
    found: All,
}

/// How a client's buffer went to another GPU the last time.
struct Went {
    pair: Pair,
    way: Way,
    /// The format of the buffer that GLES drew it into first.
    step: Option<u32>,
    buffer: WeakDmabuf,
    last: Instant,
}

/// Something that did not work. It is tried again with the next picture, and after that later each time: a GPU that is lost is
/// there again soon, and a driver that refuses something is not to cost every picture a try.
#[derive(Clone, Copy)]
struct Failed {
    times: u32,
    last: Instant,
}

impl Failed {
    fn again(before: Option<Self>) -> Self {
        Self { times: before.map_or(0, |it| it.times) + 1, last: Instant::now() }
    }

    fn rests(&self) -> bool {
        self.times > 1 && self.last.elapsed() < Duration::from_secs(1 << (self.times - 2).min(6))
    }
}

impl Ways {
    pub(super) fn new(found: All) -> Self {
        let (buffers, between, vulkan) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        let (steps, into, closed) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        let (went, never, failed) = (Vec::new(), HashSet::new(), HashMap::new());
        Self { buffers, between, vulkan, steps, into, went, never, failed, closed, found }
    }

    pub(super) fn open(&mut self, device: DeviceId, buffers: Option<Buffers>) {
        self.buffers.extend(buffers.map(|buffers| (device, buffers)));
    }

    pub(super) fn close(&mut self, device: DeviceId) {
        let stays = |(from, to): &Pair| *from != device && *to != device;
        self.buffers.remove(&device);
        self.vulkan.remove(&device);
        self.steps.retain(|(of, _), _| *of != device);
        self.between.retain(|pair, _| stays(pair));
        self.into.retain(|pair, _| stays(pair));
        self.went.retain(|it| stays(&it.pair));
        self.never.retain(|(pair, ..)| stays(pair));
        self.failed.retain(|(pair, ..), _| stays(pair));
        self.closed.remove(&device);
        self.all(|all| all.retain(|pair, _| stays(pair)));
    }

    /// A picture is on another GPU no more. What no picture has gone through for a while is let go of, and made again when it
    /// is needed.
    pub(super) fn clean(&mut self) {
        self.went.retain(|it| it.last.elapsed() < IDLE);
        let went = &self.went;
        self.vulkan.retain(|device, _| went.iter().any(|it| it.pair.0 == *device && it.way == Way::Vulkan));
        self.never.clear();
        self.failed.clear();
        self.closed.clear();
    }

    /// Lets go of what clients have let go of, and of what of ours was for them alone.
    pub(super) fn rest(&mut self) {
        self.went.retain(|it| !it.buffer.is_gone());
        let went = |pair: &Pair, way: Way| self.went.iter().any(|it| it.pair == *pair && it.way == way);
        self.between.retain(|pair, _| went(pair, Way::Between));
        self.into.retain(|pair, _| went(pair, Way::Vulkan));
        self.steps.retain(|(from, code), _| self.went.iter().any(|it| it.pair.0 == *from && it.step == Some(*code)));
        for (device, vulkan) in &mut self.vulkan {
            vulkan.forget_gone();
            let mut all = self.found.lock().unwrap_or_else(PoisonError::into_inner);
            let of = all.iter_mut().filter(|((from, _), _)| from == device);
            for found in of.filter_map(|(_, found)| found.vulkan.as_mut()) {
                (found.buffers, found.is_busy) = (vulkan.buffers(), vulkan.is_busy());
            }
        }
    }

    fn all<T>(&self, look: impl FnOnce(&mut BTreeMap<(DeviceId, DeviceId), Found>) -> T) -> T {
        look(&mut self.found.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn note(&self, pair: Pair, note: impl FnOnce(&mut Found)) {
        let (from, to) = (pair.0.0, pair.1.0);
        let new = || Found { from, to, pitches: BTreeMap::new(), vulkan: None, buffers: 0, ways: BTreeMap::new() };
        self.all(|all| note(all.entry(pair).or_insert_with(new)));
    }

    /// Gives a texture on one GPU what a buffer has on another one, or makes a new one. None if either is closed.
    pub(super) fn take(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
    ) -> Result<Option<GlesTexture>, Failure> {
        let (began, pair) = (Instant::now(), (take.from, take.to));
        if !renderers.contains_key(&take.from) || !renderers.contains_key(&take.to) {
            return Ok(None);
        }
        let mut done = None;
        // Its rows would have to be turned.
        if !take.dmabuf.y_inverted() {
            for way in [Way::Imported, Way::Between, Way::Vulkan] {
                let of = (pair, way, take.kind());
                if self.never.contains(&of) || self.failed.get(&of).is_some_and(Failed::rests) {
                    continue;
                }
                let alone = |texture: Option<GlesTexture>| texture.map(|texture| (texture, None));
                let tried = match way {
                    Way::Imported => self.imported(renderers, worker, take).map(alone),
                    Way::Between => self.through(renderers, worker, take).map(alone),
                    _ => self.by_vulkan(renderers, worker, take),
                };
                match tried {
                    Ok(Some((texture, step))) => {
                        self.failed.remove(&of);
                        done = Some((way, step, texture));
                        break;
                    }
                    Ok(None) => {
                        // A window that is made larger has a new size in each frame.
                        if self.never.len() > 200 {
                            self.never.clear();
                        }
                        self.never.insert(of);
                    }
                    Err(error) => {
                        tracing::debug!(%error, ?pair, ?way, "a picture goes to another GPU by the next way");
                        if self.failed.len() > 200 {
                            self.failed.clear();
                        }
                        self.failed.insert(of, Failed::again(self.failed.get(&of).copied()));
                        read_no_more(renderers, worker, take)?;
                    }
                }
            }
        }
        let (way, step, texture) = match done {
            Some(done) => done,
            None => match across::read_back(renderers, worker, take) {
                Ok(Some(texture)) => (Way::Read, None, texture),
                Ok(None) => return Ok(None),
                Err(error) => {
                    read_no_more(renderers, worker, take)?;
                    return Err(error);
                }
            },
        };
        let buffer = take.dmabuf.weak();
        self.went.retain(|it| it.pair != pair || it.buffer != buffer);
        if matches!(way, Way::Between | Way::Vulkan) {
            self.went.push(Went { pair, way, step, buffer, last: Instant::now() });
        }
        let took = began.elapsed();
        self.note(pair, |found| found.ways.entry(way).or_default().add(took));
        Ok(Some(texture))
    }

    /// The GPU that is to have the picture reads the client's buffer. None when it does not read such a one right.
    fn imported(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
    ) -> Result<Option<GlesTexture>, Failure> {
        let (dmabuf, format) = (take.dmabuf, take.dmabuf.format());
        let pitch = dmabuf.strides().next().unwrap_or(0);
        if format.modifier != Modifier::Linear
            || dmabuf.num_planes() != 1
            || get_bpp(format.code) != Some(32)
            || !self.is_right(renderers, worker, take, pitch)?
        {
            return Ok(None);
        }
        let gles = reach(renderers, worker, take.to)?;
        Self::fill(gles, take, dmabuf).map(Some)
    }

    /// The GPU that has the buffer draws what is different into one of ours, and the other one reads that.
    fn through(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
    ) -> Result<Option<GlesTexture>, Failure> {
        if take.faults.undrawn == Some(take.from) {
            return Ok(None);
        }
        let size = take.dmabuf.size();
        let Some(mut between) = self.buffer(renderers, worker, take, size)? else { return Ok(None) };
        let own = between.size();
        let gles = reach(renderers, worker, take.from)?;
        let source = import(gles, take.from, take.dmabuf, take.faults)?;
        let drawn = draw(gles, &source, (&mut between, own), size, &take.different(), 0)?;
        let gles = reach(renderers, worker, take.to)?;
        wait_for(gles, &drawn)?;
        Self::fill(gles, take, &between).map(Some)
    }

    /// Draws what is different from a buffer into the texture, or all of it into a new one, and waits until that is done.
    fn fill(gles: &mut GlesRenderer, take: &Take<'_>, from: &Dmabuf) -> Result<GlesTexture, Failure> {
        let size = take.dmabuf.size();
        let source = import(gles, take.to, from, take.faults)?;
        let mut texture = match &take.texture {
            Some(texture) => texture.clone(),
            // What a client leaves in the fourth byte of such a buffer is not to be seen through.
            None => {
                let format = if has_alpha(take.dmabuf.format().code) { Fourcc::Abgr8888 } else { Fourcc::Xbgr8888 };
                gles.create_buffer(format, size)?
            }
        };
        let shift = take.faults.shift(take.to, from);
        let drawn = draw(gles, &source, (&mut texture, size), size, &take.different(), shift);
        // Also after an error, for some of it may be on its way and the buffer is written into again.
        finish(gles)?;
        drawn.map(|_| texture)
    }

    /// A buffer of ours that is large enough, and whose pitch the other GPU reads right.
    fn buffer(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        size: Size<i32, Pixels>,
    ) -> Result<Option<Dmabuf>, Failure> {
        let pair = (take.from, take.to);
        let had = self.between.get(&pair);
        if let Some(own) = had.filter(|own| has_room(own, size)) {
            return Ok(Some(own.clone()));
        }
        let size = grown(size, had);
        let mut failed = None;
        for aligned in ALIGNED {
            let own = self.linear(take, take.from, (up_to(size.w, aligned), size.h))?;
            let pitch = own.strides().next().unwrap_or(0);
            match self.is_right(renderers, worker, take, pitch) {
                Ok(true) => {
                    self.between.insert(pair, own.clone());
                    self.note(pair, |found| found.buffers += 1);
                    return Ok(Some(own));
                }
                Ok(false) => {}
                Err(error) => failed = Some(error),
            }
        }
        failed.map_or(Ok(None), Err)
    }

    /// The GPU that has the buffer copies what is different into one that the other GPU has made, by Vulkan. Tells the format
    /// of what GLES drew it into first as well, if it did.
    fn by_vulkan(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
    ) -> Result<Option<(GlesTexture, Option<u32>)>, Failure> {
        let (size, format) = (take.dmabuf.size(), take.dmabuf.format());
        if take.dmabuf.num_planes() != 1 || get_bpp(format.code) != Some(32) {
            return Ok(None);
        }
        self.open_vulkan(renderers, worker, take)?;
        let vulkan = self.vulkan.get(&take.from).ok_or("Vulkan is gone")?;
        let layouts = vulkan.layouts(format.code);
        let is_listed = layouts.contains(&format.modifier) && take.faults.unlisted != Some(take.from);
        let step = if is_listed {
            None
        } else {
            let Some(mut step) = self.step(renderers, worker, take, &layouts)? else { return Ok(None) };
            let (gles, own) = (reach(renderers, worker, take.from)?, step.size());
            let source = import(gles, take.from, take.dmabuf, take.faults)?;
            draw(gles, &source, (&mut step, own), size, &take.different(), 0)?.wait()?;
            self.note((take.from, take.to), |found| found.vulkan.iter_mut().for_each(|it| it.drawn_first += 1));
            Some(step)
        };
        let from = step.as_ref().unwrap_or(take.dmabuf);
        let like = Take { dmabuf: from, texture: None, ..*take };
        let Some((into, named)) = self.into(renderers, worker, &like, from.size())? else { return Ok(None) };
        let copy = (from, &*take.different(), &into);
        let texture = self.copy(renderers, worker, take, copy, |gles| Self::fill(gles, take, &named))?;
        Ok(Some((texture, step.map(|_| format.code as u32))))
    }

    /// Copies pieces of a buffer by Vulkan and has the other GPU take them from there. The copy is done with afterwards,
    /// however it went: the next picture is drawn into the first of them, or a client gets it back. Whether it was made only
    /// the last wait tells, for a lost GPU ends its fences as well.
    fn copy<T>(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        (from, pieces, into): (&Dmabuf, &[Piece], &Dmabuf),
        then: impl FnOnce(&mut GlesRenderer) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        worker.reach(take.from, false);
        let vulkan = self.vulkan.get_mut(&take.from).ok_or("Vulkan is gone")?;
        let done = vulkan.copy(from, pieces, into).and_then(|fence| {
            if take.faults.fenced == Some(take.to) {
                vulkan.finish()?;
            } else if !wait(reach(renderers, worker, take.to)?, fence)? {
                worker.reach(take.from, false);
                vulkan.wait()?;
            }
            then(reach(renderers, worker, take.to)?)
        });
        worker.reach(take.from, false);
        let waited = match vulkan.wait() {
            Ok(()) if take.faults.lost == Some(take.from) => Err(lost()),
            waited => waited,
        };
        if waited.is_err() || done.as_ref().is_err_and(is_lost) {
            // It is opened again for the next picture.
            self.vulkan.remove(&take.from);
        }
        waited.and(done)
    }

    /// A buffer of ours on the GPU that has the client's, large enough, in a layout that GLES draws into there and Vulkan reads.
    fn step(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        layouts: &[Modifier],
    ) -> Result<Option<Dmabuf>, Failure> {
        let (size, code) = (take.dmabuf.size(), take.dmabuf.format().code);
        let had = self.steps.get(&(take.from, code as u32));
        if let Some(own) = had.filter(|own| has_room(own, size)) {
            return Ok(Some(own.clone()));
        }
        let size = grown(size, had);
        let drawn = reach(renderers, worker, take.from)?.egl_context().dmabuf_render_formats().clone();
        let mut failed = None;
        let layouts = layouts.iter().map(|modifier| Format { code, modifier: *modifier });
        for format in layouts.filter(|format| drawn.contains(format)) {
            match self.make(take, take.from, (size.w, size.h), format) {
                Ok(own) if own.format() == format && own.num_planes() == 1 => {
                    self.steps.insert((take.from, code as u32), own.clone());
                    self.note((take.from, take.to), |found| found.buffers += 1);
                    return Ok(Some(own));
                }
                Ok(_) => {}
                Err(error) => failed = Some(error),
            }
        }
        failed.map_or(Ok(None), Err)
    }

    /// Opens Vulkan on the GPU that has the buffer, if it is not.
    fn open_vulkan(&mut self, renderers: &mut Renderers, worker: &Worker, take: &Take<'_>) -> Result<(), Failure> {
        let (from, to) = (take.from, take.to);
        let copies_only = match self.vulkan.entry(from) {
            Entry::Occupied(entry) => entry.get().copies_only,
            Entry::Vacant(entry) => {
                let before = self.closed.get(&from).copied();
                if before.is_some_and(|it| it.rests()) {
                    return Err("there is no Vulkan".into());
                }
                let gles = reach(renderers, worker, from)?;
                match Vulkan::open(gles.egl_context().display()) {
                    Ok(vulkan) => {
                        self.closed.remove(&from);
                        entry.insert(vulkan).copies_only
                    }
                    Err(error) => {
                        if before.is_none() {
                            tracing::warn!(%error, ?from, "no copies by Vulkan");
                        }
                        self.closed.insert(from, Failed::again(before));
                        return Err(error);
                    }
                }
            }
        };
        let new = || ByVulkan { copies_only, buffers: 0, is_busy: false, drawn_first: 0, layouts: Vec::new() };
        self.note((from, to), |found| found.vulkan.get_or_insert_with(new).copies_only = copies_only);
        Ok(())
    }

    /// A buffer of the GPU that is to have the picture, large enough, into which a pattern came right from such a buffer.
    fn into(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        size: Size<i32, Pixels>,
    ) -> Result<Option<(Dmabuf, Dmabuf)>, Failure> {
        let (pair, code) = ((take.from, take.to), take.dmabuf.format().code);
        let had = self.into.get(&pair);
        let larger = grown(size, had.map(|(own, _)| own));
        let had = had.filter(|(own, _)| has_room(own, size)).cloned();
        let mut failed = None;
        for own in std::iter::once(None).chain(ALIGNED.map(Some)) {
            let own = match (own, &had) {
                (None, Some((own, _))) => own.clone(),
                (None, None) => continue,
                (Some(aligned), _) => self.linear(take, take.to, (up_to(larger.w, aligned), larger.h))?,
            };
            let pitch = own.strides().next().unwrap_or(0);
            match self.comes_right(renderers, worker, take, pitch) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) if is_lost(&error) => return Err(error),
                Err(error) => {
                    failed = Some(error);
                    continue;
                }
            }
            let is_new = had.as_ref().is_none_or(|had| had.0 != own);
            let both = match &had {
                Some(both) if !is_new && both.1.format().code == code => both.clone(),
                _ => (own.clone(), seen_as(&own, own.size(), code, pitch)?),
            };
            self.note(pair, |found| found.buffers += u32::from(is_new));
            self.into.insert(pair, both.clone());
            return Ok(Some(both));
        }
        failed.map_or(Ok(None), Err)
    }

    /// Whether a GPU reads what Vulkan took on the other one from such a buffer. Each layout is tried until its pattern was
    /// compared once: what ended before that, as when the GPU is lost, says nothing of it.
    fn comes_right(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        into: u32,
    ) -> Result<bool, Failure> {
        let (pair, (Format { code, modifier }, pitch, _)) = ((take.from, take.to), take.kind());
        let (format, modifier) = (code.to_string(), u64::from(modifier));
        let is_it = |it: &&Tried| (it.modifier, it.pitch, it.into) == (modifier, pitch, into) && it.format == format;
        let known = self.all(|all| all.get(&pair)?.vulkan.as_ref()?.layouts.iter().find(is_it).map(|it| it.is_right));
        if let Some(known) = known {
            return Ok(known);
        }
        let tried = self.try_layout(renderers, worker, take, into);
        let is_right = tried.inspect_err(|error| {
            tracing::info!(%error, from = ?pair.0, to = ?pair.1, format, modifier, pitch, into, "no pattern went by Vulkan");
        })?;
        tracing::info!(from = ?pair.0, to = ?pair.1, format, modifier, pitch, into, is_right, "a pattern went by Vulkan");
        let tried = Tried { modifier, format, pitch, into, is_right };
        self.note(pair, |found| found.vulkan.iter_mut().for_each(|vulkan| vulkan.layouts.push(tried.clone())));
        Ok(is_right)
    }

    fn try_layout(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        into: u32,
    ) -> Result<bool, Failure> {
        let (format, pitch, _) = take.kind();
        let (width, wide) = (i32::try_from(pitch / 4)?, i32::try_from(into / 4)?);
        if width == 0 || !into.is_multiple_of(4) {
            return Ok(false);
        }
        let rows = if format.modifier == Modifier::Linear { ROWS } else { ROWS_OF_BLOCKS };
        let size = Size::<i32, Pixels>::from((width, rows));
        let mut sample = if format.modifier == Modifier::Linear {
            let memory = self.linear(take, take.from, (up_to(width + 1, 256), rows))?;
            seen_as(&memory, size, format.code, pitch)?
        } else {
            self.make(take, take.from, (width, rows), format)?
        };
        let target = self.linear(take, take.to, (wide, rows))?;
        if target.strides().next() != Some(into) {
            return Err("the other GPU makes no such buffer again".into());
        }
        let named = seen_as(&target, target.size(), format.code, into)?;

        let pattern = pattern(size);
        let gles = reach(renderers, worker, take.from)?;
        let source = gles.import_memory(&pattern, Fourcc::Abgr8888, size, false)?;
        let own = sample.size();
        draw(gles, &source, (&mut sample, own), size, &[Rectangle::from_size(size)], 0)?.wait()?;

        let part = Rectangle::from_size((width.min(wide), rows).into());
        let seen = self
            .copy(renderers, worker, take, (&sample, &[part], &target), |gles| read(gles, take, &named, part.size))?;
        let row = part.size.w as usize * 4;
        let sent = pattern.chunks_exact(width as usize * 4).flat_map(|line| &line[..row]);
        Ok(seen.iter().eq(sent))
    }

    /// A new buffer on one of the two GPUs. That there is none now says nothing of the next time.
    fn make(&mut self, take: &Take<'_>, device: DeviceId, size: (i32, i32), format: Format) -> Result<Dmabuf, Failure> {
        if take.faults.full == Some(device) {
            return Err("a test has it make no buffer".into());
        }
        Ok(self.buffers.get_mut(&device).ok_or("it makes no buffers")?(size, format)?)
    }

    /// Makes one with its rows one after the other.
    fn linear(&mut self, take: &Take<'_>, device: DeviceId, size: (i32, i32)) -> Result<Dmabuf, Failure> {
        let format = Format { code: Fourcc::Argb8888, modifier: Modifier::Linear };
        let made = self.make(take, device, size, format)?;
        if made.format() == format {
            return Ok(made);
        }
        // A driver that knows no modifiers says nothing of the layout, but it was asked for this one.
        let pitch = made.strides().next().unwrap_or(0);
        seen_as(&made, made.size(), format.code, pitch)
    }

    /// Whether a GPU reads what the other one has written with so many bytes from one row to the next. It is tried until the
    /// pattern was compared once.
    fn is_right(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        pitch: u32,
    ) -> Result<bool, Failure> {
        let pair = (take.from, take.to);
        if let Some(known) = self.all(|all| all.get(&pair).and_then(|found| found.pitches.get(&pitch).copied())) {
            return Ok(known);
        }
        let tried = self.try_pitch(renderers, worker, take, pitch);
        let is_right = tried.inspect_err(|error| {
            tracing::info!(%error, from = ?pair.0, to = ?pair.1, pitch, "no pattern went from one GPU to another");
        })?;
        tracing::info!(from = ?pair.0, to = ?pair.1, pitch, is_right, "a pattern went from one GPU to another");
        self.note(pair, |found| _ = found.pitches.insert(pitch, is_right));
        Ok(is_right)
    }

    fn try_pitch(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
        pitch: u32,
    ) -> Result<bool, Failure> {
        let width = i32::try_from(pitch / 4)?;
        if !pitch.is_multiple_of(4) || width == 0 {
            return Ok(false);
        }
        let size = Size::<i32, Pixels>::from((width, ROWS));
        let memory = self.linear(take, take.from, (up_to(width, 256), ROWS))?;
        let mut sample = seen_as(&memory, size, memory.format().code, pitch)?;
        let pattern = pattern(size);

        let gles = reach(renderers, worker, take.from)?;
        let source = gles.import_memory(&pattern, Fourcc::Abgr8888, size, false)?;
        let whole = [Rectangle::from_size(size)];
        let drawn = draw(gles, &source, (&mut sample, size), size, &whole, 0)?;

        let gles = reach(renderers, worker, take.to)?;
        wait_for(gles, &drawn)?;
        Ok(read(gles, take, &sample, size)? == pattern)
    }
}

impl Faults {
    /// Whether a GPU takes a buffer as a texture and as nothing else.
    pub(super) fn is_sampled(&self, gles: &GlesRenderer, device: DeviceId, dmabuf: &Dmabuf) -> bool {
        self.sampled == Some(device) || !gles.egl_context().dmabuf_render_formats().contains(&dmabuf.format())
    }

    /// How many pixels beside its place this GPU sees what is in a buffer.
    fn shift(&self, device: DeviceId, of: &Dmabuf) -> i32 {
        let pitch = of.strides().next().unwrap_or(0);
        let is_wrong = self.misread.is_some_and(|(wrong, right)| wrong == device && !pitch.is_multiple_of(right));
        i32::from(is_wrong) * 4
    }
}

impl Took {
    fn add(&mut self, took: Duration) {
        let took = took.as_secs_f64() * 1000.;
        self.copies += 1;
        self.milliseconds += took;
        self.longest = self.longest.max(took);
    }
}

impl Take<'_> {
    fn kind(&self) -> Kind {
        let size = self.dmabuf.size();
        (self.dmabuf.format(), self.dmabuf.strides().next().unwrap_or(0), (size.w, size.h))
    }

    /// What is different, or all of it for a new texture.
    pub(super) fn different(&self) -> Vec<Piece> {
        if self.texture.is_some() { self.pieces.to_vec() } else { vec![Rectangle::from_size(self.dmabuf.size())] }
    }
}

/// Different from the ones beside it, in both directions.
fn point(x: i32, y: i32) -> [u8; 4] {
    let part = |of: i32| (of % 256) as u8;
    [part(x * 7 + y * 31), part(y * 5 + x / 256 * 13), part((x / 9 + y / 7) % 2 * 200), 255]
}

fn pattern(size: Size<i32, Pixels>) -> Vec<u8> {
    (0..size.h).flat_map(|y| (0..size.w).flat_map(move |x| point(x, y))).collect()
}

fn has_room(own: &Dmabuf, size: Size<i32, Pixels>) -> bool {
    own.size().w >= size.w && own.size().h >= size.h
}

/// Large enough for this and for what the last buffer was made for. Two windows, one wide and one high, would else have a
/// new one made for each copy.
fn grown(size: Size<i32, Pixels>, had: Option<&Dmabuf>) -> Size<i32, Pixels> {
    had.map_or(size, |had| (size.w.max(had.size().w), size.h.max(had.size().h)).into())
}

fn up_to(length: i32, aligned: i32) -> i32 {
    (length + aligned - 1) / aligned * aligned
}

/// Waits until the GPU that has a client's buffer reads it no more, for whatever did not work can have begun to. The client gets
/// it back after this.
fn read_no_more(renderers: &mut Renderers, worker: &Worker, take: &Take<'_>) -> Result<(), Failure> {
    Ok(finish(reach(renderers, worker, take.from)?)?)
}

/// The GPU that the thread goes on with.
fn reach<'a>(renderers: &'a mut Renderers, worker: &Worker, device: DeviceId) -> Result<&'a mut GlesRenderer, Failure> {
    worker.reach(device, false);
    Ok(renderers.get_mut(&device).ok_or("the GPU is closed")?)
}

fn import(gles: &mut GlesRenderer, device: DeviceId, dmabuf: &Dmabuf, faults: Faults) -> Result<GlesTexture, Failure> {
    if faults.unread == Some(device) {
        return Err("a test has it read nothing".into());
    }
    if !can_reach(gles, dmabuf) {
        return Err("it cannot reach that memory".into());
    }
    Ok(gles.import_dmabuf(dmabuf, None)?)
}

/// Something with the same picture that its pixels can be read from. A driver can take a buffer as a texture only, and that is
/// drawn into one of ours first, the right way up.
pub(super) fn readable(
    gles: &mut GlesRenderer,
    source: &GlesTexture,
    is_sampled: bool,
) -> Result<GlesTexture, Failure> {
    // Of `XR30` a driver can tell EGL that it draws into it, and refuse it here.
    if !is_sampled && gles.bind(&mut source.clone()).is_ok() {
        return Ok(source.clone());
    }
    let size = source.size();
    let mut copy: GlesTexture = gles.create_buffer(Fourcc::Abgr8888, size)?;
    let _ = draw(gles, source, (&mut copy, size), size, &[Rectangle::from_size(size)], 0)?;
    Ok(copy)
}

/// Draws these pieces of a picture at their place in a target of some size, in place of what was there.
fn draw<T>(
    gles: &mut GlesRenderer,
    source: &GlesTexture,
    (target, whole): (&mut T, Size<i32, Pixels>),
    size: Size<i32, Pixels>,
    pieces: &[Piece],
    shift: i32,
) -> Result<SyncPoint, Failure>
where
    GlesRenderer: Bind<T>,
{
    let whole = Size::<i32, Physical>::from((whole.w, whole.h));
    let mut bound = gles.bind(target)?;
    let mut frame = gles.render(&mut bound, whole, Transform::Normal)?;
    let pieces: Vec<Rectangle<i32, Physical>> = pieces
        .iter()
        .map(|piece| Rectangle::new((piece.loc.x, piece.loc.y).into(), (piece.size.w, piece.size.h).into()))
        .collect();
    let from = Rectangle::new((f64::from(shift), 0.).into(), size.to_f64());
    let to = Rectangle::from_size((size.w, size.h).into());
    // What is opaque is not mixed with what was there, which would show through a window that is seen through.
    frame.render_texture_from_to(source, from, to, &pieces, &pieces, Transform::Normal, 1., None, &[])?;
    Ok(frame.finish()?)
}

/// What the GPU that is to have the picture sees in a buffer.
fn read(gles: &mut GlesRenderer, take: &Take<'_>, from: &Dmabuf, size: Size<i32, Pixels>) -> Result<Vec<u8>, Failure> {
    let source = import(gles, take.to, from, take.faults)?;
    let mut seen: GlesTexture = gles.create_buffer(Fourcc::Abgr8888, size)?;
    let (whole, shift) = (Rectangle::from_size(size), take.faults.shift(take.to, from));
    let _ = draw(gles, &source, (&mut seen, size), size, &[whole], shift)?;
    let mapping = gles.copy_texture(&seen, whole, Fourcc::Abgr8888)?;
    Ok(gles.map_texture(&mapping)?.to_vec())
}

/// Has a GPU wait for another one. Says whether it does, which takes a fence that its driver knows.
fn wait(gles: &mut GlesRenderer, fence: Option<OwnedFd>) -> Result<bool, Failure> {
    let display = gles.egl_context().display().clone();
    let fence = fence.filter(|_| EGLFence::supports_importing(&display));
    let Some(fence) = fence else { return Ok(false) };
    // Mesa takes a fence only while a context of this display is the thread's, and the last one was the other GPU's.
    Ok(gles.with_context(|_| EGLFence::import(&display, fence).is_ok_and(|fence| fence.wait(&display).is_ok()))?)
}

/// The same for what it draws. Without a fence the wait is here.
fn wait_for(gles: &mut GlesRenderer, drawn: &SyncPoint) -> Result<(), Failure> {
    if !wait(gles, drawn.export())? {
        drawn.wait().map_err(|_| "the wait for the other GPU was broken off")?;
    }
    Ok(())
}

/// The first rows of a linear buffer with another format or pitch, which is only another way to count its bytes.
fn seen_as(memory: &Dmabuf, size: Size<i32, Pixels>, code: Fourcc, pitch: u32) -> Result<Dmabuf, Failure> {
    let mut other = Dmabuf::builder(size, code, Modifier::Linear, DmabufFlags::empty());
    let (handle, offset) = memory.handles().zip(memory.offsets()).next().ok_or("it has no memory")?;
    other.add_plane(handle.as_fd().try_clone_to_owned()?, offset, pitch);
    Ok(other.build().ok_or("it has no memory")?)
}

#[cfg(test)]
mod tests {
    use dwerg_render::Renderer;

    use super::*;

    #[test]
    fn what_a_driver_takes_as_a_texture_only_is_read_as_it_is() {
        let mut renderer = Renderer::software().unwrap();
        let gles = renderer.gles();
        let size = Size::from((37, 21));
        let whole = Rectangle::from_size(size);
        let sent = pattern(size);
        let source = gles.import_memory(&sent, Fourcc::Abgr8888, size, false).unwrap();
        for is_sampled in [false, true] {
            let from = readable(gles, &source, is_sampled).unwrap();
            let mapping = gles.copy_texture(&from, whole, Fourcc::Abgr8888).unwrap();
            assert!(gles.map_texture(&mapping).unwrap() == sent, "drawn first: {is_sampled}");
        }
    }
}
