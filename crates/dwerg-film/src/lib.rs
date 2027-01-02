//! Films a display, a part of it or a window: H.264 packets, each as soon as its picture is encoded.
//!
//! One session of `ext-image-copy-capture-v1` lasts until what is filmed has another size or scale, and then a new one goes
//! on with the same film, whose pictures keep their size. They come through a few buffers that are used again, and are converted where the compositor wrote them. Must never show what the compositor covers in a recording, so
//! the only source is `dwerg_desktop_v1.recording_source`.

mod capture;
mod child;
mod encode;
pub mod h264;
pub mod matroska;
mod picture;

use std::{
    collections::VecDeque,
    fmt::Display,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail, ensure};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use wayland_client::{Connection, globals::GlobalList, protocol::wl_shm::WlShm};

use capture::{Place, Shot};
pub use child::send;
use encode::{Encoder, Kind};
use picture::{Part, Picture};

/// The most pictures in a second.
const RATE: u32 = 60;

/// A picture that stays is encoded again after this long. Who reads the film would wait for the next one otherwise, and
/// FFmpeg holds sound back until it has the video beside it.
const STILL: Duration = Duration::from_millis(500);

/// How often it looks whether it is to stop, when nothing moves.
const LOOKS: Duration = Duration::from_millis(50);

/// How long another program may take for a packet.
const PATIENCE: Duration = Duration::from_secs(3);

/// What is filmed.
#[derive(Clone)]
pub struct Ask {
    /// Somebody else has to read its socket, and every event wakes them.
    pub connection: Connection,
    pub globals: Arc<GlobalList>,
    pub shm: WlShm,
    pub desktop: DwergDesktopV1,
    /// The number that the desktop has for the display.
    pub output: u32,
    /// The window alone. One that is gone is never replaced with the display.
    pub window: Option<u32>,
    /// A part of the display instead of all of it.
    pub region: Option<Region>,
    /// Wakes the one who reads the socket, after this has looked for events and may have sorted some of theirs.
    pub wake: fn(&Connection) -> Result<()>,
}

/// A part of a display, which is at the same place of the desktop when the display gets another scale.
#[derive(Clone, Debug)]
pub struct Region {
    /// The name that the `wl_output` of the display has.
    pub display: String,
    /// Left, top, width and height, in logical pixels of the display.
    pub rect: [f64; 4],
}

impl Region {
    /// The pixels of it, on a display of these sizes. It moves as far as it has to when the display got smaller.
    fn within(&self, logical: (i32, i32), (width, height): (u32, u32)) -> Part {
        let [left, top, wide, high] = self.rect;
        let side = |from: f64, long: f64, logical: i32, pixels: u32| {
            let (logical, pixels) = (f64::from(logical.max(1)), f64::from(pixels));
            let from = from.min(logical - long).max(0.);
            let edge = |at: f64| (at * pixels / logical).round().clamp(0., pixels);
            let first = edge(from).min(pixels - 1.).max(0.);
            (first as usize, edge(from + long).max(first + 1.) as usize)
        };
        let ((left, right), (top, bottom)) = (side(left, wide, logical.0, width), side(top, high, logical.1, height));
        Part { left, top, right, bottom }
    }
}

/// An encoded picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    /// Each unit follows `00 00 00 01`. One that decoding can begin at has the parameter sets in front.
    pub data: Vec<u8>,
    /// Decoding can begin here.
    pub is_key: bool,
    /// When the display showed it, by `CLOCK_MONOTONIC`. Later in each packet than in the one before.
    pub at: Duration,
    /// Width and height, which are even and the same for the whole film.
    pub size: (u32, u32),
}

/// What the thread that encodes waits for.
enum Heard {
    Shot(Shot),
    /// There are no more pictures, or there never was one.
    Ended(Result<()>),
    /// What another program encoded, and whether decoding can begin there.
    Packet(Vec<u8>, bool),
    /// That program has closed its output.
    Silent,
}

/// Films until `stop` is set or what is filmed is gone or locked away. One that gets another size is fitted into the first one,
/// with black beside it. An error is one of the encoder, which can also be that not all pictures came back, or of the sink, or says why there was no picture at all. The sink is called on this thread, and while it waits no picture is
/// encoded and soon none is asked for.
pub fn film(ask: Ask, stop: &AtomicBool, sink: impl FnMut(Packet) -> Result<()>) -> Result<()> {
    let (tell, heard) = mpsc::channel();
    let (free, freed) = async_channel::unbounded();
    std::thread::scope(|scope| {
        let told = tell.clone();
        let thread = std::thread::Builder::new().name("film".into());
        thread.spawn_scoped(scope, move || {
            let result = capture::run(&ask, &told, &freed);
            told.send(Heard::Ended(result)).ok();
        })?;
        // The other thread ends when this has dropped `free`.
        let (waiting, times) = (VecDeque::new(), VecDeque::new());
        Work { stop, heard, tell, free, waiting, times, last: None, sink }.run(None)
    })
}

struct Work<'a, S> {
    stop: &'a AtomicBool,
    heard: Receiver<Heard>,
    tell: Sender<Heard>,
    free: async_channel::Sender<Place>,
    /// What came while the first packet was waited for.
    waiting: VecDeque<Heard>,
    /// Of the pictures that another program has and has not sent the packet of: when they were shown, and when it got them.
    times: VecDeque<(Duration, Instant)>,
    last: Option<Duration>,
    sink: S,
}

impl<S: FnMut(Packet) -> Result<()>> Work<'_, S> {
    fn run(mut self, mut film: Option<(Picture, Encoder)>) -> Result<()> {
        let mut pushed = Instant::now();
        while !self.stops() {
            let still = if film.is_some() { STILL.saturating_sub(pushed.elapsed()) } else { LOOKS };
            match self.next(still.min(LOOKS)) {
                Some(Heard::Shot(shot)) => {
                    let Some((picture, _)) = &mut film else {
                        film = self.begin(&shot)?;
                        pushed = Instant::now();
                        continue;
                    };
                    let is_new = picture.take(&shot);
                    self.free.try_send(shot.place).ok();
                    // Pictures that change nothing here do not hold the next packet back either.
                    if !is_new && pushed.elapsed() < STILL {
                        continue;
                    }
                    self.push(&mut film, if is_new { shot.at } else { now() })?;
                    pushed = Instant::now();
                }
                Some(Heard::Ended(result)) => {
                    if film.is_none() {
                        return result;
                    }
                    if let Err(error) = result {
                        tracing::debug!("the film ends: {error:#}");
                    }
                    break;
                }
                Some(Heard::Packet(data, is_key)) => self.got(&film, data, is_key)?,
                Some(Heard::Silent) => bail!("the encoder has ended"),
                None if pushed.elapsed() >= STILL && film.is_some() => {
                    self.push(&mut film, now())?;
                    pushed = Instant::now();
                }
                None => {}
            }
        }
        // The last picture was there until now.
        self.push(&mut film, now())?;
        if let Some((_, Encoder::Child(child))) = &mut film {
            child.finish();
            let until = Instant::now() + PATIENCE;
            while !self.times.is_empty() {
                match self.next(until.saturating_duration_since(Instant::now())) {
                    Some(Heard::Packet(data, is_key)) => self.got(&film, data, is_key)?,
                    Some(Heard::Silent) | None => bail!("the last {} pictures were not encoded", self.times.len()),
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }

    fn stops(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn next(&mut self, wait: Duration) -> Option<Heard> {
        if let Some(heard) = self.waiting.pop_front() {
            return Some(heard);
        }
        // It has a sender of its own, so they are never all gone.
        self.heard.recv_timeout(wait).ok()
    }

    /// Takes the first encoder that makes something of the first picture, or none when it is to stop.
    fn begin(&mut self, shot: &Shot) -> Result<Option<(Picture, Encoder)>> {
        let size = Picture::new(shot.region).size;
        let all = Kind::all(size).into_iter();
        let all = all.map(|kind| (kind.to_string(), move |tell: &Sender<Heard>| Encoder::new(&kind, size, tell)));
        self.begin_with(shot, all)
    }

    /// The same with these, each with its name.
    fn begin_with<N: Display, E: FnOnce(&Sender<Heard>) -> Result<Encoder>>(
        &mut self,
        shot: &Shot,
        all: impl Iterator<Item = (N, E)>,
    ) -> Result<Option<(Picture, Encoder)>> {
        let mut picture = Picture::new(shot.region);
        picture.take(shot);
        self.free.try_send(shot.place).ok();
        for (kind, new) in all {
            let encoder = match new(&self.tell) {
                Ok(encoder) => encoder,
                Err(error) => {
                    tracing::warn!("no encoder {kind}: {error:#}");
                    continue;
                }
            };
            let mut film = Some((picture, encoder));
            match self.push(&mut film, shot.at).and_then(|()| self.first(&mut film)) {
                _ if self.last.is_none() && self.stops() => return Ok(None),
                Ok(()) => {
                    tracing::info!("films with {kind}");
                    return Ok(film);
                }
                Err(error) if self.last.is_none() => tracing::warn!("no encoder {kind}: {error:#}"),
                Err(error) => return Err(error),
            }
            let Some((kept, encoder)) = film else { break };
            picture = kept;
            // Nothing of it comes after this.
            drop(encoder);
            self.times.clear();
            self.waiting.extend(self.heard.try_iter());
            self.waiting.retain(|heard| !matches!(heard, Heard::Packet(..) | Heard::Silent));
        }
        bail!("nothing here encodes video")
    }

    /// Waits for the first packet of another program. Some want a second picture before.
    fn first(&mut self, film: &mut Option<(Picture, Encoder)>) -> Result<()> {
        let begin = Instant::now();
        let mut pushed = begin;
        while self.last.is_none() && !self.stops() {
            // Pictures come meanwhile, and neither of these may wait until none does.
            match self.heard.recv_timeout(STILL.saturating_sub(pushed.elapsed())) {
                Ok(Heard::Packet(data, is_key)) => self.got(film, data, is_key)?,
                Ok(Heard::Silent) => bail!("it ended at once"),
                Ok(heard) => self.waiting.push_back(heard),
                Err(_) => {}
            }
            if self.last.is_none() && pushed.elapsed() >= STILL {
                ensure!(begin.elapsed() < PATIENCE, "it sends nothing");
                self.push(film, now())?;
                pushed = Instant::now();
            }
        }
        Ok(())
    }

    fn push(&mut self, film: &mut Option<(Picture, Encoder)>, at: Duration) -> Result<()> {
        let Some((picture, encoder)) = film else { return Ok(()) };
        match encoder {
            Encoder::Software(software) => {
                let (data, is_key) = software.encode(picture)?;
                self.times.push_back((at, Instant::now()));
                self.got(film, data, is_key)
            }
            Encoder::Child(child) => {
                let is_late = self.times.front().is_some_and(|(_, got)| got.elapsed() > PATIENCE);
                ensure!(!is_late, "the encoder keeps {} pictures", self.times.len());
                child.push(picture)?;
                self.times.push_back((at, Instant::now()));
                Ok(())
            }
        }
    }

    fn got(&mut self, film: &Option<(Picture, Encoder)>, data: Vec<u8>, is_key: bool) -> Result<()> {
        let (Some((at, _)), Some((picture, _))) = (self.times.pop_front(), film) else { return Ok(()) };
        // A picture that is encoded again gets the time of that, which can be after the one that the next was shown at.
        let at = self.last.map_or(at, |last| at.max(last + Duration::from_micros(1)));
        self.last = Some(at);
        let (width, height) = picture.size;
        (self.sink)(Packet { data, is_key, at, size: (width as u32, height as u32) })
    }
}

fn now() -> Duration {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    Duration::new(now.tv_sec.unsigned_abs(), now.tv_nsec as u32)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::child::{Child, tests::flv};

    /// Films a picture that stays with this script as the encoder, and returns how many packets came.
    fn films(script: &str, stop: &AtomicBool) -> (usize, Result<()>) {
        let (tell, heard) = mpsc::channel();
        let child = Child::start(Command::new("sh").args(["-c", script]), &tell).unwrap();
        let film = (Picture::new(Part::whole((16, 16))), Encoder::Child(child));
        let (free, waiting, times) = (async_channel::unbounded().0, VecDeque::new(), VecDeque::new());
        let mut packets = 0;
        let sink = |_| {
            packets += 1;
            Ok(())
        };
        let result = Work { stop, heard, tell, free, waiting, times, last: None, sink }.run(Some(film));
        (packets, result)
    }

    /// Takes the first picture and sends a packet for it.
    fn first() -> String {
        let bytes: String = flv().iter().map(|byte| format!("\\{byte:03o}")).collect();
        format!("head -c 384 > /dev/null; printf '{bytes}'")
    }

    #[test]
    fn an_encoder_that_takes_pictures_and_sends_no_more_is_an_error() {
        let stop = &AtomicBool::new(false);
        let (ended, end) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                end.recv_timeout(PATIENCE * 4).ok();
                stop.store(true, Ordering::Release);
            });
            // The shell stays, and with it the output that packets would come from.
            let (packets, result) = films(&format!("{}; cat > /dev/null; exit", first()), stop);
            let was_stopped = stop.load(Ordering::Acquire);
            drop(ended);
            let error = result.err().map(|error| error.to_string()).unwrap_or_default();
            assert!(!was_stopped && error.starts_with("the encoder keeps"), "it went on without packets: {error:?}");
            assert_eq!(packets, 1);
        });
    }

    #[test]
    fn a_film_without_its_last_pictures_is_an_error() {
        let stop = AtomicBool::new(true);
        let (packets, result) = films(&first(), &stop);
        assert!(packets == 1 && result.is_ok(), "{packets}, {result:?}");
        for script in ["exec cat > /dev/null", "cat > /dev/null; exec sleep 30"] {
            assert!(films(script, &stop).1.is_err(), "{script}");
        }
    }

    #[test]
    fn a_region_stays_at_its_place_of_the_desktop() {
        let region = Region { display: String::new(), rect: [300., 200., 400., 300.] };
        let part = |left, top, right, bottom| Part { left, top, right, bottom };
        assert_eq!(region.within((1200, 800), (1200, 800)), part(300, 200, 700, 500));
        assert_eq!(region.within((800, 533), (1200, 800)), part(450, 300, 1050, 750));
        assert_eq!(region.within((600, 400), (1200, 800)), part(400, 200, 1200, 800));
        assert_eq!(region.within((300, 200), (600, 400)), part(0, 0, 600, 400));
    }
}
