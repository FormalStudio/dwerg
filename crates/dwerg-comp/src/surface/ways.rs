//! The ways by which the upload thread takes a picture from one GPU to another, the best one first. Whether a GPU reads the
//! memory of another one right is tried with a pattern for each pitch, for a driver can read it wrongly and report nothing.

use std::{
    collections::{BTreeMap, HashSet, btree_map::Entry},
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
            dmabuf::{Dmabuf, DmabufFlags},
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
    vulkan::Vulkan,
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
/// What the width of a buffer of ours is a multiple of, in pixels. The next one is tried when the pitch of the last is read
/// wrongly.
const ALIGNED: [i32; 3] = [64, 256, 1024];

/// On the thread.
pub(super) struct Ways {
    buffers: BTreeMap<DeviceId, Buffers>,
    /// One for each pair, since the thread waits for each copy.
    between: BTreeMap<Pair, Dmabuf>,
    /// None if it cannot be used there.
    vulkan: BTreeMap<DeviceId, Option<Vulkan>>,
    /// What Vulkan copies into, and the same with the format of what is in it.
    into: BTreeMap<Pair, (Dmabuf, Dmabuf)>,
    /// What a way was found not to be for.
    never: HashSet<(Pair, Way, Kind)>,
    found: All,
}

impl Ways {
    pub(super) fn new(found: All) -> Self {
        let (buffers, between, vulkan) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        Self { buffers, between, vulkan, into: BTreeMap::new(), never: HashSet::new(), found }
    }

    pub(super) fn open(&mut self, device: DeviceId, buffers: Option<Buffers>) {
        self.buffers.extend(buffers.map(|buffers| (device, buffers)));
    }

    pub(super) fn close(&mut self, device: DeviceId) {
        let stays = |(from, to): &Pair| *from != device && *to != device;
        self.buffers.remove(&device);
        self.vulkan.remove(&device);
        self.between.retain(|pair, _| stays(pair));
        self.into.retain(|pair, _| stays(pair));
        self.never.retain(|(pair, ..)| stays(pair));
        self.all(|all| all.retain(|pair, _| stays(pair)));
    }

    /// What is between two GPUs is made again when it is needed.
    pub(super) fn clean(&mut self) {
        self.between.clear();
        self.into.clear();
        self.vulkan.clear();
        self.never.clear();
    }

    /// Lets go of what clients have let go of.
    pub(super) fn rest(&mut self) {
        for (device, vulkan) in self.vulkan.iter_mut().filter_map(|(device, it)| Some((device, it.as_mut()?))) {
            vulkan.forget_gone();
            let mut all = self.found.lock().unwrap_or_else(PoisonError::into_inner);
            let of = all.iter_mut().filter(|((from, _), _)| from == device);
            of.filter_map(|(_, found)| found.vulkan.as_mut()).for_each(|found| found.buffers = vulkan.buffers());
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
                let never = (pair, way, take.kind());
                if self.never.contains(&never) {
                    continue;
                }
                let tried = match way {
                    Way::Imported => self.imported(renderers, worker, take),
                    Way::Between => self.through(renderers, worker, take),
                    _ => self.by_vulkan(renderers, worker, take),
                };
                match tried {
                    Ok(Some(texture)) => {
                        done = Some((way, texture));
                        break;
                    }
                    Ok(None) => {
                        // A window that is made larger has a new size in each frame.
                        if self.never.len() > 200 {
                            self.never.clear();
                        }
                        self.never.insert(never);
                    }
                    Err(error) => tracing::debug!(%error, ?pair, ?way, "a picture goes to another GPU by the next way"),
                }
            }
        }
        let (way, texture) = match done {
            Some(done) => done,
            None => match across::read_back(renderers, worker, take)? {
                Some(texture) => (Way::Read, texture),
                None => return Ok(None),
            },
        };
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
            || !self.is_right(renderers, worker, take, pitch)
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
        let _ = draw(gles, &source, (&mut texture, size), size, &take.different(), shift)?;
        finish(gles)?;
        Ok(texture)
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
        for aligned in ALIGNED {
            let own = match self.linear(take.from, (up_to(size.w, aligned), size.h)) {
                Ok(own) => own,
                Err(error) => {
                    tracing::debug!(%error, from = ?take.from, "it makes no buffer for another GPU");
                    return Ok(None);
                }
            };
            let pitch = own.strides().next().unwrap_or(0);
            if self.is_right(renderers, worker, take, pitch) {
                self.between.insert(pair, own.clone());
                self.note(pair, |found| found.buffers += 1);
                return Ok(Some(own));
            }
        }
        Ok(None)
    }

    /// The GPU that has the buffer copies what is different into one that the other GPU has made, by Vulkan.
    fn by_vulkan(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
    ) -> Result<Option<GlesTexture>, Failure> {
        let (size, format) = (take.dmabuf.size(), take.dmabuf.format());
        if take.dmabuf.num_planes() != 1
            || get_bpp(format.code) != Some(32)
            || !self.has_vulkan(renderers, worker, take)?
        {
            return Ok(None);
        }
        let Some((into, named)) = self.into(renderers, worker, take, size)? else { return Ok(None) };
        worker.reach(take.from, false);
        let vulkan = self.vulkan.get_mut(&take.from).and_then(Option::as_mut).ok_or("Vulkan is gone")?;
        let fence = vulkan.copy(take.dmabuf, &take.different(), &into)?;
        if !wait(reach(renderers, worker, take.to)?, fence)? {
            worker.reach(take.from, false);
            vulkan.wait()?;
        }
        Self::fill(reach(renderers, worker, take.to)?, take, &named).map(Some)
    }

    /// Whether Vulkan can be used on the GPU that has the buffer. That is looked for once.
    fn has_vulkan(&mut self, renderers: &mut Renderers, worker: &Worker, take: &Take<'_>) -> Result<bool, Failure> {
        let (from, to) = (take.from, take.to);
        if let Entry::Vacant(entry) = self.vulkan.entry(from) {
            let gles = reach(renderers, worker, from)?;
            let opened = Vulkan::open(gles.egl_context().display());
            let opened = opened.inspect_err(|error| tracing::warn!(%error, ?from, "no copies by Vulkan"));
            entry.insert(opened.ok());
        }
        let Some(Some(vulkan)) = self.vulkan.get(&from) else { return Ok(false) };
        let copies_only = vulkan.copies_only;
        let new = || ByVulkan { copies_only, buffers: 0, layouts: Vec::new() };
        self.note((from, to), |found| found.vulkan.get_or_insert_with(new).copies_only = copies_only);
        Ok(true)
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
        for own in std::iter::once(None).chain(ALIGNED.map(Some)) {
            let own = match (own, &had) {
                (None, Some((own, _))) => own.clone(),
                (None, None) => continue,
                (Some(aligned), _) => self.linear(take.to, (up_to(larger.w, aligned), larger.h))?,
            };
            let pitch = own.strides().next().unwrap_or(0);
            if !self.comes_right(renderers, worker, take, pitch) {
                continue;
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
        Ok(None)
    }

    /// Whether a GPU reads what Vulkan took on the other one from such a buffer. It is tried once for each layout.
    fn comes_right(&mut self, renderers: &mut Renderers, worker: &Worker, take: &Take<'_>, into: u32) -> bool {
        let (pair, (Format { code, modifier }, pitch, _)) = ((take.from, take.to), take.kind());
        let (format, modifier) = (code.to_string(), u64::from(modifier));
        let is_it = |it: &&Tried| (it.modifier, it.pitch, it.into) == (modifier, pitch, into) && it.format == format;
        let known = self.all(|all| all.get(&pair)?.vulkan.as_ref()?.layouts.iter().find(is_it).map(|it| it.is_right));
        if let Some(known) = known {
            return known;
        }
        let tried = self.try_layout(renderers, worker, take, into);
        let error = tried.as_ref().err().map(ToString::to_string);
        let is_right = tried.unwrap_or(false);
        tracing::info!(from = ?pair.0, to = ?pair.1, format, modifier, pitch, into, is_right, error, "a pattern went by Vulkan");
        let tried = Tried { modifier, format, pitch, into, is_right };
        self.note(pair, |found| found.vulkan.iter_mut().for_each(|vulkan| vulkan.layouts.push(tried.clone())));
        is_right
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
        let size = Size::<i32, Pixels>::from((width, ROWS));
        let mut sample = if format.modifier == Modifier::Linear {
            let memory = self.linear(take.from, (up_to(width + 1, 256), ROWS))?;
            seen_as(&memory, size, format.code, pitch)?
        } else {
            self.buffers.get_mut(&take.from).ok_or("it makes no buffers")?((width, ROWS), format)?
        };
        let target = self.linear(take.to, (wide, ROWS))?;
        if target.strides().next() != Some(into) {
            return Err("the other GPU makes no such buffer again".into());
        }
        let named = seen_as(&target, target.size(), format.code, into)?;

        let pattern = pattern(size);
        let gles = reach(renderers, worker, take.from)?;
        let source = gles.import_memory(&pattern, Fourcc::Abgr8888, size, false)?;
        let own = sample.size();
        draw(gles, &source, (&mut sample, own), size, &[Rectangle::from_size(size)], 0)?.wait()?;

        let part = Rectangle::from_size((width.min(wide), ROWS).into());
        let vulkan = self.vulkan.get_mut(&take.from).and_then(Option::as_mut).ok_or("Vulkan is gone")?;
        let fence = vulkan.copy(&sample, &[part], &target)?;
        let gles = reach(renderers, worker, take.to)?;
        if !wait(gles, fence)? {
            vulkan.wait()?;
        }
        let row = part.size.w as usize * 4;
        let sent = pattern.chunks_exact(width as usize * 4).flat_map(|line| &line[..row]);
        Ok(read(gles, take, &named, part.size)?.iter().eq(sent))
    }

    /// Makes one with its rows one after the other.
    fn linear(&mut self, device: DeviceId, size: (i32, i32)) -> Result<Dmabuf, Failure> {
        let format = Format { code: Fourcc::Argb8888, modifier: Modifier::Linear };
        let made = self.buffers.get_mut(&device).ok_or("it makes no buffers")?(size, format)?;
        if made.format() == format {
            return Ok(made);
        }
        // A driver that knows no modifiers says nothing of the layout, but it was asked for this one.
        let pitch = made.strides().next().unwrap_or(0);
        seen_as(&made, made.size(), format.code, pitch)
    }

    /// Whether a GPU reads what the other one has written with so many bytes from one row to the next. It is tried once.
    fn is_right(&mut self, renderers: &mut Renderers, worker: &Worker, take: &Take<'_>, pitch: u32) -> bool {
        let pair = (take.from, take.to);
        if let Some(known) = self.all(|all| all.get(&pair).and_then(|found| found.pitches.get(&pitch).copied())) {
            return known;
        }
        let tried = self.try_pitch(renderers, worker, take, pitch);
        let error = tried.as_ref().err().map(ToString::to_string);
        let is_right = tried.unwrap_or(false);
        tracing::info!(from = ?pair.0, to = ?pair.1, pitch, is_right, error, "a pattern went from one GPU to another");
        self.note(pair, |found| _ = found.pitches.insert(pitch, is_right));
        is_right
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
        let memory = self.linear(take.from, (up_to(width, 256), ROWS))?;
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
    let Some(fence) = fence.and_then(|fence| EGLFence::import(&display, fence).ok()) else { return Ok(false) };
    Ok(gles.with_context(|_| fence.wait(&display))?.is_ok())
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
