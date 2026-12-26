//! The ways by which the upload thread takes a picture from one GPU to another, the best one first. Whether a GPU reads the
//! memory of another one right is tried with a pattern for each pitch, for a driver can read it wrongly and report nothing.

use std::{
    collections::BTreeMap,
    os::fd::AsFd as _,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use dwerg_render::DeviceId;
use serde::{Deserialize, Serialize};
use smithay::{
    backend::{
        allocator::{
            Buffer as _, Fourcc, Modifier,
            dmabuf::{Dmabuf, DmabufFlags},
            format::{get_bpp, has_alpha},
        },
        egl::fence::EGLFence,
        renderer::{
            Bind, ExportMem as _, Frame as _, ImportDma as _, ImportMem as _, Offscreen as _, Renderer as _,
            gles::{GlesError, GlesRenderer, GlesTexture},
            sync::SyncPoint,
        },
    },
    utils::{Buffer as Pixels, Physical, Rectangle, Size, Transform},
};

use super::{
    across,
    upload::{Piece, Worker, finish},
};

/// Makes a buffer in memory of a GPU, `ARGB8888` with its rows one after the other, at least so wide and high.
pub type Linear = Box<dyn FnMut((i32, i32)) -> Result<Dmabuf, String> + Send>;

/// How a picture goes to another GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Way {
    /// The other GPU reads the client's buffer.
    Imported,
    /// The GPU that has it draws it into a buffer of ours that the other one reads.
    Between,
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
    /// The ways that pictures went.
    pub ways: BTreeMap<Way, Took>,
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
type Failure = Box<dyn std::error::Error>;

/// The rows of the pattern. A wrong pitch is seen in the second one.
const ROWS: i32 = 32;
/// What the width of a buffer of ours is a multiple of, in pixels. The next one is tried when the pitch of the last is read
/// wrongly.
const ALIGNED: [i32; 3] = [64, 256, 1024];

/// On the thread.
pub(super) struct Ways {
    linear: BTreeMap<DeviceId, Linear>,
    /// One for each pair, since the thread waits for each copy.
    between: BTreeMap<(DeviceId, DeviceId), Dmabuf>,
    found: All,
}

impl Ways {
    pub(super) fn new(found: All) -> Self {
        Self { linear: BTreeMap::new(), between: BTreeMap::new(), found }
    }

    pub(super) fn open(&mut self, device: DeviceId, linear: Option<Linear>) {
        self.linear.extend(linear.map(|linear| (device, linear)));
    }

    pub(super) fn close(&mut self, device: DeviceId) {
        self.linear.remove(&device);
        self.between.retain(|(from, to), _| *from != device && *to != device);
        self.all(|all| all.retain(|(from, to), _| *from != device && *to != device));
    }

    /// The buffers between two GPUs are made again when they are needed.
    pub(super) fn clean(&mut self) {
        self.between.clear();
    }

    fn all<T>(&self, look: impl FnOnce(&mut BTreeMap<(DeviceId, DeviceId), Found>) -> T) -> T {
        look(&mut self.found.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn note(&self, pair: (DeviceId, DeviceId), note: impl FnOnce(&mut Found)) {
        let new = || Found { from: pair.0.0, to: pair.1.0, pitches: BTreeMap::new(), ways: BTreeMap::new() };
        self.all(|all| note(all.entry(pair).or_insert_with(new)));
    }

    /// Gives a texture on one GPU what a buffer has on another one, or makes a new one. None if either is closed.
    pub(super) fn take(
        &mut self,
        renderers: &mut Renderers,
        worker: &Worker,
        take: &Take<'_>,
    ) -> Result<Option<GlesTexture>, GlesError> {
        let (began, pair) = (Instant::now(), (take.from, take.to));
        if !renderers.contains_key(&take.from) || !renderers.contains_key(&take.to) {
            return Ok(None);
        }
        let mut done = None;
        // Its rows would have to be turned.
        if !take.dmabuf.y_inverted() {
            for way in [Way::Imported, Way::Between] {
                let tried = match way {
                    Way::Imported => self.imported(renderers, worker, take),
                    _ => self.through(renderers, worker, take),
                };
                match tried {
                    Ok(Some(texture)) => {
                        done = Some((way, texture));
                        break;
                    }
                    Ok(None) => {}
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
        let size = take.dmabuf.size();
        let Some(mut between) = self.buffer(renderers, worker, take, size)? else { return Ok(None) };
        let own = between.size();
        let gles = reach(renderers, worker, take.from)?;
        let source = import(gles, take.from, take.dmabuf, take.faults)?;
        let drawn = draw(gles, &source, (&mut between, own), size, &take.different(), 0)?;
        let gles = reach(renderers, worker, take.to)?;
        wait(gles, &drawn)?;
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
        let fits = |own: &&Dmabuf| own.size().w >= size.w && own.size().h >= size.h;
        if let Some(own) = self.between.get(&pair).filter(fits) {
            return Ok(Some(own.clone()));
        }
        for aligned in ALIGNED {
            let Some(linear) = self.linear.get_mut(&take.from) else { return Ok(None) };
            let own = linear(((size.w + aligned - 1) / aligned * aligned, size.h))?;
            let pitch = own.strides().next().unwrap_or(0);
            if self.is_right(renderers, worker, take, pitch) {
                self.between.insert(pair, own.clone());
                return Ok(Some(own));
            }
        }
        Ok(None)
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
        let linear = self.linear.get_mut(&take.from).ok_or("it makes no such buffers")?;
        let memory = linear(((width + 255) / 256 * 256, ROWS))?;
        let mut sample = with_pitch(&memory, size, pitch)?;
        let pattern: Vec<u8> = (0..ROWS).flat_map(|y| (0..width).flat_map(move |x| point(x, y))).collect();

        let gles = reach(renderers, worker, take.from)?;
        let source = gles.import_memory(&pattern, Fourcc::Abgr8888, size, false)?;
        let whole = [Rectangle::from_size(size)];
        let drawn = draw(gles, &source, (&mut sample, size), size, &whole, 0)?;

        let gles = reach(renderers, worker, take.to)?;
        wait(gles, &drawn)?;
        let source = import(gles, take.to, &sample, take.faults)?;
        let mut seen: GlesTexture = gles.create_buffer(Fourcc::Abgr8888, size)?;
        let shift = take.faults.shift(take.to, &sample);
        let _ = draw(gles, &source, (&mut seen, size), size, &whole, shift)?;
        let mapping = gles.copy_texture(&seen, Rectangle::from_size(size), Fourcc::Abgr8888)?;
        Ok(gles.map_texture(&mapping)? == pattern)
    }
}

impl Faults {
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

/// The GPU that the thread goes on with.
fn reach<'a>(renderers: &'a mut Renderers, worker: &Worker, device: DeviceId) -> Result<&'a mut GlesRenderer, Failure> {
    worker.reach(device, false);
    Ok(renderers.get_mut(&device).ok_or("the GPU is closed")?)
}

fn import(gles: &mut GlesRenderer, device: DeviceId, dmabuf: &Dmabuf, faults: Faults) -> Result<GlesTexture, Failure> {
    if faults.unread == Some(device) {
        return Err("a test has it read nothing".into());
    }
    Ok(gles.import_dmabuf(dmabuf, None)?)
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

/// Has a GPU wait for what another one draws, or waits here if the drivers have no fences for each other.
fn wait(gles: &mut GlesRenderer, drawn: &SyncPoint) -> Result<(), Failure> {
    let display = gles.egl_context().display().clone();
    let fence = EGLFence::supports_importing(&display).then(|| drawn.export()).flatten();
    if let Some(fence) = fence.and_then(|fence| EGLFence::import(&display, fence).ok())
        && gles.with_context(|_| fence.wait(&display))?.is_ok()
    {
        return Ok(());
    }
    drawn.wait().map_err(|_| "the wait for the other GPU was broken off")?;
    Ok(())
}

/// The first rows of a buffer as one with another pitch, which is only another way to count its bytes.
fn with_pitch(memory: &Dmabuf, size: Size<i32, Pixels>, pitch: u32) -> Result<Dmabuf, Failure> {
    let format = memory.format();
    let mut other = Dmabuf::builder(size, format.code, format.modifier, DmabufFlags::empty());
    let (handle, offset) = memory.handles().zip(memory.offsets()).next().ok_or("it has no memory")?;
    other.add_plane(handle.as_fd().try_clone_to_owned()?, offset, pitch);
    Ok(other.build().ok_or("it has no memory")?)
}
